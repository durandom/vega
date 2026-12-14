//! Executable fixtures work without a shell on Windows and Unix.
use std::{env, fs, process::Command};
#[test]
fn child_fixture() {
    if env::var_os("VEGA_DISPATCH_FIXTURE").is_some() {
        let args: Vec<_> = env::args().skip(1).collect();
        assert_eq!(args, ["--exact", "child_fixture", "--nocapture"]);
        println!("native dispatcher child");
        std::process::exit(17);
    }
}
#[test]
fn discovers_and_dispatches_native_executable_preserving_exit() {
    let root = tempfile::tempdir().unwrap();
    let bin = root.path().join("bin with spaces");
    fs::create_dir(&bin).unwrap();
    let fixture = bin.join(format!("vega-post{}", env::consts::EXE_SUFFIX));
    fs::copy(env::current_exe().unwrap(), &fixture).unwrap();
    let vega = env!("CARGO_BIN_EXE_vega");
    let out = Command::new(vega)
        .env_clear()
        .env("HOME", root.path())
        .env("XDG_CONFIG_HOME", root.path().join("config"))
        .env("XDG_STATE_HOME", root.path().join("state"))
        .env("PATH", &bin)
        .output()
        .unwrap();
    assert!(out.status.success());
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.lines().any(|line| line == "  post"), "{text}");
    let out = Command::new(vega)
        .args(["post", "--exact", "child_fixture", "--nocapture"])
        .env_clear()
        .env("HOME", root.path())
        .env("XDG_CONFIG_HOME", root.path().join("config"))
        .env("XDG_STATE_HOME", root.path().join("state"))
        .env("PATH", &bin)
        .env("VEGA_DISPATCH_FIXTURE", "1")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(17));
    assert!(String::from_utf8(out.stdout)
        .unwrap()
        .contains("native dispatcher child"));
}

#[cfg(windows)]
#[test]
fn native_override_uses_appdata_without_home_and_preserves_exit() {
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("appdata/vega");
    fs::create_dir_all(&config).unwrap();
    let replacement = root.path().join("replacement.EXE");
    fs::copy(env::current_exe().unwrap(), &replacement).unwrap();
    fs::write(
        config.join("plugins.toml"),
        format!(
            "[plugins.overrides]\npost = {}\n",
            serde_json::to_string(&replacement).unwrap()
        ),
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_vega"))
        .args(["post", "--exact", "child_fixture", "--nocapture"])
        .env_clear()
        .env("APPDATA", root.path().join("appdata"))
        .env("PATH", root.path())
        .env("VEGA_DISPATCH_FIXTURE", "1")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(17));
    assert!(String::from_utf8_lossy(&out.stderr).contains("override post:"));
}
