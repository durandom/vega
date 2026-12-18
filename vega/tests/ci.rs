#![cfg(unix)]
#[path = "../../crates/vega-herdr/tests/fixtures/own-terminal.rs"]
mod common;

#[test]
fn registered_ci_watch_keeps_the_callers_terminal_identity() {
    let (dir, mut command) = common::fixture(env!("CARGO_BIN_EXE_vega"));
    command
        .env("VEGA_CI_GH", dir.path().join("offline-gh"))
        .args(["ci", "watch", "acme/repo#42"]);
    let out = command.output().unwrap();
    assert!(out.status.success(), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stdout).contains("watch: acme/repo#42 for t7"));
    let out = command
        .env("TEST_PARENT_PID", "4294967295")
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("not_in_terminal"));
}
