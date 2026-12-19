//! Explicit recovery for local hc terminals without a durable spawn record.
use serde_json::Value;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read};
use std::path::Path;
use vega_herdr::mux::{self, Backend, Terminal, TerminalId};
use vega_herdr::state::{self, Mode, SpawnRecord};
use vega_herdr::{machine, Failure};
use vega_transcript::Kind;

fn mismatch(why: &str) -> Failure {
    Failure::new(
        "import_mismatch", why,
        "check the original local pane, harness, absolute launch directory and exact session ID with `vega mux import --help`",
    )
}

fn same_dir(actual: &str, expected: &Path) -> bool {
    Path::new(actual).is_absolute()
        && Path::new(actual)
            .canonicalize()
            .is_ok_and(|dir| dir == expected)
}

// Never pass an empty ID or a path to locate: those have different semantics.
// Require metadata inside the file, even when its filename matches.
fn session_matches(kind: Kind, id: &str, cwd: &str, expected: &Path) -> Option<bool> {
    let home = vega_herdr::platform::home()?;
    let path = vega_transcript::locate(kind, Some(id), cwd, &home).ok()?;
    if !path.symlink_metadata().ok()?.is_file() {
        return None;
    }
    // Claude logs may start with queue or file-history entries. A missing
    // header in this bounded prefix needs manual recovery, never a guess.
    let reader = BufReader::new(File::open(path).ok()?.take(1024 * 1024));
    for line in reader.lines().take(128) {
        let v: Value = serde_json::from_str(&line.ok()?).ok()?;
        let (session, dir) = match kind {
            Kind::Codex if v["type"] == "session_meta" => {
                (&v["payload"]["id"], &v["payload"]["cwd"])
            }
            Kind::Pi if v["type"] == "session" => (&v["id"], &v["cwd"]),
            Kind::Claude if v["cwd"].is_null() => continue,
            Kind::Claude => (&v["sessionId"], &v["cwd"]),
            _ => return None,
        };
        return Some(session == id && same_dir(dir.as_str()?, expected));
    }
    None
}

fn command(argv: &[String]) -> Option<&str> {
    Path::new(argv.first()?).file_name()?.to_str()
}

// Nothing past the argument separator describes the launch.
fn options(argv: &[String]) -> &[String] {
    &argv[..argv.iter().position(|a| a == "--").unwrap_or(argv.len())]
}

fn compatible_args(argv: &[String], kind: &str, id: &str) -> bool {
    let argv = options(argv);
    if command(argv) != Some(kind) {
        return false;
    }
    for (i, arg) in argv.iter().enumerate().skip(1) {
        let (flag, value) = arg
            .split_once('=')
            .map_or((arg.as_str(), None), |(k, v)| (k, Some(v)));
        if matches!(
            flag,
            "--continue" | "--last" | "--fork-session" | "fork" | "--cwd" | "--cd"
        ) || flag.starts_with("-C")
            || (kind != "codex" && flag.starts_with("-c"))
            || (flag.starts_with("-r") && flag != "-r")
        {
            return false;
        }
        let resume = (kind == "codex" && flag == "resume")
            || matches!(flag, "--session" | "--session-id" | "--resume" | "-r");
        if resume && value.or_else(|| argv.get(i + 1).map(String::as_str)) != Some(id) {
            return false;
        }
    }
    true
}

fn compatible(t: &Terminal, kind: &str, id: &str, dir: &Path) -> bool {
    super::spawn_record::valid_agent_name(&t.name)
        && same_dir(&t.launch_cwd, dir)
        && compatible_args(&t.argv, kind, id)
        // A retained terminal may now show a login shell. A direct harness
        // in the foreground must agree with the original session too.
        && t.foreground.as_ref().is_none_or(|p| {
            (Kind::from_herdr(&p.name).is_none() || p.name == kind)
                && (command(&p.argv).and_then(Kind::from_herdr).is_none()
                    || compatible_args(&p.argv, kind, id))
        })
        && t.agent.as_ref().is_none_or(|a| a.kind.is_empty() || a.kind == kind)
        && ["vega.kind","vega.harness"].iter().all(|key| t.meta.get(*key).is_none_or(|v| v == kind))
}

fn create(r: &SpawnRecord) -> Result<(), Failure> {
    let write = || {
        Failure::new(
            "state_write",
            "cannot import the local spawn record",
            "check the vega state directory permissions and disk space",
        )
    };
    let path = state::state_file_on("spawns", None, &r.pane).ok_or_else(write)?;
    let dir = path.parent().ok_or_else(write)?;
    fs::create_dir_all(dir).map_err(|_| write())?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir).map_err(|_| write())?;
    serde_json::to_writer(tmp.as_file_mut(), r).map_err(|_| write())?;
    // The daemon or a launch hook may have saved the record while we
    // checked the transcript. Never overwrite another writer's identity.
    tmp.persist_noclobber(path).map_err(|e| {
        if e.error.kind() == std::io::ErrorKind::AlreadyExists {
            Failure::new("spawn_exists", "a local spawn record already exists for this pane",
                "inspect the retained terminal with `vega mux show` and see `vega mux reopen --help`")
        } else {
            write()
        }
    })?;
    Ok(())
}

pub(super) fn run(target: &str, kind: &str, cwd: &str, session: &str) -> Result<(), Failure> {
    let mux = mux::current()?;
    let id = TerminalId::parse(target)
        .filter(|t| t.backend == Backend::Hc && t.machine.is_none())
        .filter(|_| machine().is_none() && mux.caps().shell_recovery)
        .ok_or_else(|| mismatch("import requires a local hc terminal ID"))?;
    if !session
        .as_bytes()
        .first()
        .is_some_and(u8::is_ascii_alphanumeric)
        || !session
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
    {
        return Err(mismatch("supply a session ID, not a path or a selector"));
    }
    let dir = Path::new(cwd)
        .canonicalize()
        .ok()
        .filter(|d| d.is_dir() && Path::new(cwd).is_absolute())
        .ok_or_else(|| mismatch("the absolute launch directory must still exist"))?;
    let t = mux.get(&id)?;
    if t.id != id || !compatible(&t, kind, session, &dir) {
        return Err(mismatch(
            "the retained terminal does not confirm this launch",
        ));
    }
    let harness = Kind::from_herdr(kind).ok_or_else(|| mismatch("unsupported harness"))?;
    if session_matches(harness, session, cwd, &dir) != Some(true) {
        return Err(mismatch(
            "the local harness log does not confirm this session and directory",
        ));
    }
    let parent = state::parent_of(&t.id.id, &t.name);
    let mode = state::known_mode_of(None, &id.id, &t.name)
        .or_else(|| t.meta.get("vega.mode").and_then(|s| Mode::parse(s)))
        .unwrap_or(if parent.is_some() {
            Mode::Headless
        } else {
            Mode::Headed
        });
    let extra = vega_herdr::resume::passthrough(options(&t.argv));
    let mut argv = vec![kind.to_owned()];
    argv.extend(
        vega_herdr::launch::default_args(kind)
            .iter()
            .map(|s| s.to_string()),
    );
    argv.extend(extra.iter().cloned());
    let record = SpawnRecord {
        backend: "hc".into(),
        pane: id.id,
        kind: kind.to_owned(),
        cwd: cwd.to_owned(),
        parent,
        name: t.name,
        mode: mode.as_str().into(),
        session: Some(session.to_owned()),
        argv,
        extra,
        ..Default::default()
    };
    create(&record)?;
    println!(
        "imported: {} ({} {})\nhelp: vega mux reopen {}",
        record.pane, kind, session, record.pane
    );
    Ok(())
}
