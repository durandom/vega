#![cfg(all(unix, not(feature = "target-only")))]
#[path = "../../../crates/vega-herdr/tests/fixtures/own-terminal.rs"]
mod common;
use std::io::Write;
use std::process::Stdio;

#[test]
fn remote_native_hc_parent_keeps_host_separate_for_denial_and_async_copy() {
    let (dir, mut c) = common::fixture(env!("CARGO_BIN_EXE_vega-mux"));
    let hc = dir.path().join("bin/hc");
    let script = std::fs::read_to_string(&hc).unwrap();
    std::fs::write(
        &hc,
        script.replace("\"parent\":\"t2\"", "\"parent\":\"io/t1\""),
    )
    .unwrap();
    c.args(["hook", "ask-parent"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped());
    let run = |c: &mut std::process::Command, tool: &str| {
        let mut child = c.spawn().unwrap();
        write!(
            child.stdin.take().unwrap(),
            "{}",
            serde_json::json!({"tool_name":tool,"tool_input":{"questions":[]}})
        )
        .unwrap();
        String::from_utf8(child.wait_with_output().unwrap().stdout).unwrap()
    };
    let text = run(&mut c, "request_user_input");
    assert!(text.contains("vega post send --host io t1"), "{text}");
    assert!(!text.contains("io/t1"), "{text}");
    let modes = dir.path().join("state/vega/modes");
    std::fs::create_dir_all(&modes).unwrap();
    std::fs::write(
        modes.join("local_hc-7437"),
        r#"{"name":"child","mode":"headed"}"#,
    )
    .unwrap();
    let vega = dir.path().join("bin/vega");
    std::fs::write(&vega, "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"$HOME/copy\"\n").unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&vega, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(run(&mut c, "request_user_input_async").is_empty());
    let copy = dir.path().join("copy");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    loop {
        if let Ok(text) = std::fs::read_to_string(&copy) {
            if text.starts_with("post\nsend\n--host\nio\nt1\n") {
                break;
            }
        }
        assert!(std::time::Instant::now() < deadline, "no parent copy");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(!dir.path().join("config/vega/mux.toml").exists());
}
#[test]
fn hc_hook_routes_native_parent_and_preserves_headed_mode() {
    let (dir, mut c) = common::fixture(env!("CARGO_BIN_EXE_vega-mux"));
    c.args(["hook", "ask-parent"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped());
    let run = |c: &mut std::process::Command| {
        let mut child = c.spawn().unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(br#"{"tool_name":"AskUserQuestion","tool_input":{"questions":[]}}"#)
            .unwrap();
        String::from_utf8(child.wait_with_output().unwrap().stdout).unwrap()
    };
    let text = run(&mut c);
    assert!(
        text.contains("deny") && text.contains("vega post send t2"),
        "{text}"
    );
    let parents = dir.path().join("state/vega/parents");
    std::fs::create_dir_all(&parents).unwrap();
    std::fs::write(
        parents.join("local_hc-7437"),
        r#"{"name":"child","parent":"w1:p2","host":"remote"}"#,
    )
    .unwrap();
    let text = run(&mut c);
    assert!(
        text.contains("vega post send --host remote w1:p2"),
        "{text}"
    );
    let modes = dir.path().join("state/vega/modes");
    std::fs::create_dir_all(&modes).unwrap();
    std::fs::write(
        modes.join("local_hc-7437"),
        r#"{"name":"child","mode":"headed"}"#,
    )
    .unwrap();
    assert!(run(&mut c).is_empty());
    c.env("TEST_PARENT_PID", "4294967295");
    assert!(run(&mut c).is_empty());
}
