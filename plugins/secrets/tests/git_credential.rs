//! Offline process tests: isolated config/home, fake SSH, no secret store or API.
#![cfg(unix)]
use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::process::{Command, Output, Stdio};

fn command(dir: &std::path::Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_vega-secrets"));
    command
        .env_clear()
        .env("HOME", dir)
        .env("XDG_CONFIG_HOME", dir.join("config"))
        .env("XDG_STATE_HOME", dir.join("state"))
        .env(
            "PATH",
            format!("{}:/usr/bin:/bin", dir.join("bin").display()),
        )
        .env("CALLS", dir.join("calls"))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .current_dir(dir);
    command
}

fn run(mut command: Command, input: &str) -> Output {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

fn fake_ssh(dir: &std::path::Path, fail: bool) {
    fs::create_dir(dir.join("bin")).unwrap();
    let path = dir.join("bin/ssh");
    // Derive a fake credential at runtime; record argv only, never credential output.
    let body = if fail {
        "exit 1"
    } else {
        "expiry=$(($(date +%s) + 3590)); printf 'username=x-access-token\\npassword=fake_token\\npassword_expiry_utc=%s\\n\\n' \"$expiry\""
    };
    fs::write(&path, format!("#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"$CALLS\"\ncase \"$*\" in *ganymede*) exit 255;; esac\ncat >/dev/null\n{body}\n")).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
}

const REQUEST: &str = "protocol=https\nhost=github.com\npath=durandom/vega.git\n\n";

#[test]
fn helper_uses_default_then_fallback_without_persistence() {
    let dir = tempfile::tempdir().unwrap();
    fake_ssh(dir.path(), false);
    let mut cmd = command(dir.path());
    cmd.args(["git-credential", "get"]);
    let output = run(cmd, REQUEST);
    assert!(output.status.success());
    assert!(output.stderr.is_empty());
    assert!(String::from_utf8(output.stdout)
        .unwrap()
        .contains("password=fake_token\n"));
    let calls = fs::read_to_string(dir.path().join("calls")).unwrap();
    let calls: Vec<_> = calls.lines().collect();
    assert_eq!(calls.len(), 2);
    assert!(calls[0].ends_with("ganymede vega secrets git-credential serve"));
    assert!(calls[1].ends_with("proteus vega secrets git-credential serve"));
    assert!(!calls.iter().any(|c| c.contains("fake_token")));
    assert!(!dir.path().join("state").exists());
    assert!(!dir.path().join("config").exists());
    assert!(!dir.path().join(".git-credentials").exists());
}

#[test]
fn failure_emits_no_credentials_and_denial_stops_fallback() {
    let dir = tempfile::tempdir().unwrap();
    fake_ssh(dir.path(), true);
    // ganymede returns an authorization denial, not a connection failure.
    let path = dir.path().join("bin/ssh");
    fs::write(path, "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"$CALLS\"\nprintf fake_secret_do_not_echo\nprintf fake_secret_do_not_echo >&2\nexit 1\n").unwrap();
    let mut cmd = command(dir.path());
    cmd.args(["git-credential", "get"]);
    let output = run(cmd, REQUEST);
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    let error = String::from_utf8(output.stderr).unwrap();
    assert!(error.contains("credential_admin"));
    assert!(!error.contains("fake_secret"));
    assert_eq!(
        fs::read_to_string(dir.path().join("calls"))
            .unwrap()
            .lines()
            .count(),
        1
    );
}

#[test]
fn store_and_erase_do_not_touch_disk_or_transport() {
    let dir = tempfile::tempdir().unwrap();
    for op in ["store", "erase"] {
        let mut cmd = command(dir.path());
        cmd.args(["git-credential", op]);
        let output = run(cmd, "protocol=https\nhost=github.com\nusername=x-access-token\npassword=fake_secret_do_not_echo\n\n");
        assert!(output.status.success());
        assert!(output.stdout.is_empty());
        assert!(output.stderr.is_empty());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    }
}

#[test]
fn serve_rejects_shells_and_forged_caller_before_config_lookup() {
    let dir = tempfile::tempdir().unwrap();
    for original in ["sh", "vega secrets git-credential serve --caller rhea"] {
        let mut cmd = command(dir.path());
        cmd.args(["git-credential", "serve", "--caller", "triton"])
            .env("SSH_ORIGINAL_COMMAND", original);
        let output = run(cmd, REQUEST);
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        assert!(String::from_utf8(output.stderr)
            .unwrap()
            .contains("credential_forced_command"));
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    }
}

#[test]
fn git_itself_can_use_the_helper_protocol() {
    let dir = tempfile::tempdir().unwrap();
    fake_ssh(dir.path(), false);
    let binary = env!("CARGO_BIN_EXE_vega-secrets").replace('\'', "'\\''");
    let mut git = Command::new("git");
    git.env_clear()
        .env("HOME", dir.path())
        .env(
            "PATH",
            format!("{}:/usr/bin:/bin", dir.path().join("bin").display()),
        )
        .env("CALLS", dir.path().join("calls"))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .current_dir(dir.path())
        .args([
            "-c",
            "credential.helper=",
            "-c",
            &format!("credential.helper=!'{binary}' git-credential"),
            "-c",
            "credential.useHttpPath=true",
            "-c",
            "credential.interactive=false",
            "credential",
            "fill",
        ]);
    let frame = format!("capability[]=authtype\ncapability[]=state\nwwwauth[]=Basic realm=GitHub\nwwwauth[]=Bearer\n{REQUEST}");
    let output = run(git, &frame);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8(output.stdout)
        .unwrap()
        .contains("password=fake_token\n"));
    assert!(!dir.path().join(".git-credentials").exists());
}
