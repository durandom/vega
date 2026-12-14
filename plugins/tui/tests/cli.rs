use std::process::Command;

#[test]
fn discovery_and_usage_do_not_need_vegad_or_a_terminal() {
    for flag in ["--help", "--skill", "--version", "-v", "-V"] {
        let result = Command::new(env!("CARGO_BIN_EXE_vega-tui"))
            .arg(flag)
            .env_clear()
            .output()
            .unwrap();
        assert!(result.status.success(), "{flag}: {result:?}");
        assert!(!result.stdout.is_empty());
    }
    let result = Command::new(env!("CARGO_BIN_EXE_vega-tui"))
        .arg("--typo")
        .env_clear()
        .output()
        .unwrap();
    assert_eq!(result.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&result.stdout).contains("valid flags:"));
    let result = Command::new(env!("CARGO_BIN_EXE_vega-tui"))
        .env_clear()
        .output()
        .unwrap();
    assert_eq!(result.status.code(), Some(1));
    #[cfg(unix)]
    assert!(String::from_utf8_lossy(&result.stdout).contains("interactive stdin and stdout"));
    #[cfg(not(unix))]
    assert!(String::from_utf8_lossy(&result.stdout).contains("requires Unix"));
}

#[cfg(unix)]
#[test]
fn pty_restores_terminal_on_quit_and_disconnect() {
    let result = Command::new("python3")
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/terminal_fixture.py"
        ))
        .arg(env!("CARGO_BIN_EXE_vega-tui"))
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
}
