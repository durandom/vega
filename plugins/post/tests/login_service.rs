#![cfg(all(unix, not(feature = "client-only")))]
//! The real CLI, private HOME/XDG directories, fake service managers, no daemon.
use serde_json::Value;
use std::{
    fs::{self, File},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Command,
};

struct Fixture {
    home: tempfile::TempDir,
}
impl Fixture {
    fn new() -> Self {
        let home = tempfile::tempdir().unwrap();
        for dir in [
            "bin",
            "config",
            "state/vega",
            "data",
            "run",
            "cache",
            ".local/bin",
            ".local/share/mise/shims",
        ] {
            fs::create_dir_all(home.path().join(dir)).unwrap();
        }
        std::os::unix::fs::symlink(
            env!("CARGO_BIN_EXE_vega-post"),
            home.path().join("bin/vega-post"),
        )
        .unwrap();
        for name in ["launchctl", "systemctl"] {
            let path = home.path().join("bin").join(name);
            fs::write(&path, "#!/bin/sh\necho \"$*\" >> \"$HOME/calls\"\nexit 1\n").unwrap();
            fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
        }
        Self { home }
    }
    fn root(&self) -> &Path {
        self.home.path()
    }
    fn run(&self, args: &[&str], success: bool) -> String {
        let h = self.root();
        let out = Command::new(h.join("bin/vega-post"))
            .env_clear()
            .env("HOME", h)
            .env(
                "PATH",
                std::env::join_paths([
                    h.join(".local/share/vega/shims/bin"),
                    h.join(".local/share/mise/installs/tool/old/bin"),
                    h.join("bin"),
                ])
                .unwrap(),
            )
            .env("XDG_CONFIG_HOME", h.join("config"))
            .env("XDG_STATE_HOME", h.join("state"))
            .env("XDG_DATA_HOME", h.join("data"))
            .env("XDG_CACHE_HOME", h.join("cache"))
            .env("XDG_RUNTIME_DIR", h.join("run"))
            .env("VEGA_TEST_NATIVE_HOST", "fixture")
            .env("VEGA_POST_HOST", "fixture-host")
            .env("HC_TERMINAL_ID", "fixture-terminal")
            .args(args)
            .output()
            .unwrap();
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(out.status.success(), success, "{text}");
        text
    }
    fn definition(&self) -> PathBuf {
        if cfg!(target_os = "macos") {
            self.root()
                .join("Library/LaunchAgents/vega.vegad-start.plist")
        } else {
            self.root()
                .join("config/systemd/user/vega-vegad-start.service")
        }
    }
    fn status(&self) -> Value {
        serde_json::from_str(&self.run(&["relay", "status", "--json"], true)).unwrap()
    }
    fn assert_no_manager_calls(&self) {
        assert!(!self.root().join("calls").exists());
    }
}

#[test]
fn install_reinstall_uninstall_leave_stopped_daemon_stopped() {
    let f = Fixture::new();
    let out = f.run(&["relay", "install"], true);
    assert!(out.contains("takes effect at next login"), "{out}");
    assert!(out.contains("relay: stopped; unchanged"), "{out}");
    let body = fs::read_to_string(f.definition()).unwrap();
    assert!(body.contains("relay") && body.contains("start"));
    assert!(!body.contains("HC_TERMINAL_ID"));
    assert!(!body.contains("/installs/"));
    assert!(!body.contains("/vega/shims"));
    assert!(body.contains("/.local/share/mise/shims"));
    let missing = f.root().join(".local/share/mise/installs/tool/old/bin");
    let snapshot = body.replacen("PATH=", &format!("PATH={}:", missing.display()), 1);
    fs::write(f.definition(), snapshot).unwrap();
    // A vanished pinned entry is advisory, in both JSON and text, even with
    // a healthy PATH in the caller. Reinstall replaces the old snapshot.
    let status = f.status();
    let warnings = status["login_service"]["warnings"].as_array().unwrap();
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0]
        .as_str()
        .unwrap()
        .contains("/installs/tool/old/bin"));
    let out = f.run(&["relay", "status"], true);
    assert!(
        out.contains("warning: pinned PATH directory is missing:"),
        "{out}"
    );
    fs::remove_file(f.root().join("calls")).unwrap();
    // Reinstall preserves a pinned value absent from the installing shell.
    fs::write(
        f.root().join("state/vega/vegad.env"),
        "VEGA_POST_HOST=fixture-host\nDOLT_REMOTE_USER=fixture-user\n",
    )
    .unwrap();
    f.run(&["relay", "install"], true);
    assert_eq!(fs::read_to_string(f.definition()).unwrap(), body);
    assert!(fs::read_to_string(f.root().join("state/vega/vegad.env"))
        .unwrap()
        .contains("DOLT_REMOTE_USER=fixture-user"));
    f.assert_no_manager_calls();
    let status = f.status();
    assert!(status["login_service"]["warnings"]
        .as_array()
        .unwrap()
        .is_empty());
    assert_eq!(status["running"], false);
    assert_eq!(status["login_service"]["state"], "installed");
    assert_eq!(status["login_service"]["loaded"], false);
    assert!(f
        .run(&["relay", "status"], true)
        .contains("login_service: installed"));
    fs::remove_file(f.root().join("calls")).unwrap();
    f.run(&["relay", "uninstall"], true);
    f.run(&["relay", "uninstall"], true);
    f.assert_no_manager_calls();
    assert!(!f.definition().exists());
    assert!(f.root().join("state/vega/vegad.env").is_file());
    assert_eq!(f.status()["login_service"]["state"], "not installed");
}

#[test]
fn install_and_rollback_preserve_the_held_daemon_lock_and_pid() {
    let f = Fixture::new();
    let path = f.root().join("state/vega/post-relay-fixture-host.lock");
    let pid = std::process::id().to_string();
    fs::write(&path, &pid).unwrap();
    let held = File::options().read(true).write(true).open(&path).unwrap();
    held.try_lock().unwrap();
    let out = f.run(&["relay", "install"], true);
    assert!(
        out.contains(&format!("relay: running (pid {pid}); unchanged")),
        "{out}"
    );
    f.run(&["relay", "install"], true);
    let no_op = f.run(&["relay", "start"], true);
    assert!(
        no_op.contains(&format!("relay: running (pid {pid})")),
        "{no_op}"
    );
    f.run(&["relay", "uninstall"], true);
    f.assert_no_manager_calls();
    let status = f.status();
    assert_eq!(status["running"], true);
    assert_eq!(status["pid"], pid);
    assert_eq!(fs::read_to_string(path).unwrap(), pid);
    assert!(held.try_lock().is_ok());
}

#[test]
fn install_refuses_a_legacy_supervisor_without_touching_it() {
    let f = Fixture::new();
    let legacy = f.definition().with_file_name(if cfg!(target_os = "macos") {
        "vega.post-relay.plist"
    } else {
        "vega-post-relay.service"
    });
    fs::create_dir_all(legacy.parent().unwrap()).unwrap();
    fs::write(&legacy, "legacy supervisor").unwrap();
    let out = f.run(&["relay", "install"], false);
    assert!(out.contains("legacy_unit"), "{out}");
    assert_eq!(fs::read_to_string(legacy).unwrap(), "legacy supervisor");
    assert!(!f.definition().exists());
    assert!(!f.root().join("state/vega/vegad.env").exists());
    f.assert_no_manager_calls();
}
