#![cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::process::Command;

#[test]
fn central_dispatch_keeps_the_member_actor_and_never_uses_the_legacy_override() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let member = root.join("member");
    assert!(Command::new("git")
        .args(["init", "-q"])
        .arg(&member)
        .status()
        .unwrap()
        .success());
    let plugin = root.join("vega-bd");
    std::fs::write(&plugin, "#!/bin/sh\necho \"$BEADS_ACTOR $@\"\nexit 23\n").unwrap();
    std::fs::set_permissions(&plugin, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::create_dir_all(root.join(".config/vega")).unwrap();
    std::fs::write(root.join(".config/vega/bd-central.toml"), "").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_bd"))
        .env_clear()
        .env("HOME", root)
        .env("PATH", format!("{}:/usr/bin:/bin", root.display()))
        .env("BD_REAL", "/bin/false")
        .current_dir(root)
        .args(["-C", "member", "show", "unit", "--json"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(23));
    assert!(String::from_utf8_lossy(&output.stdout)
        .ends_with("/member run --require-central -- -C member show unit --json\n"));
    std::fs::remove_file(plugin).unwrap();
    let missing = Command::new(env!("CARGO_BIN_EXE_bd"))
        .env_clear()
        .env("HOME", root)
        .env("PATH", root)
        .env("BEADS_ACTOR", "test/member")
        .env("BD_REAL", "/bin/true")
        .current_dir(root)
        .arg("ready")
        .output()
        .unwrap();
    assert_eq!(missing.status.code(), Some(126));
    assert!(missing.stdout.is_empty());
}
