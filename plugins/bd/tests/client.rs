#![cfg(unix)]
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::process::Command;

const HOST_CONFIG: &str = r#"
host = "sql.example"
port = 3306
user = "client"
tls = true
bd = "/usr/bin/false"
[projects."example.org/team/project"]
database = "CENTRAL"
prefix = "test"
project_id = "expected"
"#;

#[test]
fn scripts_keep_legacy_stdout_and_status_but_never_fall_back_after_opt_in() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let real = root.join("bd");
    fs::write(&real, "#!/bin/sh\necho \"$@\"\nexit 19\n").unwrap();
    fs::set_permissions(&real, fs::Permissions::from_mode(0o700)).unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_vega-bd"))
            .env_clear()
            .env("PATH", root)
            .env("HOME", root)
            .current_dir(root)
            .args(args)
            .output()
            .unwrap()
    };
    let out = run(&["run", "--", "list", "--json"]);
    assert_eq!(out.status.code(), Some(19));
    assert_eq!(out.stdout, b"list --json\n");
    assert_eq!(
        run(&["run", "--require-central", "--", "list"])
            .status
            .code(),
        Some(1)
    );
    fs::create_dir_all(root.join(".config/vega")).unwrap();
    fs::write(root.join(".config/vega/bd-central.toml"), "invalid-marker").unwrap();
    for args in [vec!["run", "--", "ready"], vec!["init"], vec!["resume"]] {
        let out = run(&args);
        assert_eq!(out.status.code(), Some(1));
        assert!(!String::from_utf8_lossy(&out.stdout).contains("invalid-marker"));
    }
}

#[test]
fn central_cli_explains_migration_and_reports_only_checked_registrations() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let config = root.join(".config/vega");
    fs::create_dir_all(&config).unwrap();
    fs::write(config.join("bd-central.toml"), HOST_CONFIG).unwrap();
    let call = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_vega-bd"))
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", &root)
            .current_dir(&root)
            .args(args)
            .output()
            .unwrap()
    };
    for (args, code) in [
        (vec!["init", "--adopt"], "central_adopt"),
        (vec!["resume"], "central_resume"),
    ] {
        let out = call(&args);
        assert_eq!(out.status.code(), Some(1));
        assert!(String::from_utf8_lossy(&out.stdout).contains(code));
    }
    let empty: serde_json::Value = serde_json::from_slice(&call(&["--json"]).stdout).unwrap();
    assert_eq!(
        empty,
        serde_json::json!({"schema":2,"mode":"central","endpoint":"sql.example:3306","projects":[]})
    );
    for args in [
        vec!["init", "-q"],
        vec![
            "remote",
            "add",
            "origin",
            "https://example.org/team/project.git",
        ],
    ] {
        assert!(Command::new("git")
            .current_dir(&root)
            .args(args)
            .status()
            .unwrap()
            .success());
    }
    let out = Command::new(env!("CARGO_BIN_EXE_vega-bd"))
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", &root)
        .env(
            "XDG_STATE_HOME",
            root.join("Library/Mobile Documents/state"),
        )
        .current_dir(&root)
        .arg("init")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(!root.join("Library").exists());
    let plain = call(&[]);
    assert!(plain.status.success());
    assert!(String::from_utf8_lossy(&plain.stdout).contains("0 registered"));
    assert!(String::from_utf8_lossy(&plain.stdout).contains("central SQL over TLS"));
    fs::write(
        config.join("bd-central.toml"),
        HOST_CONFIG
            .replace("sql.example", "beads-sql.tailc66a3b.ts.net")
            .replace("tls = true", "tls = false"),
    )
    .unwrap();
    let tailnet = call(&[]);
    assert!(tailnet.status.success());
    let display = String::from_utf8_lossy(&tailnet.stdout);
    assert!(display.contains("central SQL (tailnet required, SQL TLS off)"));
    assert!(!display.contains("over TLS"));
    assert!(!root.join(".beads").exists());
}

#[test]
fn central_status_reports_stale_registrations_without_guessing_health() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let key = "example.org/team/project";
    let common = root.join("old/.git");
    let encode = vega_herdr::project::encode_component;
    let records = root.join("vega/bd/projects/v2").join(encode(key));
    fs::create_dir_all(&records).unwrap();
    let record = serde_json::json!({"schema": 2, "project":key, "common_dir":common, "value": {
        "key":key, "common":common, "dir":root.join("old"),
        "database":"CENTRAL", "remote":"legacy", "data":root.join("old/.beads/dolt"),
        "bd":"/usr/bin/false", "since":1
    }});
    fs::write(
        records.join(format!("{}.json", encode(common.to_str().unwrap()))),
        record.to_string(),
    )
    .unwrap();
    fs::write(root.join("vega/bd-central.toml"), HOST_CONFIG).unwrap();
    let run = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_vega-bd"))
            .env_clear()
            .env("HOME", &root)
            .env("XDG_STATE_HOME", &root)
            .env("XDG_CONFIG_HOME", &root)
            .current_dir(&root)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success());
        String::from_utf8(out.stdout).unwrap()
    };
    let report = run(&["status", "--json", "--project", key]);
    let row = &serde_json::from_str::<serde_json::Value>(&report).unwrap()["projects"][0];
    assert_eq!(row["state"], "central_attachment");
    assert_eq!(row["project_id"], "expected");
    assert!(row.get("last_push").is_none());
    let other = run(&["status", "--json", "--project", "other"]);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&other).unwrap()["projects"],
        serde_json::json!([])
    );
    let plain = run(&["status"]);
    assert!(plain.contains("central_attachment") && plain.contains("Last recorded Git state"));
    assert!(!plain.contains("doctor"));
}
