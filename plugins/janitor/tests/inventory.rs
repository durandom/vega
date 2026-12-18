//! Standalone input boundaries, with no live daemon, terminal or home access.
#![cfg(unix)]

use serde_json::json;
use std::{fs, os::unix::fs::PermissionsExt, process::Command};

fn command(root: &std::path::Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_vega-janitor"));
    command
        .env_clear()
        .env("HOME", root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_STATE_HOME", root.join("state"))
        .env("XDG_CACHE_HOME", root.join("cache"))
        .env("XDG_DATA_HOME", root.join("data"))
        .env("XDG_RUNTIME_DIR", root.join("run"))
        .env("VEGA_JANITOR_ROOTS", root.join("src"))
        .env("VEGA_POST_HOST", "fixture")
        .env(
            "PATH",
            format!("{}:/usr/bin:/bin", root.join("bin").display()),
        )
        .current_dir(root);
    command
}

fn run(command: &mut Command) -> String {
    let out = command.output().unwrap();
    assert!(out.status.success(), "{out:?}");
    assert!(out.stderr.is_empty(), "{out:?}");
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn standalone_offline_scan_and_inventory_selection_do_not_reach_the_hub() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::create_dir(root.join("src")).unwrap();
    fs::create_dir(root.join("bin")).unwrap();
    for tool in ["hc", "rex", "vega", "vega-mux"] {
        let path = root.join("bin").join(tool);
        fs::write(&path, "#!/bin/sh\ntouch \"$HOME/forbidden\"\nexit 90\n").unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }
    assert!(run(command(root).arg("scan")).contains("scanned: 0 checkouts"));
    let offline = run(command(root).arg("report"));
    assert!(offline.contains("live state unknown"));
    assert!(offline.contains("cleanup suggestions withheld"));

    let empty = json!({"schema":1,"host":"fixture","at":
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64,
        "terminals":[]}).to_string();
    let output = run(command(root)
        .arg("report")
        .env("VEGA_JANITOR_INVENTORY", &empty)
        .env("JANITOR_TERMINALS_CMD", "vega mux live --json"));
    assert!(output.contains("report: read-only"));
    assert!(!output.contains("live state unknown"));
    // A selected broken input must not fall through to a different source.
    assert!(run(command(root)
        .arg("report")
        .env("VEGA_JANITOR_INVENTORY", "")
        .env("JANITOR_TERMINALS_CMD", "vega mux live --json"))
    .contains("live state unknown"));
    assert!(!root.join("forbidden").exists());

    let output = run(command(root)
        .arg("report")
        .env("JANITOR_TERMINALS_CMD", "printf '%s' \"$TEST_INVENTORY\"")
        .env("TEST_INVENTORY", &empty));
    assert!(output.contains("report: read-only"));
    assert!(run(command(root)
        .arg("report")
        .env("JANITOR_TERMINALS_CMD", "exit 1"))
    .contains("live state unknown"));

    // Hub-owned files do not silently supply identity or loop-health input.
    fs::create_dir_all(root.join("config/vega")).unwrap();
    fs::write(root.join("config/vega/vegad.env"), "VEGA_POST_HOST=other\n").unwrap();
    let health = json!({"at":std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs(),"samples":{}}).to_string();
    fs::write(root.join("state/vega/vegad-health.json"), &health).unwrap();
    let mut local = serde_json::from_str::<serde_json::Value>(&empty).unwrap();
    local["host"] = json!(vega_herdr::state::host_token(&vega_herdr::local_host()));
    assert!(run(command(root)
        .arg("report")
        .env_remove("VEGA_POST_HOST")
        .env("VEGA_JANITOR_INVENTORY", local.to_string()))
    .contains("report: read-only"));
    assert!(run(command(root).arg("report")).contains("vegad: unknown"));
    assert!(run(command(root)
        .arg("report")
        .env("VEGA_JANITOR_HEALTH", health))
    .contains("vegad: within loop budgets"));
    assert!(!root.join("forbidden").exists());
}
