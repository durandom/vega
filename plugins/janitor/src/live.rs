//! Facts read at view time, never cached: which pane works in a
//! checkout, and which tool installs come from one.

use std::env;
use std::fs;
use std::path::PathBuf;

use crate::scan::Entry;

/// Explicit local identity; never read the daemon's saved environment.
pub fn host() -> String {
    vega_herdr::state::host_token(
        &env::var("VEGA_POST_HOST")
            .ok()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(vega_herdr::local_host),
    )
}

/// Optional diagnostic input, rendered with the established health/error shapes.
pub fn health() -> String {
    let health = env::var("VEGA_JANITOR_HEALTH")
        .ok()
        .and_then(|s| serde_json::from_str::<vega_herdr::daemon_health::Health>(&s).ok());
    let now = crate::index::now();
    if let Some(native) = health.as_ref().and_then(|h| h.native.as_ref()) {
        return native.render(&host(), now);
    }
    vega_herdr::daemon_health::render(health.as_ref(), now)
}

const INVENTORY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);
const MAX_INVENTORY: usize = 1024 * 1024;

#[derive(serde::Deserialize)]
struct Inventory {
    schema: u32,
    at: u64,
    host: String,
    terminals: Vec<Location>,
}

#[derive(serde::Deserialize)]
struct Location {
    id: String,
    cwd: Option<String>,
    launch_cwd: Option<String>,
}

fn unavailable() -> vega_herdr::Failure {
    vega_herdr::Failure::new(
        "live_inventory",
        "complete local terminal inventory unavailable",
        "retain checkouts; supply VEGA_JANITOR_INVENTORY or JANITOR_TERMINALS_CMD and retry",
    )
}

/// Every local live terminal, including shells. Missing, invalid or incomplete
/// inputs become unknown coverage in the views, never a successful empty list.
pub fn panes() -> Result<Vec<(String, String)>, vega_herdr::Failure> {
    match env::var_os("VEGA_JANITOR_INVENTORY") {
        Some(json) => locations(json.to_str().ok_or_else(unavailable)?.as_bytes(), &host()),
        None => {
            let command = env::var("JANITOR_TERMINALS_CMD").map_err(|_| unavailable())?;
            command_locations(&command, &host(), INVENTORY_TIMEOUT)
        }
    }
}

fn command_locations(
    command: &str,
    host: &str,
    timeout: std::time::Duration,
) -> Result<Vec<(String, String)>, vega_herdr::Failure> {
    if command.trim().is_empty() {
        return Err(unavailable());
    }
    #[cfg(unix)]
    let mut cmd = std::process::Command::new("/bin/sh");
    #[cfg(unix)]
    cmd.args(["-c", command]);
    #[cfg(windows)]
    let mut cmd = std::process::Command::new("cmd.exe");
    #[cfg(windows)]
    cmd.args(["/C", command]);
    let out = vega_herdr::output_within(&mut cmd, timeout)
        .map_err(|_| unavailable())?
        .filter(|out| out.status.success())
        .ok_or_else(unavailable)?;
    locations(&out.stdout, host)
}

fn locations(json: &[u8], host: &str) -> Result<Vec<(String, String)>, vega_herdr::Failure> {
    if json.len() > MAX_INVENTORY {
        return Err(unavailable());
    }
    let inventory: Inventory = serde_json::from_slice(json).map_err(|_| unavailable())?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64;
    if inventory.schema != 1
        || inventory.host != host
        || inventory.at > now.saturating_add(5_000)
        || now.saturating_sub(inventory.at) > 30_000
    {
        return Err(unavailable());
    }
    let realpath = |path: Option<String>| {
        let path = PathBuf::from(path?);
        path.is_absolute()
            .then(|| path.canonicalize().ok())
            .flatten()?
            .to_str()
            .map(str::to_owned)
    };
    inventory
        .terminals
        .into_iter()
        .map(|row| {
            if row.id.trim().is_empty() {
                return Err(unavailable());
            }
            let cwd = realpath(row.cwd)
                .or_else(|| realpath(row.launch_cwd))
                .ok_or_else(unavailable)?;
            Ok((cwd, row.id))
        })
        .collect()
}

/// (install source path, label like `uv castra` or `cargo vega`).
pub fn installs() -> Vec<(String, String)> {
    let home = env::var("HOME").unwrap_or_default();
    let mut out = Vec::new();
    let uv_tools = env::var("UV_TOOL_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from(&home).join(".local/share/uv/tools"));
    if let Ok(rd) = fs::read_dir(&uv_tools) {
        for e in rd.flatten() {
            let Ok(text) = fs::read_to_string(e.path().join("uv-receipt.toml")) else {
                continue;
            };
            let tool = e.file_name().to_string_lossy().into_owned();
            for path in uv_receipt_paths(&text) {
                out.push((path, format!("uv {tool}")));
            }
        }
    }
    let mut crates = vec![
        PathBuf::from(&home).join(".cargo/.crates2.json"),
        PathBuf::from(&home).join(".local/.crates2.json"),
    ];
    if let Ok(c) = env::var("CARGO_HOME") {
        crates.push(PathBuf::from(c).join(".crates2.json"));
    }
    crates.dedup();
    for f in crates {
        if let Ok(text) = fs::read_to_string(&f) {
            out.extend(cargo_paths(&text));
        }
    }
    out.sort();
    out.dedup();
    out
}

/// `editable = "/p"` and `directory = "/p"` sources in a uv tool receipt.
fn uv_receipt_paths(receipt: &str) -> Vec<String> {
    ["editable = \"", "directory = \""]
        .iter()
        .flat_map(|key| {
            receipt.match_indices(key).filter_map(|(i, _)| {
                let rest = &receipt[i + key.len()..];
                rest.split_once('"').map(|(p, _)| p.to_string())
            })
        })
        .collect()
}

/// `name ver (path+file:///p)` keys of a cargo `.crates2.json`.
fn cargo_paths(json: &str) -> Vec<(String, String)> {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(json) else {
        return Vec::new();
    };
    v["installs"]
        .as_object()
        .map(|m| {
            m.keys()
                .filter_map(|k| {
                    let (name, rest) = k.split_once(' ')?;
                    let path = rest.split_once("(path+file://")?.1.strip_suffix(')')?;
                    Some((path.to_string(), format!("cargo {name}")))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The entry whose path holds `p`, deepest first (nested clones win).
pub fn owner<'a>(entries: &'a [Entry], p: &str) -> Option<&'a Entry> {
    entries
        .iter()
        .filter(|e| !e.prunable && (p == e.path || p.starts_with(&format!("{}/", e.path))))
        .max_by_key(|e| e.path.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inventory(terminals: serde_json::Value) -> serde_json::Value {
        serde_json::json!({"schema":1, "at":crate::index::now() as u64 * 1000,
            "host":"fixture", "terminals":terminals})
    }

    #[test]
    fn injected_inventory_keeps_shells_and_agents_and_resolves_paths() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_str().unwrap();
        let value = inventory(serde_json::json!([
            {"id":"t1", "cwd":path, "agent":"codex"},
            {"id":"rex:fixture/block:12345678-1234-1234-1234-123456789abc",
             "cwd":null, "launch_cwd":path}
        ]));
        let rows = locations(value.to_string().as_bytes(), "fixture").unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(
            rows[0],
            (
                dir.path().canonicalize().unwrap().to_str().unwrap().into(),
                "t1".into()
            )
        );
        assert_eq!(rows[0].0, rows[1].0);
        #[cfg(unix)]
        {
            let link = dir.path().join("link");
            std::os::unix::fs::symlink(dir.path(), &link).unwrap();
            let value = inventory(serde_json::json!([{"id":"t1", "cwd":link}]));
            assert_eq!(
                locations(value.to_string().as_bytes(), "fixture").unwrap(),
                vec![rows[0].clone()]
            );
        }
    }

    #[test]
    fn unknown_coverage_is_distinct_from_a_complete_empty_inventory() {
        use serde_json::json;
        let empty = inventory(json!([]));
        assert_eq!(
            locations(empty.to_string().as_bytes(), "fixture").unwrap(),
            Vec::<(String, String)>::new()
        );
        for value in [
            json!({}),
            json!({"schema":1,"terminals":[]}),
            inventory(json!([{"id":"t1", "cwd":null, "launch_cwd":null}])),
            inventory(json!([{"id":"t1", "cwd":"relative"}])),
            inventory(json!([{"id":"", "cwd":"/"}])),
            inventory(json!([{"id":"t1", "cwd":"/"}, {"id":"t2"}])),
            inventory(json!(null)),
        ] {
            assert!(
                locations(value.to_string().as_bytes(), "fixture").is_err(),
                "{value}"
            );
        }
        for (field, value) in [
            ("schema", json!(2)),
            ("host", json!("remote")),
            ("at", json!(0)),
            ("at", json!(u64::MAX)),
        ] {
            let mut value_with_bad_field = empty.clone();
            value_with_bad_field[field] = value;
            assert!(locations(value_with_bad_field.to_string().as_bytes(), "fixture").is_err());
        }
        assert!(locations(b"not JSON", "fixture").is_err());
        assert!(locations(&vec![b' '; MAX_INVENTORY + 1], "fixture").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn legacy_command_source_is_bounded_and_failures_stay_unknown() {
        let budget = std::time::Duration::from_secs(2);
        let json = inventory(serde_json::json!([]));
        assert_eq!(
            command_locations(&format!("printf '%s' '{json}'"), "fixture", budget).unwrap(),
            Vec::<(String, String)>::new()
        );
        for command in ["", "exit 1", "printf 'broken'"] {
            assert!(command_locations(command, "fixture", budget).is_err());
        }
        assert!(command_locations(
            "exec sleep 30",
            "fixture",
            std::time::Duration::from_millis(50)
        )
        .is_err());
    }

    #[test]
    fn reads_receipts() {
        let uv = "[tool]\nrequirements = [{ name = \"castra\", editable = \"/src/castra\" }]\n";
        assert_eq!(uv_receipt_paths(uv), vec!["/src/castra"]);
        let cargo = r#"{"installs":{"vega 0.1.0 (path+file:///src/vega/vega)":{},"rg 14 (registry+https://x)":{}}}"#;
        assert_eq!(
            cargo_paths(cargo),
            vec![("/src/vega/vega".to_string(), "cargo vega".to_string())]
        );
    }
}
