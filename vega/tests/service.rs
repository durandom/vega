#![cfg(unix)]
use std::io::Write;
use std::os::unix::{ffi::OsStringExt, fs::PermissionsExt};
use std::process::{Command, Stdio};

#[test]
fn service_child_inherits_streams_and_cwd_and_preserves_argv_and_status() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().canonicalize().unwrap();
    let python = home.join("python3");
    let script = "#!/bin/sh\n[ \"$1\" = -c ] && [ \"$3\" = cli ] || exit 99\nshift 3\nprintf '%s\\n' \"$@\"\nprintf '%s|%s|%s\\n' \"$VEGA_SERVICE_PROJECT\" \"$VEGA_SERVICE_PROJECT_ERROR\" \"$VEGA_SERVICE_BIN\"\npwd\necho diagnostic >&2\n/bin/cat\nexit 23\n";
    std::fs::write(&python, script).unwrap();
    std::fs::set_permissions(&python, std::fs::Permissions::from_mode(0o755)).unwrap();
    let command = || {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_vega"));
        cmd.env_clear()
            .env("HOME", &home)
            .env("XDG_CONFIG_HOME", home.join("config"))
            .env("XDG_DATA_HOME", home.join("data"))
            .env("XDG_STATE_HOME", home.join("state"))
            .env("XDG_CACHE_HOME", home.join("cache"))
            .env("PATH", &home)
            .current_dir(&home);
        cmd
    };
    let raw = std::ffi::OsString::from_vec(b"raw-\xff".to_vec());
    let mut child = command()
        .args(["service", "--", "ls"])
        .arg(&raw)
        .env("VEGA_SERVICE_PROJECT", "must-be-replaced")
        .env("VEGA_SERVICE_PROJECT_ERROR", "must-be-replaced")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"stdin bytes\n")
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(23));
    let image = std::fs::canonicalize(env!("CARGO_BIN_EXE_vega")).unwrap();
    let mut expected = b"--\nls\nraw-\xff\n".to_vec();
    expected.extend_from_slice(
        format!("||{}\n{}\nstdin bytes\n", image.display(), home.display()).as_bytes(),
    );
    assert_eq!(out.stdout, expected);
    assert_eq!(out.stderr, b"diagnostic\n");
    // Registration still resolves the canonical project before launching Python.
    let checkout = home.join("checkout");
    std::fs::create_dir(&checkout).unwrap();
    for args in [
        vec!["init", "-q"],
        vec![
            "remote",
            "add",
            "origin",
            "git@github.com:example/owner.git",
        ],
    ] {
        assert!(Command::new("git")
            .args(args)
            .current_dir(&checkout)
            .status()
            .unwrap()
            .success());
    }
    let out = command()
        .env(
            "PATH",
            format!("{}:{}", home.display(), std::env::var("PATH").unwrap()),
        )
        .env("VEGA_POST_HOST", "fixture-host")
        .current_dir(&checkout)
        .args([
            "service", "--json", "register", "--port", "5187", "--title", "Fixture",
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(23));
    assert!(
        String::from_utf8_lossy(&out.stdout).contains(&format!(
            "github.com/example/owner||{}\n{}\n",
            image.display(),
            checkout.display()
        )),
        "{out:?}"
    );
    // The in-process entry returns a shell-style signal status instead of exec.
    std::fs::write(&python, "#!/bin/sh\nkill -TERM $$\n").unwrap();
    let out = command().args(["service", "ls"]).output().unwrap();
    assert_eq!(out.status.code(), Some(143));
    std::fs::remove_file(python).unwrap();
    let out = command().args(["service", "ls"]).output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stdout).starts_with("error: python3 could not start ("));
    assert!(out.stderr.is_empty());
}
