//! Scratch-only fixture shared by caller integration tests. Never discovers a real server.
#![allow(dead_code)]
use serde_json::{json, Value};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::Path,
    process::{Command, Output},
};
pub const BLOCK: &str = "rex:block:12345678-1234-1234-1234-123456789abc";
pub const SHELL: &str = "rex:block:22345678-1234-1234-1234-123456789abc";
pub fn install(root: &Path, executable: &Path) {
    fs::write(executable, include_str!("rex.sh")).unwrap();
    fs::set_permissions(executable, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(root.join("rex.py"), include_str!("rex.py")).unwrap();
    fs::write(root.join("schemas.json"), include_str!("schemas.json")).unwrap();
}
pub struct Fixture(pub tempfile::TempDir);
impl Fixture {
    pub fn new() -> Self {
        let f = Self(tempfile::tempdir().unwrap());
        let root = f.root();
        for dir in ["bin", "config/vega", "state", ".local/bin"] {
            fs::create_dir_all(root.join(dir)).unwrap();
        }
        install(root, &root.join("bin/rex"));
        for name in ["hc", "herdr-app"] {
            let path = root.join("bin").join(name);
            fs::write(
                &path,
                "#!/bin/sh\necho forbidden >> \"$HOME/forbidden\"\nexit 90\n",
            )
            .unwrap();
            fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
        }
        fs::write(root.join("config/vega/mux.toml"), "backend = \"rex\"\n").unwrap();
        f.control(json!({}));
        f
    }
    pub fn root(&self) -> &Path {
        self.0.path()
    }
    pub fn control(&self, mut value: Value) {
        value["cwd"] = json!(self.root());
        value["pid"] = json!(std::process::id());
        let path = self.root().join("control.tmp");
        fs::write(&path, value.to_string()).unwrap();
        fs::rename(path, self.root().join("control.json")).unwrap();
    }
    pub fn command(&self, exe: &str) -> Command {
        let mut c = Command::new(exe);
        c.env_clear()
            .env("HOME", self.root())
            .env("XDG_CONFIG_HOME", self.root().join("config"))
            .env("XDG_STATE_HOME", self.root().join("state"))
            .env("XDG_RUNTIME_DIR", self.root().join("run"))
            .env("VEGA_TEST_NATIVE_HOST", "fixture")
            .env("VEGA_POST_HOST", "rex-fixture")
            .env("VEGA_NATS_URL", "nats://127.0.0.1:9")
            .env("FAKE_REX_ROOT", self.root())
            .env("REX_BLOCK", BLOCK.trim_start_matches("rex:"))
            .env("HC_TERMINAL_ID", "t7")
            .env("HC_SESSION", "rex-fixture")
            .env("VEGA_TOKEN_BURN", "/nonexistent/vega-rex-test")
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", self.root().join("bin").display()),
            )
            .current_dir(self.root());
        c
    }
    pub fn output(&self, exe: &str, args: &[&str]) -> Output {
        self.command(exe).args(args).output().unwrap()
    }
    pub fn run(&self, exe: &str, args: &[&str]) -> String {
        let o = self.output(exe, args);
        assert!(
            o.status.success(),
            "{args:?}: {}{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        );
        String::from_utf8(o.stdout).unwrap()
    }
    pub fn requests(&self) -> Vec<Value> {
        fs::read_to_string(self.root().join("requests"))
            .unwrap_or_default()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }
    pub fn assert_no_input(&self) {
        assert!(!self.requests().iter().any(|r| r["method"] == "block.event"));
        assert!(
            !self.root().join("forbidden").exists(),
            "called hc or herdr-app on Rex"
        );
    }
}
