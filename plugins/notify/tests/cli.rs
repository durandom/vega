//! Real CLI processes, isolated state and fake origins. No installed binary or broker.
use serde_json::Value;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};
fn command(state: &Path, host: &str) -> Command {
    let bin = state.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let mut c = Command::new(env!("CARGO_BIN_EXE_vega-notify"));
    c.env("PATH", &bin)
        .env("XDG_STATE_HOME", state)
        .env("XDG_RUNTIME_DIR", state.join("runtime"))
        .env("VEGA_POST_HOST", host)
        .env("XDG_CONFIG_HOME", state.join("config"))
        .env("VEGA_NATS_URL", "nats://127.0.0.1:1");
    c
}
fn script(path: &Path, content: &str) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(path, content).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}
fn run(state: &Path, host: &str, args: &[&str]) -> Output {
    command(state, host).args(args).output().unwrap()
}
fn note(state: &Path) -> Value {
    let dir = state.join("vega/notes");
    let path = std::fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .find(|p| p.extension().is_some_and(|e| e == "json"))
        .unwrap();
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}
fn remote(state: &Path, host: &str, id: u64, ack: bool) {
    let mut child = command(state, host)
        .args(["remote-update", "--from", "viewer"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(
            serde_json::json!({"id":id,"ack":ack})
                .to_string()
                .as_bytes(),
        )
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "{out:?}");
}
#[test]
fn asks_use_the_host_pinned_under_temp_home() {
    let home = tempfile::tempdir().unwrap();
    let state = home.path().join(".local/state");
    std::fs::create_dir_all(state.join("vega")).unwrap();
    std::fs::write(state.join("vega/vegad.env"), "VEGA_POST_HOST=io\n").unwrap();
    let output = command(&state, "unused")
        .env("HOME", home.path())
        .env_remove("VEGA_POST_HOST")
        .env_remove("XDG_STATE_HOME")
        .args([
            "info",
            "demo: hello -> w1:p1",
            "--key",
            "pinned-host",
            "--pane",
            "w1:p1",
            "--project",
            "demo",
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    assert_eq!(note(&state)["host"], "io");
}

#[test]
fn separate_origins_keep_asks_and_command_updates_origin_only() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let args = [
        "action",
        "demo: please test -> w1:p1",
        "--pane",
        "w1:p1",
        "--project",
        "demo",
        "--cmd",
        "test\u{1b}[31m now\u{1b}[0m",
        "--bead",
        "demo-1",
    ];
    for (dir, host) in [(a.path(), "a"), (b.path(), "b")] {
        let out = run(dir, host, &args);
        assert!(out.status.success(), "{out:?}");
        assert!(String::from_utf8_lossy(&out.stdout).contains("delivery pending"));
        assert!(String::from_utf8_lossy(&out.stdout).contains("notifier: ganymede offline"));
    }
    let first = note(a.path());
    let id = first["id"].as_u64().unwrap();
    assert_eq!(first["cmd"], "test now");
    assert_eq!(first["cause"], "ask:demo/w1:p1");
    assert_eq!(first["bead"], "demo-1");
    assert!(run(a.path(), "a", &args).status.success());
    assert_eq!(note(a.path())["id"], id);
    remote(a.path(), "a", id, true);
    assert!(note(a.path())["acked"].is_i64());
    assert!(note(b.path())["acked"].is_null());
    let list = run(a.path(), "a", &["list"]);
    assert!(list.status.success());
    let text = String::from_utf8_lossy(&list.stdout);
    assert!(text.contains("asks[1]"), "{text}");
    assert!(text.contains("test now"));
    remote(a.path(), "a", id, false);
    assert!(note(a.path())["resolved"].is_i64());
    assert!(note(b.path())["resolved"].is_null());
    let list = run(a.path(), "a", &[]);
    assert!(String::from_utf8_lossy(&list.stdout).contains("0 open asks"));
    assert!(run(b.path(), "b", &["resolve", "--pane", "w1:p1"])
        .status
        .success());
    assert!(note(b.path())["resolved"].is_i64());
    assert!(run(b.path(), "b", &["resolve", "--key", "demo/w1:p1"])
        .status
        .success());
}
#[test]
fn probes_help_and_usage_do_not_need_context_or_write_state() {
    let dir = tempfile::tempdir().unwrap();
    for flag in ["--version", "-v", "-V", "--skill", "--help"] {
        assert!(run(dir.path(), "a", &[flag]).status.success());
    }
    for cmd in ["info", "action", "urgent", "list", "resolve", "ack", "test"] {
        assert!(run(dir.path(), "a", &[cmd, "--help"]).status.success());
    }
    let out = run(dir.path(), "a", &["test", "toast"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stdout).contains("channel_unavailable"));
    let out = run(dir.path(), "a", &["test", "ntfy"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stdout).contains("phone channels land in a later build"));
    let out = run(
        dir.path(),
        "a",
        &["action", "demo: go -> pane", "--typo", "value"],
    );
    assert_eq!(out.status.code(), Some(2));
    assert!(!dir.path().join("vega/notes").exists());
}

#[test]
fn real_channel_probes_use_adapters_without_creating_notes() {
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    // The scratch endpoint has no UI; both names must report unavailability.
    let out = run(dir.path(), "a", &["test", "ui"]);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stdout).contains("channel_unavailable"));
    let desktop = if cfg!(target_os = "macos") {
        "osascript"
    } else {
        "notify-send"
    };
    script(
        &bin.join(desktop),
        "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"$XDG_STATE_HOME/desktop-args\"\n",
    );
    let out = run(dir.path(), "a", &["test", "macos"]);
    assert!(out.status.success(), "{out:?}");
    assert!(std::fs::read_to_string(dir.path().join("desktop-args"))
        .unwrap()
        .contains("test notification"));
    script(&bin.join(desktop), "#!/bin/sh\nexit 1\n");
    assert_eq!(
        run(dir.path(), "a", &["test", "macos"]).status.code(),
        Some(1)
    );
    assert!(!dir.path().join("vega/notes").exists());
    assert!(!dir.path().join("vega/notify").exists());
}

#[test]
fn missing_phone_configuration_warns_without_rejecting_the_ask() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("config/vega");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(
        root.join("notify.toml"),
        "[levels.action]\nchannels=['toast','macos']",
    )
    .unwrap();
    let out = run(
        dir.path(),
        "a",
        &[
            "action",
            "demo: test -> w1:p1",
            "--pane",
            "w1:p1",
            "--project",
            "demo",
        ],
    );
    assert!(out.status.success(), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stdout)
        .contains("channel ntfy is named in levels but has no [channels.ntfy] configuration"));
    assert_eq!(note(dir.path())["kind"], "ask");
}

#[test]
fn inbox_only_host_skips_the_registry_read() {
    let d = tempfile::tempdir().unwrap();
    let mut c = command(d.path(), "puck");
    let out = c
        .env("VEGA_POST_INBOX_ONLY", "puck")
        .arg("list")
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        text.contains("registry: off (inbox-only host: local agents only)"),
        "{text}"
    );
    assert!(!text.contains("this host's asks only"), "{text}");
}

#[test]
fn json_list_is_one_object_filters_projects_and_formats_errors() {
    let tmp = tempfile::tempdir().unwrap();
    for project in ["one", "two"] {
        let o = run(
            tmp.path(),
            "io",
            &[
                "info",
                "demo: hello -> t1",
                "--pane",
                "t1",
                "--project",
                project,
            ],
        );
        assert!(o.status.success());
    }
    let o = run(tmp.path(), "io", &["list", "--json", "--project", "one"]);
    assert!(o.status.success());
    let v: Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["schema"], 1);
    assert_eq!(v["asks"].as_array().unwrap().len(), 1);
    assert_eq!(v["asks"][0]["project"], "one");
    assert!(v["asks"][0]["id"].is_string());
    assert!(v["asks"][0]["line"].is_string());
    let o = run(tmp.path(), "io", &["--json", "--bad"]);
    assert_eq!(o.status.code(), Some(2));
    let v: Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["error"]["code"], "usage");
    assert!(v["error"]["hint"].is_string());
}

#[test]
fn list_exposes_recorded_no_channel_available_outcome_in_text_and_json() {
    let dir = tempfile::tempdir().unwrap();
    let raised = run(
        dir.path(),
        "a",
        &[
            "info",
            "demo: needs help -> pane",
            "--pane",
            "pane",
            "--project",
            "demo",
        ],
    );
    assert!(raised.status.success());
    let note = note(dir.path());
    let id = format!("a={}", note["id"].as_u64().unwrap());
    let mut sent = vega_notify::Sent::default();
    sent.outcomes.insert(
        id,
        vega_notify::Outcome {
            at: 100,
            level: "info".into(),
            message: "no channel available: ui unavailable; ntfy not configured".into(),
        },
    );
    sent.save(&dir.path().join("vega/notify/sent.json"))
        .unwrap();
    let output = run(dir.path(), "a", &["list"]);
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stdout).contains("no channel available"));
    let output = run(dir.path(), "a", &["list", "--json"]);
    assert!(output.status.success());
    let value: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(value["asks"][0]["delivery"]["message"]
        .as_str()
        .unwrap()
        .contains("no channel available"));
}
