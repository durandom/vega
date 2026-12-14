//! Unix installation transactions. Public paths never name disposable staging files.
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fs::{self, File, OpenOptions};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(Clone, Serialize, Deserialize)]
struct Entry {
    artifact: PathBuf,
    sha256: String,
    revision: Option<String>,
}
#[derive(Clone, Default, Serialize, Deserialize)]
struct Selection {
    prefix: PathBuf,
    entries: BTreeMap<String, Entry>,
    previous: BTreeMap<String, Entry>,
    previous_all: BTreeMap<String, Entry>,
    record: Value,
    previous_record: Value,
}
#[derive(Serialize, Deserialize)]
struct Journal {
    before: Option<PathBuf>,
    after: PathBuf,
    // Expected identity at each public path, checked again during recovery.
    links: BTreeMap<PathBuf, Option<Value>>,
    #[serde(default)]
    retire: BTreeMap<PathBuf, Value>,
}
struct Store {
    root: PathBuf,
    home: PathBuf,
    state: PathBuf,
    _lock: Option<File>,
}

#[derive(Debug)]
struct Usage;
impl std::fmt::Display for Usage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(
            "usage: vega install plan --artifacts <list>; vega install attest --reviewed <name>...; vega install rollback <name>|--all; vega install recover; valid flags: --help",
        )
    }
}
impl std::error::Error for Usage {}

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

pub fn run(args: Vec<std::ffi::OsString>) -> ExitCode {
    match command(args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            println!("error{{code,message,hint}}:");
            // JSON quoting also protects newlines and commas in paths/errors.
            println!(
                "  install_failed,{},run `vega install --help` for recovery and rollback",
                json!(e.to_string())
            );
            ExitCode::from(if e.is::<Usage>() { 2 } else { 1 })
        }
    }
}

fn command(args: Vec<std::ffi::OsString>) -> Result<()> {
    if args.is_empty()
        || args == ["--help"]
        || args == ["-h"]
        || (args.len() == 2
            && matches!(args[0].to_str(), Some("plan" | "attest"))
            && matches!(args[1].to_str(), Some("--help" | "-h")))
    {
        print!("{}", include_str!("../help/install.md"));
        return Ok(());
    }
    let action = args[0].to_str().unwrap_or_default();
    // Validate before creating directories or acquiring the lock.
    let publish = action == "publish"
        && args.len() == 5
        && args[1] == "--artifacts"
        && args[3] == "--checkout";
    let plan = action == "plan" && args.len() == 3 && args[1] == "--artifacts";
    let attest = action == "attest"
        && args.len() >= 3
        && args[1] == "--reviewed"
        && args[2..]
            .iter()
            .all(|n| n.to_str().is_some_and(attestable_name));
    if plan {
        return Store::paths()?.plan(Path::new(&args[2]));
    }
    if attest {
        let mut store = Store::paths()?;
        store.acquire_lock()?;
        return store.attest(
            &args[2..]
                .iter()
                .map(|n| n.to_str().unwrap())
                .collect::<Vec<_>>(),
        );
    }
    let rollback = action == "rollback"
        && args.len() == 2
        && args[1].to_str().is_some_and(|s| {
            s == "--all"
                || (!s.starts_with('-')
                    && matches!(
                        Path::new(s.strip_prefix("shims/").unwrap_or(s))
                            .components()
                            .collect::<Vec<_>>()
                            .as_slice(),
                        [std::path::Component::Normal(_)]
                    ))
        });
    let recover = action == "recover" && args.len() == 1;
    if !publish && !rollback && !recover {
        return Err(Box::new(Usage));
    }
    let store = Store::open()?;
    let pending = store.root.join("journal.json").exists();
    if rollback && args[1] == "--all" && pending {
        store.rollback_pending()?;
        println!("rollback: interrupted publication restored previous install");
        return Ok(());
    }
    store.recover()?;
    if publish {
        store.publish(Path::new(&args[2]), Path::new(&args[4]))?;
        println!("install: generation published");
    } else if rollback {
        let name = args[1].to_str().ok_or("rollback name must be UTF-8")?;
        store.rollback(name)?;
        println!("rollback: {name} selected previous build");
    } else {
        println!(
            "recovery: {}",
            if pending {
                "completed"
            } else {
                "no pending publication"
            }
        );
    }
    Ok(())
}

impl Store {
    fn paths() -> Result<Self> {
        let home = PathBuf::from(env::var_os("HOME").ok_or("HOME is required")?);
        if !home.is_absolute() {
            return Err("HOME must be absolute".into());
        }
        let root = crate::resolver::absolute_env("XDG_DATA_HOME")
            .unwrap_or_else(|| home.join(".local/share"))
            .join("vega/install");
        let state = crate::resolver::absolute_env("XDG_STATE_HOME")
            .unwrap_or_else(|| home.join(".local/state"))
            .join("vega");
        if !root.is_absolute() || !state.is_absolute() {
            return Err("XDG data/state paths must be absolute".into());
        }
        Ok(Self {
            root,
            home,
            state,
            _lock: None,
        })
    }

    fn open() -> Result<Self> {
        let mut store = Self::paths()?;
        fs::create_dir_all(store.root.join("generations"))?;
        fs::create_dir_all(store.root.join("selections"))?;
        fs::create_dir_all(&store.state)?;
        store.acquire_lock()?;
        Ok(store)
    }

    fn acquire_lock(&mut self) -> Result<()> {
        let lock_path = self.home.join(".local/share/vega/install.lock");
        fs::create_dir_all(lock_path.parent().unwrap())?;
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(lock_path)?;
        lock.lock()?;
        self._lock = Some(lock);
        Ok(())
    }

    fn ownership(
        &self,
        key: &str,
        id: &Option<Value>,
        receipt: &Value,
        old: &Selection,
        source: Option<&PathBuf>,
    ) -> Ownership {
        let public = self.public(key);
        let Some(id) = id else {
            return Ownership::new("absent", "path absent");
        };
        if let Some(entry) = old.entries.get(key) {
            if id["target"]
                .as_str()
                .is_some_and(|t| Path::new(t) == self.indirection(key))
            {
                return Ownership::new("receipt-target", self.indirection(key).display());
            }
            if id["sha256"] == entry.sha256 {
                return Ownership::new("receipt-hash", &entry.sha256);
            }
        }
        if let Some(proof) = receipt_proof(&public, id, receipt) {
            return proof;
        }
        if id["sha256"].is_string()
            && source.is_some_and(|p| identity(p).ok().flatten().as_ref() == Some(id))
        {
            return Ownership::new("exact-bytes", id["sha256"].as_str().unwrap());
        }
        if regular_executable(&public) && (key == "vega" || key.starts_with("vega-")) {
            Ownership::new(
                "self-identification-required",
                "regular executable; --version has not been run",
            )
        } else {
            let why = if id["target"].is_string() {
                "human or changed symlink; no matching receipt"
            } else if key.starts_with("shims/") {
                "forwarding shim cannot self-identify; no matching receipt or new bytes"
            } else if key == "vega_uber_capture" {
                "capture hook has no version probe; no matching receipt or new bytes"
            } else {
                "not a regular executable identifying this vega name"
            };
            Ownership::new("unowned", why)
        }
    }

    /// Reads only: no lock, directory creation, probe, journal replay or subprocess.
    fn plan(&self, artifacts: &Path) -> Result<()> {
        let sources = artifact_sources(artifacts)?;
        let old = match self.current()? {
            Some(path) => self.selection(&path)?,
            None => Selection::default(),
        };
        let receipt = read_receipt(&self.state.join("install-receipt.json"))?;
        let keys: BTreeSet<_> = sources
            .keys()
            .chain(old.entries.keys())
            .cloned()
            .chain(RETIRED.iter().chain(SHIMS.iter()).map(|s| s.to_string()))
            .collect();
        let pending = self.root.join("journal.json").exists();
        let mut blocked = 0;
        let mut unknown = 0;
        let mut artifact_errors = 0;
        println!(
            "paths[{}]{{name,path,evidence,detail,action,stop,artifact}}:",
            keys.len()
        );
        for key in &keys {
            let public = self.public(key);
            let id = identity(&public)?;
            let decision = self.ownership(key, &id, &receipt, &old, sources.get(key));
            let required = sources.contains_key(key) || old.entries.contains_key(key);
            let retired = RETIRED.contains(&key.as_str()) && !required;
            let stop = if required && decision.evidence == "unowned" {
                blocked += 1;
                "true"
            } else if required && decision.evidence == "self-identification-required" {
                unknown += 1;
                "undetermined"
            } else {
                "false"
            };
            let action = if required {
                if decision.evidence == "unowned" {
                    "preserve; block publication"
                } else if decision.evidence == "self-identification-required" {
                    "publish only if self-identification succeeds"
                } else if key == "vega-post" {
                    "publish regular hard link or verified copy"
                } else {
                    "publish link through current"
                }
            } else if retired && id.is_some() {
                if decision.evidence == "self-identification-required" {
                    "remove only if self-identification succeeds; otherwise leave and report"
                } else if decision.evidence == "unowned" {
                    "leave and report unproven retired path"
                } else {
                    "remove proven retired path"
                }
            } else {
                "leave outside publication"
            };
            let artifact = match sources.get(key) {
                Some(path) if regular_executable(path) => path.display().to_string(),
                Some(_) => {
                    artifact_errors += 1;
                    "missing or nonregular/nonexecutable".into()
                }
                None => match old.entries.get(key) {
                    Some(entry) if verify(entry).is_ok() => entry.artifact.display().to_string(),
                    Some(_) => {
                        artifact_errors += 1;
                        "missing or changed carried artifact".into()
                    }
                    None => "not in new build".into(),
                },
            };
            println!(
                "  {},{},{},{},{},{},{}",
                json!(key),
                json!(public),
                json!(decision.evidence),
                json!(decision.detail),
                json!(action),
                stop,
                json!(artifact)
            );
        }
        let stop = if blocked + artifact_errors > 0 {
            "true"
        } else if unknown > 0 || pending {
            "undetermined"
        } else {
            "false"
        };
        println!("publication{{stop,unowned,needs_self_identification,artifact_errors,pending_journal}}:");
        println!("  {stop},{blocked},{unknown},{artifact_errors},{pending}");
        println!("scope: read-only ownership preview; no installed programs executed; staging smoke probes not run");
        if pending {
            println!(
                "pending: journal left untouched; recovery must validate it before publication"
            );
        }
        Ok(())
    }

    /// Explicit operator ownership assertion. Never infers trust from a build name.
    fn attest(&self, names: &[&str]) -> Result<()> {
        use std::os::unix::fs::PermissionsExt;
        let path = self.state.join("install-receipt.json");
        let mut receipt = read_receipt(&path)?;
        if !receipt.is_null() && receipt["prefix"].as_str() != self.home.join(".local").to_str() {
            return Err(
                "receipt belongs to a different prefix; preserve it and inspect before attesting"
                    .into(),
            );
        }
        let mut records = receipt["files"].as_array().cloned().unwrap_or_default();
        let mut reviewed = BTreeMap::new();
        // Preflight every named file without following links, before writing evidence.
        for name in names {
            let public = self.public(name);
            let mut file = regular_file(&public).map_err(|e| format!("cannot attest {}: {e}; only reviewed regular executables are accepted, never symlinks", public.display()))?;
            if file.metadata()?.permissions().mode() & 0o111 == 0 {
                return Err(format!("cannot attest {}: not executable", public.display()).into());
            }
            reviewed.insert(public, file_digest(&mut file)?);
        }
        for (public, hash) in &reviewed {
            records.retain(|r| r["path"].as_str() != public.to_str());
            records.push(json!({"path": public, "kind": "executable", "sha256": hash,
                "attested_by": "operator", "at": now()}));
        }
        records.sort_by(|a, b| a["path"].as_str().cmp(&b["path"].as_str()));
        if receipt.is_null() {
            receipt = json!({"schema": 1, "prefix": self.home.join(".local")});
        }
        receipt["files"] = json!(records);
        fs::create_dir_all(&self.state)?;
        atomic_json(&path, &receipt)?;
        println!("attested[{}]{{path,sha256}}:", reviewed.len());
        for (path, hash) in reviewed {
            println!("  {},{}", json!(path), hash);
        }
        println!(
            "help: present hashes recorded by explicit operator review; retry the installation"
        );
        Ok(())
    }

    fn current(&self) -> Result<Option<PathBuf>> {
        match fs::read_link(self.root.join("current")) {
            Ok(p) => Ok(Some(p)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }
    fn selection(&self, path: &Path) -> Result<Selection> {
        if !inside(path, &self.root.join("selections")) {
            return Err("selection path is outside this installation's selection directory".into());
        }
        let selection: Selection = serde_json::from_slice(&fs::read(path.join("receipt.json"))?)?;
        if selection.prefix != self.home.join(".local") {
            return Err("selection belongs to a different install prefix; use its original HOME and XDG directories".into());
        }
        for (key, entry) in selection
            .entries
            .iter()
            .chain(selection.previous.iter())
            .chain(selection.previous_all.iter())
        {
            let name = key.strip_prefix("shims/").unwrap_or(key);
            if !matches!(
                Path::new(name).components().collect::<Vec<_>>().as_slice(),
                [std::path::Component::Normal(_)]
            ) || !inside(&entry.artifact, &self.root.join("generations"))
            {
                return Err(
                    format!("invalid managed name or artifact path in selection: {key}").into(),
                );
            }
        }
        Ok(selection)
    }
    fn public(&self, key: &str) -> PathBuf {
        if let Some(name) = key.strip_prefix("shims/") {
            self.home.join(".local/share/vega/shims/bin").join(name)
        } else {
            self.home.join(".local/bin").join(key)
        }
    }
    fn indirection(&self, key: &str) -> PathBuf {
        self.root.join("current").join(key)
    }
    fn save_selection(&self, selection: &Selection) -> Result<PathBuf> {
        let path = self.root.join("selections").join(unique());
        fs::create_dir(&path)?;
        for (key, entry) in &selection.entries {
            verify(entry)?;
            let dest = path.join(key);
            fs::create_dir_all(dest.parent().unwrap())?;
            std::os::unix::fs::symlink(&entry.artifact, &dest)?;
            sync_dir(dest.parent().unwrap())?;
        }
        sync_dir(path.parent().unwrap())?;
        atomic_json(&path.join("receipt.json"), selection)?;
        Ok(path)
    }
    fn recover(&self) -> Result<()> {
        let path = self.root.join("journal.json");
        if !path.exists() {
            return Ok(());
        }
        let journal: Journal = serde_json::from_slice(&fs::read(&path)?)?;
        let current = self.current()?;
        if current != journal.before && current.as_ref() != Some(&journal.after) {
            return Err("generation pointer differs from the recovery journal; preserve the journal and inspect current before retrying".into());
        }
        let selection = self.selection(&journal.after)?;
        // Preflight every target before changing any public path or the pointer.
        for entry in selection.entries.values() {
            verify(entry)?;
        }
        for (public, expected) in &journal.links {
            let key = selection
                .entries
                .keys()
                .find(|k| self.public(k) == *public)
                .ok_or("journal has an unknown public path")?;
            let post_ready = key == "vega-post"
                && identity(public)?
                    .is_some_and(|id| id["sha256"] == selection.entries[key].sha256);
            if !post_ready
                && fs::read_link(public).ok().as_ref() != Some(&self.indirection(key))
                && identity(public)? != *expected
            {
                return Err(format!("unowned or changed path {}; leave it in place and resolve ownership before retrying", public.display()).into());
            }
        }
        for (public, expected) in &journal.retire {
            if public.parent() != Some(self.home.join(".local/bin").as_path())
                && public.parent() != Some(self.home.join(".local/share/vega/shims/bin").as_path())
            {
                return Err(
                    "journal retirement path is outside the installation's public directories"
                        .into(),
                );
            }
            if identity(public)?.is_some_and(|id| id != *expected) {
                return Err(format!(
                    "retired path {} changed; leave it in place and resolve ownership",
                    public.display()
                )
                .into());
            }
        }
        for public in journal.links.keys() {
            let key = selection
                .entries
                .keys()
                .find(|k| self.public(k) == *public)
                .unwrap();
            if key != "vega-post" {
                atomic_link(&self.indirection(key), public)?;
            }
        }
        atomic_link(&journal.after, &self.root.join("current"))?;
        if journal.links.contains_key(&self.public("vega-post")) {
            atomic_executable(&selection.entries["vega-post"], &self.public("vega-post"))?;
        }
        if !selection.record.is_null() {
            atomic_json(&self.state.join("install.json"), &selection.record)?;
        } else if self.state.join("install.json").exists() {
            fs::remove_file(self.state.join("install.json"))?;
            sync_dir(&self.state)?;
        }
        for public in journal.retire.keys() {
            if fs::symlink_metadata(public).is_ok() {
                fs::remove_file(public)?;
                sync_dir(public.parent().unwrap())?;
            }
        }
        fs::remove_file(path)?;
        sync_dir(&self.root)?;
        eprintln!(
            "install: activated {}; previous selection retained for rollback",
            journal.after.display()
        );
        Ok(())
    }
    fn activate(
        &self,
        next: &Selection,
        expected: BTreeMap<PathBuf, Option<Value>>,
        retire: BTreeMap<PathBuf, Value>,
    ) -> Result<()> {
        let after = self.save_selection(next)?;
        atomic_json(
            &self.root.join("journal.json"),
            &Journal {
                before: self.current()?,
                after,
                links: expected,
                retire,
            },
        )?;
        self.recover()
    }
    /// Abort a damaged pending generation without first activating it. Replace
    /// the journal with another transaction so interruption is recoverable too.
    fn rollback_pending(&self) -> Result<()> {
        let journal: Journal = serde_json::from_slice(&fs::read(self.root.join("journal.json"))?)?;
        let current = self.current()?;
        if current != journal.before && current.as_ref() != Some(&journal.after) {
            return Err("generation pointer differs from the recovery journal; inspect current before rollback".into());
        }
        let before = journal
            .before
            .as_ref()
            .ok_or("no previous installation to restore")?;
        let old = self.selection(before)?;
        if !old.entries.contains_key("vega") || !old.entries.contains_key("vega-post") {
            return Err("no complete previous installation; restore pending artifacts and run `vega install recover`".into());
        }
        let pending = self.selection(&journal.after)?;
        let mut identities = BTreeMap::new();
        let mut retire = BTreeMap::new();
        for (public, expected) in &journal.links {
            let key = pending
                .entries
                .keys()
                .find(|k| self.public(k) == *public)
                .ok_or("journal has an unknown public path")?;
            let id = identity(public)?;
            let post_ready = key == "vega-post"
                && id
                    .as_ref()
                    .is_some_and(|v| v["sha256"] == pending.entries[key].sha256);
            if id.is_some()
                && id != *expected
                && !post_ready
                && fs::read_link(public).ok().as_ref() != Some(&self.indirection(key))
            {
                return Err(format!(
                    "unowned or changed path {}; preserve it and resolve ownership before rollback",
                    public.display()
                )
                .into());
            }
            if old.entries.contains_key(key) {
                identities.insert(public.clone(), id);
            } else if let Some(id) = id {
                retire.insert(public.clone(), id);
            }
        }
        if identities.len() != old.entries.len() {
            return Err(
                "journal is missing previous public paths; inspect it before rollback".into(),
            );
        }
        self.activate(&old, identities, retire)
    }
    fn publish(&self, artifacts: &Path, checkout: &Path) -> Result<()> {
        let sources = artifact_sources(artifacts)?;
        let mut old = if let Some(path) = self.current()? {
            self.selection(&path)?
        } else {
            Selection {
                prefix: self.home.join(".local"),
                ..Selection::default()
            }
        };
        let receipt: Value = fs::read(self.state.join("install-receipt.json"))
            .ok()
            .and_then(|v| serde_json::from_slice(&v).ok())
            .unwrap_or(Value::Null);
        let mut expected = BTreeMap::new();
        // Ownership is checked before staging; report every collision together.
        let mut blocked = Vec::new();
        for key in sources
            .keys()
            .chain(old.entries.keys())
            .collect::<BTreeSet<_>>()
        {
            let public = self.public(key);
            let id = identity(&public)?;
            let decision = self.ownership(key, &id, &receipt, &old, sources.get(key));
            if decision.evidence == "unowned"
                || (decision.evidence == "self-identification-required"
                    && !identifies_as_vega(&public).unwrap_or(false))
            {
                blocked.push((key.as_str(), public.clone(), decision.detail));
            }
            expected.insert(public, id);
        }
        if !blocked.is_empty() {
            let paths = blocked
                .iter()
                .map(|(_, p, why)| format!("{} ({why})", p.display()))
                .collect::<Vec<_>>()
                .join(", ");
            let names = blocked
                .iter()
                .filter(|(key, p, _)| attestable_name(key) && regular_executable(p))
                .map(|(key, _, _)| shell_word(key))
                .collect::<Vec<_>>();
            let resolution = if names.is_empty() {
                "Human symlinks and special paths cannot be attested; preserve them and move them aside only after operator review.".into()
            } else {
                let administrator = shell_word(&env::current_exe()?.to_string_lossy());
                format!("After reviewing these regular files as yours, record their present hashes with `{administrator} install attest --reviewed {}` then retry. Symlinks and special paths cannot be attested.", names.join(" "))
            };
            return Err(format!(
                "unowned or changed path {paths}; publication stopped before staging. {resolution}"
            )
            .into());
        }
        let generation = self.root.join("generations").join(unique());
        fs::create_dir(&generation)?;
        sync_dir(generation.parent().unwrap())?;
        let mut staged: BTreeMap<String, Entry> = BTreeMap::new();
        for (key, source) in &sources {
            let entry = if crate::resolver::REGISTRY.iter().any(|b| b.program == key) {
                staged
                    .get("vega")
                    .ok_or("build is missing the staged core")?
                    .clone()
            } else {
                stage_file(source, &generation.join(key))?
            };
            if key == "vega" || key.starts_with("vega-") {
                smoke(&entry.artifact, key, "--version")?;
                if key != "vega-service" || vega_plugin::find_on_path("python3").is_some() {
                    smoke(&entry.artifact, key, "--help")?;
                } else {
                    eprintln!("install: skipped vega-service help probe (python3 unavailable)");
                }
                if key != "vega" {
                    smoke(&entry.artifact, key, "--skill")?;
                }
            }
            staged.insert(key.clone(), entry);
        }
        if self.current()?.is_none() {
            let legacy = self
                .root
                .join("generations")
                .join(format!("legacy-{}", unique()));
            fs::create_dir(&legacy)?;
            sync_dir(legacy.parent().unwrap())?;
            for key in sources.keys() {
                let public = self.public(key);
                if identity(&public)?.is_some() {
                    old.entries
                        .insert(key.clone(), stage_file(&public, &legacy.join(key))?);
                }
            }
            old.record = fs::read(self.state.join("install.json"))
                .ok()
                .and_then(|v| serde_json::from_slice(&v).ok())
                .unwrap_or(Value::Null);
            // Seed a complete old generation before any flat executable becomes a link.
            let before = self.save_selection(&old)?;
            atomic_link(&before, &self.root.join("current"))?;
        }
        let commit = std::process::Command::new("git")
            .args(["-C"])
            .arg(checkout)
            .args(["rev-parse", "HEAD"])
            .output()?;
        if !commit.status.success() {
            return Err("cannot determine install commit".into());
        }
        let main = std::process::Command::new("git")
            .args(["-C"])
            .arg(checkout)
            .args(["rev-parse", "--path-format=absolute", "--git-common-dir"])
            .output()?;
        if !main.status.success() {
            return Err("cannot determine install checkout".into());
        }
        let common = PathBuf::from(String::from_utf8(main.stdout)?.trim());
        let revision = String::from_utf8(commit.stdout)?.trim().to_owned();
        for entry in staged.values_mut() {
            entry.revision = Some(revision.clone());
        }
        let mut next = old.clone();
        next.previous = old.entries.clone();
        next.previous_all = old.entries.clone();
        next.previous_record = old.record.clone();
        next.entries.extend(staged);
        next.record = json!({"checkout": common.parent(), "commit": revision, "by": env::var("VEGA_INSTALL_BY").unwrap_or_else(|_| "local".into()), "at": now()});
        let mut retire = BTreeMap::new();
        for key in RETIRED {
            if next.entries.contains_key(*key) {
                continue;
            }
            let public = self.public(key);
            let id = identity(&public)?;
            if let Some(value) = id.as_ref() {
                if owned(&public, &id, &receipt, &self.home) {
                    retire.insert(public, value.clone());
                } else {
                    eprintln!(
                        "install: leaving retired path {}: no matching receipt or regular executable identifying itself as this vega name",
                        public.display()
                    );
                }
            }
        }
        self.activate(&next, expected, retire)?;
        if let Err(error) = self.prune(&next) {
            eprintln!("install: publication complete; generation collection deferred: {error}");
        }
        Ok(())
    }
    fn rollback(&self, name: &str) -> Result<()> {
        let path = self
            .current()?
            .ok_or("no generation installed; this host still uses the flat layout")?;
        let old = self.selection(&path)?;
        let mut next = old.clone();
        if name == "--all" {
            if old.previous_all.is_empty() {
                return Err("no previous generation available".into());
            }
            // A first install has no previous artifact for a newly introduced name.
            // Keep it usable while restoring every name with a predecessor.
            next.entries.extend(old.previous_all.clone());
            next.previous_all = old.entries.clone();
            next.previous = old.entries.clone();
            next.record = old.previous_record.clone();
            next.previous_record = old.record.clone();
        } else {
            let key = if old.entries.contains_key(name)
                || name.starts_with("vega-")
                || name.starts_with("shims/")
            {
                name.to_owned()
            } else {
                format!("vega-{name}")
            };
            let previous = old
                .previous
                .get(&key)
                .ok_or_else(|| format!("no previous build for {name}"))?
                .clone();
            next.previous.insert(
                key.clone(),
                old.entries
                    .get(&key)
                    .ok_or("name is not installed")?
                    .clone(),
            );
            next.entries.insert(key, previous);
        }
        let mut expected = BTreeMap::new();
        for key in next.entries.keys() {
            let public = self.public(key);
            let post_owned = key == "vega-post"
                && identity(&public)?.is_none_or(|v| v["sha256"] == old.entries[key].sha256);
            if !post_owned && fs::read_link(&public).ok().as_ref() != Some(&self.indirection(key)) {
                return Err(format!(
                    "changed public path {}; restore the managed link before rollback",
                    public.display()
                )
                .into());
            }
            expected.insert(public.clone(), identity(&public)?);
        }
        self.activate(&next, expected, BTreeMap::new())?;
        eprintln!("install: rollback selected; a running vegad hands off at its next quiet point");
        Ok(())
    }
    fn prune(&self, current: &Selection) -> Result<()> {
        let mut keep = BTreeSet::new();
        for e in current
            .entries
            .values()
            .chain(current.previous.values())
            .chain(current.previous_all.values())
        {
            if let Ok(p) = e.artifact.strip_prefix(self.root.join("generations")) {
                if let Some(id) = p.components().next() {
                    keep.insert(id.as_os_str().to_owned());
                }
            }
        }
        // A live or not-yet-reconciled worker's recorded image pins its generation.
        // Missing/malformed daemon evidence is conservative: defer collection.
        for entry in fs::read_dir(&self.state)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with("post-relay-")
                && name.ends_with(".json")
                && !name.contains("handoff")
            {
                let evidence: Value = match fs::read(entry.path())
                    .ok()
                    .and_then(|v| serde_json::from_slice(&v).ok())
                {
                    Some(v) => v,
                    None => return Ok(()),
                };
                if evidence["image_certain"] != true {
                    return Ok(());
                }
                if let Some(exe) = evidence["exe"].as_str() {
                    let resolved = PathBuf::from(evidence["image"].as_str().unwrap_or(exe));
                    let generations = self.root.join("generations");
                    let physical = generations.canonicalize()?;
                    if let Ok(p) = resolved
                        .strip_prefix(&generations)
                        .or_else(|_| resolved.strip_prefix(&physical))
                    {
                        if let Some(id) = p.components().next() {
                            keep.insert(id.as_os_str().to_owned());
                        }
                    } else {
                        return Ok(());
                    }
                } else {
                    return Ok(());
                }
            }
        }
        let mut generations: Vec<_> =
            fs::read_dir(self.root.join("generations"))?.collect::<std::io::Result<_>>()?;
        generations.sort_by_key(|e| {
            e.metadata()
                .and_then(|m| m.modified())
                .unwrap_or(UNIX_EPOCH)
        });
        for entry in generations.iter().rev().take(3) {
            keep.insert(entry.file_name());
        }
        for entry in generations {
            if !keep.contains(&entry.file_name())
                && entry.metadata()?.modified()?.elapsed().unwrap_or_default()
                    >= Duration::from_secs(7 * 24 * 60 * 60)
            {
                fs::remove_dir_all(entry.path())?;
            }
        }
        Ok(())
    }
}

const SHIMS: &[&str] = &[
    "shims/git",
    "shims/bd",
    "shims/gh",
    "shims/tea",
    "shims/agent-browser",
];
const RETIRED: &[&str] = &[
    "vega-skill",
    "vega-board",
    "vega-open",
    "shims/vega-board",
    "shims/vega-open",
    "shims/herdr",
];

struct Ownership {
    evidence: &'static str,
    detail: String,
}
impl Ownership {
    fn new(evidence: &'static str, detail: impl std::fmt::Display) -> Self {
        Self {
            evidence,
            detail: detail.to_string(),
        }
    }
}

fn receipt_proof(path: &Path, id: &Value, receipt: &Value) -> Option<Ownership> {
    for record in receipt["files"].as_array()? {
        if record["path"].as_str() != path.to_str() {
            continue;
        }
        if let Some(target) = id["target"].as_str() {
            if record["target"] == target {
                return Some(Ownership::new("receipt-target", target));
            }
        }
        if let Some(hash) = id["sha256"].as_str() {
            if record["sha256"] == hash {
                return Some(Ownership::new("receipt-hash", hash));
            }
        }
    }
    None
}

fn read_receipt(path: &Path) -> Result<Value> {
    match fs::read(path) {
        Ok(bytes) => {
            let value: Value = serde_json::from_slice(&bytes)?;
            if !value.is_object() || !value["files"].is_array() {
                return Err(
                    format!("invalid receipt {}; preserve it for review", path.display()).into(),
                );
            }
            Ok(value)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Value::Null),
        Err(e) => Err(e.into()),
    }
}

fn regular_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    fs::symlink_metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

fn regular_file(path: &Path) -> std::io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::other("not a regular file"));
    }
    Ok(file)
}

fn file_digest(file: &mut File) -> std::io::Result<String> {
    use std::io::Read;
    let mut hasher = Sha256::new();
    let mut buffer = [0; 65536];
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hasher.update(&buffer[..n]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

fn attestable_name(key: &str) -> bool {
    SHIMS.contains(&key)
        || ((key == "vega" || key.starts_with("vega-") || key == "vega_uber_capture")
            && matches!(
                Path::new(key).components().collect::<Vec<_>>().as_slice(),
                [std::path::Component::Normal(_)]
            ))
}

fn shell_word(s: &str) -> String {
    if s.bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"-_/.".contains(&b))
    {
        s.into()
    } else {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}

fn owned(path: &Path, id: &Option<Value>, receipt: &Value, home: &Path) -> bool {
    if id
        .as_ref()
        .is_some_and(|v| receipt_proof(path, v, receipt).is_some())
    {
        return true;
    }
    path.parent() == Some(home.join(".local/bin").as_path())
        && id.as_ref().is_some_and(|v| v["sha256"].is_string())
        && identifies_as_vega(path).unwrap_or(false)
}
/// One cheap --version probe, at most one second and 4 KiB of stdout.
/// Open without following links and probe a private snapshot: a concurrent
/// replacement cannot make us execute a human symlink or a special file.
fn identifies_as_vega(path: &Path) -> Result<bool> {
    use std::io::{Read, Write};
    use std::os::fd::OwnedFd;
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    use std::os::unix::net::UnixStream;
    use std::process::{Command, Stdio};
    use std::time::Instant;
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default();
    if name != "vega" && !name.starts_with("vega-") {
        return Ok(false);
    }
    let mut source = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let metadata = source.metadata()?;
    if !metadata.is_file() || metadata.permissions().mode() & 0o111 == 0 {
        return Ok(false);
    }
    let scratch = tempfile::tempdir()?;
    let exe = scratch.path().join(name);
    let mut snapshot = File::create(&exe)?;
    std::io::copy(&mut source, &mut snapshot)?;
    snapshot.flush()?;
    drop(snapshot);
    fs::set_permissions(&exe, fs::Permissions::from_mode(0o700))?;
    let (mut output, writer) = UnixStream::pair()?;
    output.set_nonblocking(true)?;
    let mut child = Command::new(&exe)
        .arg("--version")
        .current_dir(scratch.path())
        .env_clear()
        .env("HOME", scratch.path())
        .env("XDG_CONFIG_HOME", scratch.path().join("config"))
        .env("XDG_DATA_HOME", scratch.path().join("data"))
        .env("XDG_STATE_HOME", scratch.path().join("state"))
        .env("XDG_CACHE_HOME", scratch.path().join("cache"))
        .env("PATH", "/usr/bin:/bin")
        .stdin(Stdio::null())
        .stdout(Stdio::from(OwnedFd::from(writer)))
        .stderr(Stdio::null())
        .spawn()?;
    let until = Instant::now() + Duration::from_secs(1);
    let mut bytes = Vec::new();
    let status = loop {
        let mut buffer = [0; 4097];
        match output.read(&mut buffer) {
            Ok(n) => bytes.extend_from_slice(&buffer[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => (),
            Err(_) => break None,
        }
        if bytes.len() > 4096 || Instant::now() >= until {
            break None;
        }
        if let Some(status) = child.try_wait()? {
            // Drain the bounded output already queued by the exited process.
            let _ = output
                .take((4097 - bytes.len()) as u64)
                .read_to_end(&mut bytes);
            break Some(status);
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    if status.is_none() {
        let _ = child.kill();
        let _ = child.wait();
    }
    let text = std::str::from_utf8(&bytes).unwrap_or_default().trim();
    let version = text.strip_prefix(name).and_then(|s| s.strip_prefix(' '));
    Ok(status.is_some_and(|s| s.success())
        && bytes.len() <= 4096
        && version.is_some_and(|s| {
            // The common vega version stamp; no substring/name-only match.
            let mut parts = s.split('.');
            parts
                .next()
                .is_some_and(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
                && parts
                    .next()
                    .is_some_and(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
                && parts
                    .next()
                    .is_some_and(|p| p.starts_with(|c: char| c.is_ascii_digit()))
                && !s.contains(['\n', '\r'])
        }))
}
fn identity(path: &Path) -> Result<Option<Value>> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.file_type().is_symlink() => Ok(Some(json!({"target": fs::read_link(path)?}))),
        Ok(m) if m.is_file() => Ok(Some(
            json!({"sha256": file_digest(&mut regular_file(path)?)?}),
        )),
        Ok(_) => Ok(Some(json!({"kind": "non-regular"}))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}
fn stage_file(source: &Path, dest: &Path) -> Result<Entry> {
    use std::os::unix::fs::PermissionsExt;
    if !regular_executable(source) {
        return Err(format!("missing or non-executable artifact {}", source.display()).into());
    }
    fs::create_dir_all(dest.parent().unwrap())?;
    fs::copy(source, dest)?;
    fs::set_permissions(dest, fs::Permissions::from_mode(0o755))?;
    File::open(dest)?.sync_all()?;
    sync_dir(dest.parent().unwrap())?;
    let entry = Entry {
        artifact: dest.into(),
        sha256: digest(dest)?,
        revision: None,
    };
    verify(&entry)?;
    Ok(entry)
}
fn verify(entry: &Entry) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    if !entry
        .artifact
        .metadata()
        .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        || digest(&entry.artifact)? != entry.sha256
    {
        return Err(format!("broken generation: missing, changed or non-executable {}; restore the file before `vega install recover` or run `vega install rollback --all`", entry.artifact.display()).into());
    }
    Ok(())
}
fn digest(path: &Path) -> Result<String> {
    Ok(format!("{:x}", Sha256::digest(fs::read(path)?)))
}
fn inside(path: &Path, directory: &Path) -> bool {
    path.strip_prefix(directory).is_ok_and(|relative| {
        !relative.as_os_str().is_empty()
            && relative
                .components()
                .all(|c| matches!(c, std::path::Component::Normal(_)))
    })
}
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
fn unique() -> String {
    format!(
        "{:020}-{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos(),
        std::process::id()
    )
}
fn sync_dir(path: &Path) -> Result<()> {
    File::open(path)?.sync_all()?;
    Ok(())
}
fn atomic_link(target: &Path, dest: &Path) -> Result<()> {
    let parent = dest.parent().ok_or("path has no parent")?;
    fs::create_dir_all(parent)?;
    let pending = parent.join(format!(".vega-link-{}", unique()));
    std::os::unix::fs::symlink(target, &pending)?;
    fs::rename(&pending, dest)?;
    sync_dir(parent)
}
/// Keep the public inode path for pre-generation daemons' current_exe watcher.
/// The public name is never absent; cross-device installs copy to a new inode.
fn atomic_executable(entry: &Entry, dest: &Path) -> Result<()> {
    atomic_executable_using(entry, dest, |source, target| fs::hard_link(source, target))
}
fn atomic_executable_using(
    entry: &Entry,
    dest: &Path,
    link: impl Fn(&Path, &Path) -> std::io::Result<()>,
) -> Result<()> {
    if crate::resolver::same_file(dest, &entry.artifact) {
        return Ok(());
    }
    let parent = dest.parent().ok_or("path has no parent")?;
    fs::create_dir_all(parent)?;
    let pending = parent.join(format!(".vega-post-{}", unique()));
    if link(&entry.artifact, &pending).is_err() {
        let copied = stage_file(&entry.artifact, &pending)?;
        if copied.sha256 != entry.sha256 {
            return Err(
                "post image changed while copying; restore the generation and recover".into(),
            );
        }
    }
    fs::rename(&pending, dest)?;
    sync_dir(parent)
}
fn atomic_json(path: &Path, value: &impl Serialize) -> Result<()> {
    let pending = path.with_extension(format!("pending-{}", unique()));
    let file = File::create(&pending)?;
    serde_json::to_writer_pretty(&file, value)?;
    file.sync_all()?;
    fs::rename(pending, path)?;
    sync_dir(path.parent().unwrap())
}

/// Probes cannot see a host's config, session, shims or services.
fn smoke(exe: &Path, program: &str, flag: &str) -> Result<()> {
    use std::os::unix::process::CommandExt;
    use std::process::Stdio;
    use std::time::{Duration, Instant};
    let scratch = tempfile::tempdir()?;
    let mut child = std::process::Command::new(exe)
        .arg0(program)
        .arg(flag)
        .current_dir(scratch.path())
        .env_clear()
        .env("HOME", scratch.path())
        .env("XDG_CONFIG_HOME", scratch.path().join("config"))
        .env("XDG_STATE_HOME", scratch.path().join("state"))
        .env("XDG_CACHE_HOME", scratch.path().join("cache"))
        .env("XDG_DATA_HOME", scratch.path().join("data"))
        // service embeds Python. These probes are help/version/guide only.
        .env("PATH", env::var_os("PATH").unwrap_or_default())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(status) = child.try_wait()? {
            if status.success() {
                return Ok(());
            }
            return Err(format!("staged probe failed: {} {flag} ({status})", exe.display()).into());
        }
        if Instant::now() >= until {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("staged probe timed out: {} {flag}", exe.display()).into());
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn artifact_sources(artifacts: &Path) -> Result<BTreeMap<String, PathBuf>> {
    let lines = fs::read_to_string(artifacts)?;
    let mut sources = BTreeMap::new();
    for line in lines.lines() {
        let (package, executable) = line.split_once(' ').ok_or("invalid artifact list")?;
        let path = PathBuf::from(executable);
        if !path.is_absolute() {
            return Err("artifact executable paths must be absolute".into());
        }
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or("invalid executable name")?;
        let key = if package.contains("/shims/") {
            format!("shims/{name}")
        } else {
            name.into()
        };
        if sources.insert(key, path).is_some() {
            return Err("duplicate executable in artifact list".into());
        }
    }
    let core = sources
        .get("vega")
        .ok_or("build is missing required executable vega")?
        .clone();
    for builtin in crate::resolver::REGISTRY {
        sources.insert(builtin.program.to_owned(), core.clone());
    }
    for name in ["vega", "vega-post", "vega-config", "vega-lanista"] {
        if !sources.contains_key(name) {
            return Err(format!("build is missing required executable {name}").into());
        }
    }
    Ok(sources)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ownership_probe_is_bounded_and_never_follows_links_or_special_files() {
        use std::os::unix::ffi::OsStrExt;
        use std::os::unix::fs::{symlink, PermissionsExt};
        let temp = tempfile::tempdir().unwrap();
        let exe = temp.path().join("vega-mux");
        for (body, expected) in [
            ("echo 'vega-mux 0.1.0-dev (debug build)'", true),
            ("echo 'other 0.1.0'", false),
            ("echo 'vega-mux personal'", false),
            (
                "while :; do echo aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa; done",
                false,
            ),
            ("exec /bin/sleep 5", false),
        ] {
            fs::write(&exe, format!("#!/bin/sh\n{body}\n")).unwrap();
            fs::set_permissions(&exe, fs::Permissions::from_mode(0o755)).unwrap();
            assert_eq!(identifies_as_vega(&exe).unwrap(), expected);
        }
        let target = temp.path().join("personal");
        fs::rename(&exe, &target).unwrap();
        symlink(&target, &exe).unwrap();
        assert!(identifies_as_vega(&exe).is_err());
        fs::remove_file(&exe).unwrap();
        fs::create_dir(&exe).unwrap();
        assert!(!identifies_as_vega(&exe).unwrap());
        fs::remove_dir(&exe).unwrap();
        let name = std::ffi::CString::new(exe.as_os_str().as_bytes()).unwrap();
        // SAFETY: name is a valid, terminated scratch path.
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o700) }, 0);
        assert!(!identifies_as_vega(&exe).unwrap());
    }

    #[test]
    fn post_copy_fallback_preserves_the_public_file_and_verifies_bytes() {
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source");
        let public = temp.path().join("vega-post");
        fs::write(&source, "new image").unwrap();
        fs::set_permissions(&source, fs::Permissions::from_mode(0o755)).unwrap();
        let entry = Entry {
            artifact: source.clone(),
            sha256: digest(&source).unwrap(),
            revision: None,
        };
        fs::write(&public, "old image").unwrap();
        atomic_executable_using(&entry, &public, |_, _| {
            Err(std::io::Error::other("cross-device link"))
        })
        .unwrap();
        assert_eq!(fs::read_to_string(&public).unwrap(), "new image");
        assert!(!public.is_symlink());
        assert!(!crate::resolver::same_file(&source, &public));
        assert_eq!(
            public.metadata().unwrap().permissions().mode() & 0o777,
            0o755
        );
    }
}
