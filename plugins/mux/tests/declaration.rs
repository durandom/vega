//! No binary or live server can be reached from these declaration-only CLI tests.
#![cfg(all(unix, not(feature = "target-only")))]
use std::{fs, process::Command};

#[test]
fn every_terminal_command_refuses_rex_before_preparation_or_transport() {
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("config/vega");
    fs::create_dir_all(&config).unwrap();
    fs::write(config.join("mux.toml"), "backend = \"rex\"\n").unwrap();
    let commands: &[&[&str]] = &[
        &[],
        &["ls", "--json"],
        &["live", "--json"],
        &["show", "t7"],
        &["send", "t7", "hello"],
        &["send", "t7", "hello", "--now"],
        &["kill", "t7"],
        &["close", "t7"],
        &["dialog", "t7"],
        &["answer", "t7", "--text", "hello"],
        &["run", "--json", "--", "printf", "hello"],
        &[
            "spawn", "worker", "--kind", "codex", "--tier", "balanced", "--prompt", "task",
        ],
    ];
    for args in commands {
        let output = Command::new(env!("CARGO_BIN_EXE_vega-mux"))
            .args(*args)
            .env_clear()
            .env("HOME", root.path())
            .env("XDG_CONFIG_HOME", root.path().join("config"))
            .env("XDG_STATE_HOME", root.path().join("state"))
            .env("VEGA_POST_HOST", "callisto")
            .env("HC_TERMINAL_ID", "t7")
            .env("PATH", root.path().join("no-binaries"))
            .current_dir(root.path())
            .output()
            .unwrap();
        assert_eq!(
            output.status.code(),
            Some(1),
            "{args:?}: {}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let report = if args.first() == Some(&"live") {
            assert!(output.stdout.is_empty());
            String::from_utf8_lossy(&output.stderr)
        } else {
            String::from_utf8_lossy(&output.stdout)
        };
        assert!(report.contains("rex_not_implemented"), "{args:?}: {report}");
        assert!(
            report.contains("not implemented yet") && report.contains("callisto"),
            "{report}"
        );
    }
    assert!(!root.path().join(".claude.json").exists());
    assert!(!root.path().join(".codex/config.toml").exists());
}
