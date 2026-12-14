//! Declaration selection never falls back to hc on a Rex host.
#![cfg(all(unix, not(feature = "target-only")))]
use std::{fs, process::Command};

#[test]
fn rex_declaration_selects_rex_and_rejects_an_hc_address() {
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("config/vega");
    fs::create_dir_all(&config).unwrap();
    fs::write(config.join("mux.toml"), "backend = \"rex\"\n").unwrap();
    for (args, expected) in [
        (vec!["ls", "--json"], "rex_not_found"),
        (vec!["kill", "hc:t7"], "mux_mismatch"),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_vega-mux"))
            .args(&args)
            .env_clear()
            .env("HOME", root.path())
            .env("XDG_CONFIG_HOME", root.path().join("config"))
            .env("XDG_STATE_HOME", root.path().join("state"))
            .env("VEGA_POST_HOST", "callisto")
            .env("PATH", root.path().join("no-binaries"))
            .current_dir(root.path())
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(1));
        let report = String::from_utf8_lossy(&output.stdout);
        assert!(report.contains(expected), "{args:?}: {report}");
    }
    assert!(!root.path().join(".claude.json").exists());
    assert!(!root.path().join(".codex/config.toml").exists());
}
