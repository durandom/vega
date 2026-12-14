#![cfg(all(unix, not(feature = "client-only")))]
//! Actual health CLI, real scratch lock/status/heartbeat, fake read-only mux.
use serde_json::{json, Value};
use std::{
    fs::{self, File},
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::Path,
    process::{Command, Output},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}
fn script(path: &Path, text: &str) {
    fs::write(path, text).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}
struct Fixture {
    home: tempfile::TempDir,
    held: Option<File>,
}
impl Fixture {
    fn new() -> Self {
        let home = tempfile::tempdir().unwrap();
        let h = home.path();
        for dir in [
            "bin",
            ".local/bin",
            "state/vega/mux",
            "runtime",
            "config",
            "cache",
        ] {
            fs::create_dir_all(h.join(dir)).unwrap();
        }
        let py = Command::new("python3")
            .args(["-c", "import sys; print(sys.executable)"])
            .output()
            .unwrap();
        let py = String::from_utf8(py.stdout).unwrap();
        script(
            &h.join("bin/hc"),
            &format!("#!{}\n{}", py.trim(), include_str!("fixtures/hc-health.py")),
        );
        script(&h.join("bin/date"), "#!/bin/sh\necho test-time\n");
        script(
            &h.join(".local/bin/vega-post"),
            "#!/bin/sh\n[ \"$*\" = --version ] || exit 72\ncat \"$HOME/installed-version\"\n",
        );
        fs::write(h.join("mux-mode"), "ok").unwrap();
        let version = Command::new(env!("CARGO_BIN_EXE_vega-post"))
            .arg("--version")
            .output()
            .unwrap();
        assert!(version.status.success());
        fs::write(h.join("installed-version"), version.stdout).unwrap();
        let lock_path = h.join("state/vega/post-relay-testhost.lock");
        fs::write(&lock_path, std::process::id().to_string()).unwrap();
        let lock = File::options()
            .read(true)
            .write(true)
            .open(lock_path)
            .unwrap();
        lock.try_lock().unwrap();
        let fixture = Self {
            home,
            held: Some(lock),
        };
        let exe = fixture.home.path().join(".local/bin/vega-post");
        let m = fs::metadata(&exe).unwrap();
        let version = fs::read_to_string(fixture.home.path().join("installed-version")).unwrap();
        fixture.write("post-relay-testhost.json", &json!({
            "pid": std::process::id(), "version": version.trim().strip_prefix("vega-post ").unwrap(),
            "exe": exe, "exe_id": format!("{}:{}:{}:{}.{}", m.dev(), m.ino(), m.len(), m.mtime(), m.mtime_nsec()),
            "started_ms": now()
        }));
        fixture.broker("connected");
        fixture.heartbeat(now());
        fixture
    }
    fn write(&self, name: &str, value: &Value) {
        fs::write(
            self.home.path().join("state/vega").join(name),
            value.to_string(),
        )
        .unwrap();
    }
    fn heartbeat(&self, at: u64) {
        self.write(
            "mux/inventory.rev",
            &json!({"rev":"test-revision", "at":at}),
        );
    }
    fn broker(&self, state: &str) {
        fs::write(
            self.home
                .path()
                .join("state/vega/post-relay-testhost.broker"),
            state,
        )
        .unwrap();
    }
    fn state(&self, change: impl FnOnce(&mut Value)) {
        let path = self.home.path().join("state/vega/post-relay-testhost.json");
        let mut v = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        change(&mut v);
        self.write("post-relay-testhost.json", &v);
    }
    fn run(&self, args: &[&str]) -> Output {
        let h = self.home.path();
        let start = Instant::now();
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_vega-post"));
        cmd.env_clear()
            .env("HOME", h)
            .env("XDG_STATE_HOME", h.join("state"))
            .env("XDG_CONFIG_HOME", h.join("config"))
            .env("XDG_RUNTIME_DIR", h.join("runtime"))
            .env("XDG_CACHE_HOME", h.join("cache"))
            .env("HC_SESSION", h.join("scratch-core"))
            .env("VEGA_POST_HOST", "testhost")
            .env("PATH", format!("{}:/usr/bin:/bin", h.join("bin").display()))
            .args(["relay", "check"])
            .args(args);
        let out = vega_herdr::output_within(&mut cmd, Duration::from_secs(12))
            .unwrap()
            .expect("health check must terminate");
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "health took {:?}",
            start.elapsed()
        );
        out
    }
    fn check(&self, failures: &[&str]) -> Value {
        let out = self.run(&["--json"]);
        let v: Value = serde_json::from_slice(&out.stdout)
            .unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&out.stdout)));
        assert_eq!(
            out.status.code(),
            Some(i32::from(!failures.is_empty())),
            "{v}"
        );
        assert_eq!(v["ok"], failures.is_empty(), "{v}");
        let checks = v["checks"].as_array().unwrap();
        let failed: Vec<_> = checks
            .iter()
            .filter(|c| c["ok"] == false)
            .map(|c| c["name"].as_str().unwrap())
            .collect();
        assert_eq!(failed, failures, "{v}");
        assert_eq!(checks.len(), 5);
        assert!(v["omitted"][0].as_str().unwrap().contains("delivery"));
        assert!(
            out.stderr.is_empty(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        // Every probe must be a read. No sender, core lifecycle or Rex commands.
        assert!(fs::read_to_string(self.home.path().join("mux-reads"))
            .unwrap()
            .lines()
            .all(|l| l == "terminal.list"));
        v
    }
}

#[test]
fn healthy_and_known_local_mode_pass() {
    let f = Fixture::new();
    f.check(&[]);
    f.broker("local (no broker configured: VEGA_NATS_URL, ~/.config/vega/nats.url)");
    f.check(&[]);
    let out = f.run(&[]);
    assert!(out.status.success());
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("checks[5]{name,ok,detail}:"));
    assert!(text.contains("login_service:"));
    for name in ["vegad", "version", "broker", "mux", "inventory"] {
        assert!(text.contains(&format!("  {name},true,")), "{text}");
    }
    assert!(text.contains("\"local (no broker configured:"));
}

#[test]
fn login_service_is_information_and_does_not_change_the_health_verdict() {
    let f = Fixture::new();
    assert_eq!(f.check(&[])["login_service"]["state"], "not installed");
    let h = f.home.path();
    for manager in ["launchctl", "systemctl"] {
        script(
            &h.join("bin").join(manager),
            "#!/bin/sh\nprintf 'LoadState=loaded\\nActiveState=active\\nstate = not running\\n'\n",
        );
    }
    let path = if cfg!(target_os = "macos") {
        h.join("Library/LaunchAgents/vega.vegad-start.plist")
    } else {
        h.join("config/systemd/user/vega-vegad-start.service")
    };
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, "fixture service").unwrap();
    if cfg!(target_os = "linux") {
        let link = path
            .parent()
            .unwrap()
            .join("default.target.wants/vega-vegad-start.service");
        fs::create_dir_all(link.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&path, link).unwrap();
    }
    let report = f.check(&[]);
    assert_eq!(report["login_service"]["state"], "installed");
    assert_eq!(report["login_service"]["loaded"], true);
    assert_eq!(
        report["login_service"]["runtime"],
        if cfg!(target_os = "macos") {
            "not running"
        } else {
            "active"
        }
    );
}
#[test]
fn stopped_and_missing_or_wrong_pid_status_fail() {
    let mut f = Fixture::new();
    drop(f.held.take());
    f.check(&["vegad", "version", "broker"]);
    let f = Fixture::new();
    f.state(|v| v["pid"] = json!(0));
    f.check(&["version"]);
    fs::remove_file(f.home.path().join("state/vega/post-relay-testhost.json")).unwrap();
    f.check(&["version"]);
}
#[test]
fn mismatched_unknown_or_stale_version_fails() {
    let f = Fixture::new();
    f.state(|v| v["version"] = json!("old version"));
    f.check(&["version"]);
    f.state(|v| v["version"] = Value::Null);
    f.check(&["version"]);
    let f = Fixture::new();
    f.state(|v| v["exe_id"] = json!("replaced image"));
    f.check(&["version"]);
    let f = Fixture::new();
    fs::remove_file(f.home.path().join(".local/bin/vega-post")).unwrap();
    f.check(&["version"]);
}
#[test]
fn unknown_or_missing_broker_fails() {
    let f = Fixture::new();
    for state in ["", "unknown", "identity quiesced (migration)"] {
        f.broker(state);
        f.check(&["broker"]);
    }
    fs::remove_file(f.home.path().join("state/vega/post-relay-testhost.broker")).unwrap();
    f.check(&["broker"]);
}
#[test]
fn mux_error_malformed_missing_and_timeout_fail() {
    let f = Fixture::new();
    for mode in ["error", "malformed", "stall"] {
        fs::write(f.home.path().join("mux-mode"), mode).unwrap();
        f.check(&["mux"]);
    }
    fs::remove_file(f.home.path().join("bin/hc")).unwrap();
    // No mux read is logged in the missing-binary case; prior reads remain.
    f.check(&["mux"]);
}
#[test]
fn missing_malformed_old_and_future_inventory_fail() {
    let f = Fixture::new();
    let p = f.home.path().join("state/vega/mux/inventory.rev");
    fs::remove_file(&p).unwrap();
    f.check(&["inventory"]);
    for text in ["not JSON", "{}", "{\"rev\":\"r\",\"at\":\"bad\"}"] {
        fs::write(&p, text).unwrap();
        f.check(&["inventory"]);
    }
    for at in [0, now() - 15000, now() + 60000] {
        f.heartbeat(at);
        f.check(&["inventory"]);
    }
}
#[test]
fn installed_version_and_status_helpers_have_deadlines() {
    let f = Fixture::new();
    script(
        &f.home.path().join(".local/bin/vega-post"),
        "#!/bin/sh\nsleep 20\n",
    );
    f.check(&["version"]);
    let f = Fixture::new();
    script(&f.home.path().join("bin/date"), "#!/bin/sh\nsleep 20\n");
    f.check(&["vegad", "version", "broker"]);
}
#[test]
fn blocked_inventory_file_has_a_deadline() {
    let f = Fixture::new();
    let p = f.home.path().join("state/vega/mux/inventory.rev");
    fs::remove_file(&p).unwrap();
    assert!(Command::new("mkfifo").arg(p).status().unwrap().success());
    f.check(&["inventory"]);
}
#[test]
fn all_failures_are_reported_together_and_usage_is_rejected() {
    let mut f = Fixture::new();
    drop(f.held.take());
    fs::write(f.home.path().join("mux-mode"), "error").unwrap();
    f.heartbeat(0);
    f.check(&["vegad", "version", "broker", "mux", "inventory"]);
    let out = f.run(&["--unknown"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stdout).contains("--json"));
    let out = f.run(&["unexpected"]);
    assert_eq!(out.status.code(), Some(2));
    let out = f.run(&["--help"]);
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("--json"));
}
