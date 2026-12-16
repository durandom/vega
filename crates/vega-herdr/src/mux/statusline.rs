//! Compact statusline projection (`$XDG_STATE_HOME/vega/statusline.json`).
//!
//! Written alongside `mux/inventory.json` only when statusline-relevant terminal
//! facts change, debounced by `inventory::Writer` (at most every 2 s). Errors log
//! once on state change and never panic or abort the daemon loop.

use super::{Backend, State, Terminal};
use crate::platform;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        OnceLock, RwLock,
    },
};

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);
static OVERLAY: OnceLock<RwLock<BTreeMap<String, OverlayFacts>>> = OnceLock::new();

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Projection {
    pub schema: u32,
    pub at: u64,
    pub terminals: BTreeMap<String, TerminalFacts>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalFacts {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub role: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub project: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub bead: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub parent: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub mail: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub git: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub effort: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub uac: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub notes: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub decisions: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub waiting: String,
}

/// Extra live facts computed on the `vegad` metadata loop (for example on Rex
/// where `hc label` does not round-trip metadata back onto `Terminal.meta`, or
/// while a `working` sentinel has an empty `vega.parent` label).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OverlayFacts {
    pub role: Option<String>,
    pub project: Option<String>,
    pub parent: Option<String>,
    pub mail: Option<String>,
    pub git: Option<String>,
    pub uac: Option<String>,
    pub notes: Option<String>,
    pub decisions: Option<String>,
    pub waiting: Option<String>,
}

fn overlay_cell() -> &'static RwLock<BTreeMap<String, OverlayFacts>> {
    OVERLAY.get_or_init(|| RwLock::new(BTreeMap::new()))
}

/// Replaces the process-wide `vegad` overlay snapshot without performing I/O.
pub fn set_overlay(next: BTreeMap<String, OverlayFacts>) {
    let mut guard = overlay_cell()
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    *guard = next;
}

pub fn current_overlay() -> BTreeMap<String, OverlayFacts> {
    overlay_cell()
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
}

pub fn path() -> Option<PathBuf> {
    platform::state_home().map(|p| p.join("vega/statusline.json"))
}

/// Sibling `statusline.json` next to `mux/inventory.json`.
pub fn sibling_of_inventory(inventory_path: &Path) -> PathBuf {
    match inventory_path.parent() {
        Some(parent) if parent.file_name().is_some_and(|n| n == "mux") => {
            parent.parent().map_or_else(
                || parent.join("statusline.json"),
                |root| root.join("statusline.json"),
            )
        }
        Some(parent) => parent.join("statusline.json"),
        None => PathBuf::from("statusline.json"),
    }
}

/// Normalize a parent pane reference (`"↑ t6p"`, `"hc:t6p"`, `"rex:..."`) for display.
pub fn normalize_parent(raw: &str) -> String {
    let trimmed = raw.trim().trim_start_matches('\u{2191}').trim();
    trimmed.strip_prefix("hc:").unwrap_or(trimmed).to_owned()
}

/// Normalize a terminal lookup key (`"t7"`, `"hc:t7"`, `"rex:host/block:<uuid>"`, `"block:<uuid>"`).
pub fn normalize_terminal_key(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix("rex:") {
        return match rest.split_once('/') {
            Some((_, block)) if block.starts_with("block:") => block.to_owned(),
            _ => rest.to_owned(),
        };
    }
    trimmed.strip_prefix("hc:").unwrap_or(trimmed).to_owned()
}

fn meta_str(meta: &BTreeMap<String, String>, key: &str) -> String {
    meta.get(key)
        .map(|s| s.trim().to_owned())
        .unwrap_or_default()
}

fn project_short(raw: &str) -> String {
    let trimmed = raw.trim();
    trimmed
        .rsplit('/')
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or(trimmed)
        .to_owned()
}

/// Extract statusline facts for one live terminal.
pub fn facts_from_terminal(t: &Terminal, local_owner: &str) -> Option<(String, TerminalFacts)> {
    if t.state != State::Live {
        return None;
    }
    let key = match (&t.id.backend, t.id.machine.as_deref()) {
        (_, None) => t.id.id.clone(),
        (_, Some(m)) if m == local_owner => t.id.id.clone(),
        (Backend::Hc, Some(_)) => t.id.address(),
        (Backend::Rex, Some(_)) => t.id.to_string(),
    };
    let bead = meta_str(&t.meta, "vega.bead");
    let raw_parent = {
        let p = meta_str(&t.meta, "vega.parent");
        if !p.is_empty() {
            p
        } else {
            let pid = meta_str(&t.meta, "parent.id");
            if !pid.is_empty() {
                pid
            } else {
                t.parent
                    .as_ref()
                    .map(|parent| {
                        if parent.backend == Backend::Hc
                            && parent.machine.as_deref() == Some(local_owner)
                        {
                            parent.id.clone()
                        } else {
                            parent.record_address()
                        }
                    })
                    .unwrap_or_default()
            }
        }
    };
    let parent = normalize_parent(&raw_parent);
    let mut role = meta_str(&t.meta, "vega.role");
    if role.is_empty() && (!bead.is_empty() || !parent.is_empty()) {
        role = "sentinel".into();
    }
    let mut project = meta_str(&t.meta, "vega.project");
    if project.is_empty() {
        let pid = meta_str(&t.meta, "vega.project-id");
        if !pid.is_empty() {
            project = project_short(&pid);
        }
    }
    let facts = TerminalFacts {
        role,
        project,
        bead,
        parent,
        mail: meta_str(&t.meta, "vega.mail"),
        git: meta_str(&t.meta, "vega.git"),
        effort: meta_str(&t.meta, "vega.effort"),
        uac: meta_str(&t.meta, "vega.uac"),
        notes: meta_str(&t.meta, "vega.notes"),
        decisions: meta_str(&t.meta, "vega.decisions"),
        waiting: meta_str(&t.meta, "vega.waiting"),
    };
    Some((key, facts))
}

/// Build the full statusline terminal table from live terminals plus an optional `vegad` overlay.
pub fn build_terminals(
    terminals: &[Terminal],
    local_owner: &str,
    overlay: &BTreeMap<String, OverlayFacts>,
) -> BTreeMap<String, TerminalFacts> {
    let mut map = BTreeMap::new();
    for t in terminals {
        let Some((key, mut facts)) = facts_from_terminal(t, local_owner) else {
            continue;
        };
        if let Some(ov) = overlay.get(&key) {
            apply_overlay(&mut facts, ov);
        }
        map.insert(key, facts);
    }
    map
}

fn apply_overlay(facts: &mut TerminalFacts, ov: &OverlayFacts) {
    if let Some(role) = &ov.role {
        if !role.is_empty() {
            facts.role.clone_from(role);
        }
    }
    if let Some(project) = &ov.project {
        if !project.is_empty() && facts.project.is_empty() {
            facts.project = project_short(project);
        }
    }
    if let Some(parent) = &ov.parent {
        let norm = normalize_parent(parent);
        if !norm.is_empty() && facts.parent.is_empty() {
            facts.parent = norm;
        }
    }
    if let Some(mail) = &ov.mail {
        facts.mail.clone_from(mail);
    }
    if let Some(git) = &ov.git {
        facts.git.clone_from(git);
    }
    if let Some(uac) = &ov.uac {
        facts.uac.clone_from(uac);
    }
    if let Some(notes) = &ov.notes {
        facts.notes.clone_from(notes);
    }
    if let Some(decisions) = &ov.decisions {
        facts.decisions.clone_from(decisions);
    }
    if let Some(waiting) = &ov.waiting {
        facts.waiting.clone_from(waiting);
    }
    if facts.role.is_empty() && (!facts.bead.is_empty() || !facts.parent.is_empty()) {
        facts.role = "sentinel".into();
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

/// Stateful, panic-free projector that writes `statusline.json` only when
/// statusline-relevant fields change and logs filesystem errors once on change.
#[derive(Default)]
pub struct Projector {
    published: Option<BTreeMap<String, TerminalFacts>>,
    last_error: Option<String>,
}

impl Projector {
    pub fn changed(&self, next: &BTreeMap<String, TerminalFacts>) -> bool {
        self.published.as_ref() != Some(next)
    }

    /// Writes `next` atomically to `path` if it differs from the last successful write.
    /// Never panics; returns `true` when `published` matches `next` afterwards.
    pub fn write_if_changed(&mut self, path: &Path, next: BTreeMap<String, TerminalFacts>) -> bool {
        if !self.changed(&next) {
            return true;
        }
        match write_atomic(path, &next) {
            Ok(()) => {
                self.published = Some(next);
                self.last_error = None;
                true
            }
            Err(msg) => {
                if self.last_error.as_deref() != Some(msg.as_str()) {
                    eprintln!("vegad: statusline projection: {msg}");
                    self.last_error = Some(msg);
                }
                false
            }
        }
    }

    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }
}

fn write_atomic(path: &Path, terminals: &BTreeMap<String, TerminalFacts>) -> Result<(), String> {
    let Some(dir) = path.parent() else {
        return Err(format!("{}: has no parent directory", path.display()));
    };
    fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let projection = Projection {
        schema: 1,
        at: now_ms(),
        terminals: terminals.clone(),
    };
    let bytes = serde_json::to_vec(&projection).map_err(|e| format!("serialize: {e}"))?;
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = dir.join(format!(".statusline.json.tmp-{}-{seq}", std::process::id()));
    if let Err(e) = fs::write(&tmp, bytes) {
        let _ = fs::remove_file(&tmp);
        return Err(format!("{}: {e}", tmp.display()));
    }
    if let Err(e) = platform::replace(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(format!("{}: {e}", path.display()));
    }
    Ok(())
}

/// Lookup one terminal's statusline facts from `state_home/vega/statusline.json`,
/// falling back to `state_home/vega/mux/inventory.json` when `statusline.json` is absent.
/// Returns `(facts, source_label)` when found.
pub fn lookup_in_state_dir(
    vega_state_dir: &Path,
    terminal_key: &str,
) -> Option<(TerminalFacts, &'static str)> {
    let wanted = normalize_terminal_key(terminal_key);
    if wanted.is_empty() {
        return None;
    }
    let statusline_path = vega_state_dir.join("statusline.json");
    match fs::read(&statusline_path) {
        Ok(bytes) => {
            if let Ok(proj) = serde_json::from_slice::<Projection>(&bytes) {
                let found = proj
                    .terminals
                    .get(&wanted)
                    .or_else(|| proj.terminals.get(terminal_key.trim()))
                    .cloned();
                return found.map(|f| (f, "statusline.json"));
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => {}
    }
    let inventory_path = vega_state_dir.join("mux/inventory.json");
    let bytes = fs::read(inventory_path).ok()?;
    let val: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    let terminals = val.get("terminals")?.as_array()?;
    let owner = crate::state::post_host();
    for item in terminals {
        let Ok(t) = serde_json::from_value::<Terminal>(item.clone()) else {
            continue;
        };
        let Some((key, facts)) = facts_from_terminal(&t, &owner) else {
            continue;
        };
        if key == wanted || t.id.to_string() == terminal_key.trim() || t.id.id == wanted {
            return Some((facts, "mux/inventory.json"));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample_terminal(address: &str, meta: &[(&str, &str)], parent: Option<&str>) -> Terminal {
        let mut labels = serde_json::Map::new();
        for (k, v) in meta {
            labels.insert((*k).to_owned(), json!(v));
        }
        let mut raw = json!({
            "address": address,
            "state": "live",
            "title": "Working",
            "labels": labels,
        });
        if let Some(p) = parent {
            raw["parent"] = json!(p);
        }
        super::super::hc::terminal(&raw).unwrap()
    }

    #[test]
    fn normalizes_parents_and_terminal_keys_without_double_arrows() {
        assert_eq!(normalize_parent("↑ t6p"), "t6p");
        assert_eq!(normalize_parent("↑ hc:t6p"), "t6p");
        assert_eq!(normalize_parent("hc:io/t6p"), "io/t6p");
        assert_eq!(
            normalize_parent("rex:proteus/block:12345678-1234-1234-1234-123456789abc"),
            "rex:proteus/block:12345678-1234-1234-1234-123456789abc"
        );
        assert_eq!(normalize_terminal_key("t2nv"), "t2nv");
        assert_eq!(normalize_terminal_key("hc:t2nv"), "t2nv");
        assert_eq!(
            normalize_terminal_key("rex:proteus/block:12345678-1234-1234-1234-123456789abc"),
            "block:12345678-1234-1234-1234-123456789abc"
        );
    }

    #[test]
    fn projector_skips_unchanged_writes_and_survives_io_errors_without_panicking() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("vega/statusline.json");
        let mut projector = Projector::default();

        let t1 = sample_terminal(
            "t2nv",
            &[
                ("vega.role", "sentinel"),
                ("vega.project", "vega"),
                ("vega.bead", "vega-m7q6m"),
                ("vega.parent", "↑ t6p"),
                ("vega.mail", "✉ 2"),
                ("vega.git", "✓"),
                ("vega.effort", "medium"),
            ],
            Some("t6p"),
        );
        let map = build_terminals(std::slice::from_ref(&t1), "proteus", &BTreeMap::new());
        assert!(projector.write_if_changed(&path, map.clone()));
        assert!(projector.last_error().is_none());
        let first_text = fs::read_to_string(&path).unwrap();
        let parsed: Projection = serde_json::from_str(&first_text).unwrap();
        assert_eq!(parsed.schema, 1);
        assert_eq!(parsed.terminals["t2nv"].parent, "t6p");
        assert_eq!(parsed.terminals["t2nv"].bead, "vega-m7q6m");

        // Unchanged statusline facts do not rewrite the file even if title changes.
        let mtime = fs::metadata(&path).unwrap().modified().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        let mut t1_retitled = t1;
        t1_retitled.title = "Different title".into();
        let same_map = build_terminals(&[t1_retitled], "proteus", &BTreeMap::new());
        assert!(!projector.changed(&same_map));
        assert!(projector.write_if_changed(&path, same_map));
        assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), mtime);

        // Make destination path a directory so atomic rename fails; must not panic.
        let bad_dir = dir.path().join("unwritable/statusline.json");
        fs::create_dir_all(&bad_dir).unwrap();
        let mut failing = Projector::default();
        assert!(!failing.write_if_changed(&bad_dir, map.clone()));
        assert!(failing.last_error().is_some());
        // Repeat error stays non-panicking and keeps the recorded error state.
        assert!(!failing.write_if_changed(&bad_dir, map));
    }

    #[test]
    fn lookup_prefers_statusline_json_and_falls_back_to_inventory_json() {
        let dir = tempfile::tempdir().unwrap();
        let vega_state = dir.path().join("vega");
        fs::create_dir_all(vega_state.join("mux")).unwrap();

        let t = sample_terminal(
            "t9",
            &[("vega.bead", "vega-fallback"), ("vega.git", "●")],
            Some("t1"),
        );
        let inv = super::super::inventory::snapshot(vec![t]);
        fs::write(
            vega_state.join("mux/inventory.json"),
            serde_json::to_vec(&inv).unwrap(),
        )
        .unwrap();

        let (fallback, src) = lookup_in_state_dir(&vega_state, "t9").unwrap();
        assert_eq!(src, "mux/inventory.json");
        assert_eq!(fallback.bead, "vega-fallback");
        assert_eq!(fallback.parent, "t1");
        assert_eq!(fallback.role, "sentinel");

        let mut projector = Projector::default();
        let mut terminals = BTreeMap::new();
        terminals.insert(
            "t9".into(),
            TerminalFacts {
                role: "sentinel".into(),
                bead: "vega-projected".into(),
                parent: "t1".into(),
                git: "✓".into(),
                ..Default::default()
            },
        );
        assert!(projector.write_if_changed(&vega_state.join("statusline.json"), terminals));
        let (projected, src) = lookup_in_state_dir(&vega_state, "t9").unwrap();
        assert_eq!(src, "statusline.json");
        assert_eq!(projected.bead, "vega-projected");
        assert_eq!(projected.git, "✓");
    }
}
