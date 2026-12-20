#![cfg(unix)]
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::process::Command;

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
