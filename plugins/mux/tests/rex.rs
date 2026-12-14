#![cfg(all(unix, not(feature = "target-only")))]
#[path = "../../../crates/vega-herdr/tests/fixtures/rex/cli.rs"]
mod fixture;
use fixture::{Fixture, BLOCK, SHELL};
use serde_json::{json, Value};
const EXE: &str = env!("CARGO_BIN_EXE_vega-mux");
#[test]
fn rex_cli_lifecycle_has_qualified_inventory_and_preserves_pending_brief() {
    let f = Fixture::new();
    f.control(json!({"alive":false}));
    let text = f.run(
        EXE,
        &[
            "spawn",
            "worker",
            "--kind",
            "codex",
            "--no-parent",
            "--prompt",
            "literal task",
            "--",
            "-m",
            "chosen",
        ],
    );
    assert!(text.contains(BLOCK), "{text}");
    assert!(
        text.contains("delivery: consumption unknown; brief retained"),
        "{text}"
    );
    let snapshot: Value =
        serde_json::from_str(&f.run(EXE, &["--backend", "rex", "ls", "--json"])).unwrap();
    let mismatch = f.output(EXE, &["--backend", "hc", "ls", "--json"]);
    assert!(!mismatch.status.success());
    assert!(String::from_utf8_lossy(&mismatch.stdout).contains("mux_mismatch"));
    let recovery = f.output(EXE, &["reopen", "worker"]);
    assert!(!recovery.status.success());
    assert!(String::from_utf8_lossy(&recovery.stdout).contains("shell recovery unavailable"));
    assert_eq!(snapshot["terminals"][0]["id"]["machine"], "rex-fixture");
    assert_eq!(snapshot["terminals"][0]["id"]["backend"], "rex");
    let record = vega_herdr::mux::TerminalId::parse(BLOCK)
        .unwrap()
        .storage_token();
    let state = f.root().join("state/vega");
    assert!(
        state
            .join("undelivered")
            .join(format!("local_{record}"))
            .exists(),
        "unknown consumption retains the brief"
    );
    f.assert_no_input();
    f.run(EXE, &["send", SHELL, "--now", "literal input"]);
    assert!(f
        .requests()
        .iter()
        .any(|r| r["method"] == "block.event" && r["params"]["event"]["type"] == "paste"));
    let text = f.run(EXE, &["show", BLOCK]);
    assert!(text.contains("wrap"), "{text}");
    f.run(EXE, &["kill", BLOCK]);
    f.run(EXE, &["close", BLOCK]);
    assert!(!f.root().join("forbidden").exists());
}
#[test]
fn failed_brief_storage_does_not_claim_retention() {
    let f = Fixture::new();
    f.control(json!({"alive":false}));
    std::fs::create_dir_all(f.root().join("state/vega")).unwrap();
    std::fs::write(
        f.root().join("state/vega/undelivered"),
        "cannot create brief directory",
    )
    .unwrap();
    let text = f.run(
        EXE,
        &[
            "spawn",
            "worker",
            "--kind",
            "codex",
            "--no-parent",
            "--prompt",
            "task",
            "--",
            "-m",
            "chosen",
        ],
    );
    assert!(!text.contains("brief retained"), "{text}");
    f.assert_no_input();
}

#[test]
fn cleanup_retains_unknown_paths_and_refuses_incomplete_or_remote_scans() {
    let f = Fixture::new();
    let live: Value = serde_json::from_str(&f.run(EXE, &["live", "--json"])).unwrap();
    assert_eq!(live["terminals"].as_array().unwrap().len(), 2);
    assert_eq!(
        live["terminals"][1]["id"],
        SHELL.replacen("rex:", "rex:rex-fixture/", 1)
    );
    f.control(json!({"finished":true}));
    let live: Value = serde_json::from_str(&f.run(EXE, &["live", "--json"])).unwrap();
    assert_eq!(live["terminals"].as_array().unwrap().len(), 1);
    f.control(json!({"unknown_cwd":true}));
    let live: Value = serde_json::from_str(&f.run(EXE, &["live", "--json"])).unwrap();
    assert!(live["terminals"][0]["cwd"].is_null());
    assert!(live["terminals"][0]["launch_cwd"].is_null());
    for control in [
        json!({"failed_session":true}),
        json!({"unclassified":true}),
        json!({"block_host":"foreign"}),
    ] {
        f.control(control);
        let o = f.output(EXE, &["live", "--json"]);
        assert!(!o.status.success());
        assert!(o.stdout.is_empty());
    }
    f.control(json!({"creator":"com.example.note"}));
    let live: Value = serde_json::from_str(&f.run(EXE, &["live", "--json"])).unwrap();
    assert!(live["terminals"].as_array().unwrap().is_empty());
    for args in [
        vec!["live", "--machine", "foreign", "--json"],
        vec![
            "kill",
            "rex:foreign/block:12345678-1234-1234-1234-123456789abc",
        ],
        vec!["run", "--keep", "--", "true"],
    ] {
        let o = f.output(EXE, &args);
        assert!(!o.status.success(), "{args:?}");
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        );
        assert!(
            text.contains("owning host") || text.contains("shell recovery"),
            "{args:?}: {text}"
        );
    }
    f.assert_no_input();
}
