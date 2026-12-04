#[path = "../../../crates/vega-herdr/tests/fixtures/own-terminal.rs"]
mod common;
#[test]
fn hc_watch_registers_own_address_and_rejects_stale_identity() {
    let (dir, mut c) = common::fixture(env!("CARGO_BIN_EXE_vega-ci"));
    c.env("VEGA_CI_GH", dir.path().join("offline-gh"))
        .args(["watch", "acme/repo#42"]);
    let o = c.output().unwrap();
    let text = String::from_utf8_lossy(&o.stdout);
    assert!(o.status.success(), "{text}");
    assert!(text.contains("t7"), "{text}");
    let o = c.env("TEST_PARENT_PID", "4294967295").output().unwrap();
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stdout).contains("not_in_terminal"));
}

#[test]
fn forced_issue_uses_the_same_address_for_unwatch() {
    let (dir, mut watch) = common::fixture(env!("CARGO_BIN_EXE_vega-ci"));
    let output = watch
        .env("VEGA_CI_GH", dir.path().join("offline-gh"))
        .args(["watch", "--issue", "42", "-R", "acme/repo"])
        .output()
        .unwrap();
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stdout).contains("watch: acme/repo#42 for t7"));
    let mut unwatch = std::process::Command::new(watch.get_program());
    unwatch.env_clear().envs(
        watch
            .get_envs()
            .filter_map(|(name, value)| Some((name, value?))),
    );
    let output = unwatch.args(["unwatch", "acme/repo#42"]).output().unwrap();
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stdout).contains("unwatched: acme/repo#42 for t7"));
}
