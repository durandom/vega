#![cfg(unix)]
use std::ffi::OsStr;
use std::fs;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::Path;
use std::process::{Command, Output};

fn fixture(dir: &Path, name: &str, body: &str) {
    let path = dir.join(name);
    fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}
fn cmd(home: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_vega"));
    cmd.env_clear()
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("XDG_STATE_HOME", home.join("state"))
        .env("PATH", home);
    cmd
}
fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[test]
fn foreign_path_order_streams_exit_and_original_non_utf8_arguments() {
    use std::os::unix::ffi::OsStrExt;
    let root = tempfile::tempdir().unwrap();
    let second = root.path().join("second");
    fs::create_dir(&second).unwrap();
    fixture(
        root.path(),
        "vega-external",
        "printf '%s' \"$1\"; echo diagnostic >&2; exit 19",
    );
    fixture(&second, "vega-external", "echo wrong");
    let out = cmd(root.path())
        .args([OsStr::new("external"), OsStr::from_bytes(b"byte\xff")])
        .env(
            "PATH",
            std::env::join_paths([root.path(), &second]).unwrap(),
        )
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(19));
    assert_eq!(out.stdout, b"byte\xff");
    assert_eq!(out.stderr, b"diagnostic\n");
    let out = cmd(root.path()).args(["../external"]).output().unwrap();
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn environment_config_precedence_diagnostic_once_and_override_off() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path();
    fs::create_dir_all(home.join("config/vega")).unwrap();
    fixture(home, "vega-external", "echo foreign");
    fixture(home, "configured", "echo config");
    fixture(home, "development", "echo environment");
    fs::write(
        home.join("config/vega/plugins.toml"),
        format!(
            "[plugins.overrides]\nexternal = {:?}\n",
            home.join("configured")
        ),
    )
    .unwrap();
    let out = cmd(home).args(["external", "--skill"]).output().unwrap();
    assert_eq!(stdout(&out), "config\n");
    assert_eq!(
        String::from_utf8_lossy(&out.stderr)
            .matches("override external:")
            .count(),
        1
    );
    let out = cmd(home)
        .arg("external")
        .env("VEGA_PLUGIN_EXTERNAL", home.join("development"))
        .output()
        .unwrap();
    assert_eq!(stdout(&out), "environment\n");
    assert_eq!(
        String::from_utf8_lossy(&out.stderr)
            .matches("override external:")
            .count(),
        1
    );
    fs::remove_file(home.join("config/vega/plugins.toml")).unwrap();
    let out = cmd(home).arg("external").output().unwrap();
    assert_eq!(stdout(&out), "foreign\n");
    assert!(out.stderr.is_empty());
}

#[test]
fn broken_overrides_never_fall_back_and_self_links_and_hardlinks_are_rejected() {
    // The hard link needs the same filesystem as the binary: TMPDIR may sit on
    // another volume (ganymede's external ~/src, triton's /tmp).
    let root = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    fixture(root.path(), "vega-external", "echo should-not-run");
    let alias = root.path().join("core-link");
    symlink(env!("CARGO_BIN_EXE_vega"), &alias).unwrap();
    let hard = root.path().join("core-hardlink");
    fs::hard_link(env!("CARGO_BIN_EXE_vega"), &hard).unwrap();
    let not_exec = root.path().join("nonexec");
    fs::write(&not_exec, "no execute bit").unwrap();
    for value in [
        OsStr::new(""),
        OsStr::new("relative"),
        root.path().join("absent").as_os_str(),
        alias.as_os_str(),
        hard.as_os_str(),
        not_exec.as_os_str(),
    ] {
        let out = cmd(root.path())
            .arg("external")
            .env("VEGA_PLUGIN_EXTERNAL", value)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1));
        assert!(stdout(&out).contains("invalid override"));
        assert!(!stdout(&out).contains("should-not-run"));
    }
}

#[test]
fn recursive_override_wrapper_is_bounded_and_unknown_alias_cannot_rediscover_itself() {
    let root = tempfile::tempdir().unwrap();
    let wrapper = root.path().join("wrapper");
    fixture(
        root.path(),
        "wrapper",
        &format!("exec '{}' external", env!("CARGO_BIN_EXE_vega")),
    );
    let out = cmd(root.path())
        .arg("external")
        .env("VEGA_PLUGIN_EXTERNAL", wrapper)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(stdout(&out).contains("recursive override for external"));
    assert_eq!(
        String::from_utf8_lossy(&out.stderr)
            .matches("override external:")
            .count(),
        1
    );
    let alias = root.path().join("vega-mux");
    symlink(env!("CARGO_BIN_EXE_vega"), &alias).unwrap();
    let out = Command::new(&alias)
        .env_clear()
        .env("HOME", root.path())
        .env("PATH", root.path())
        .arg("--help")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(stdout(&out).contains("no compiled entry for vega-mux"));
    let out = cmd(root.path()).output().unwrap();
    assert!(!stdout(&out).lines().any(|l| l == "  mux"));
    let out = cmd(root.path()).arg("mux").output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(stdout(&out).contains("unknown_plugin"));
    // PATH lookup continues past a compatibility link to a real foreign program.
    let foreign = root.path().join("foreign");
    fs::create_dir(&foreign).unwrap();
    fixture(&foreign, "vega-mux", "echo real foreign");
    let out = cmd(root.path())
        .arg("mux")
        .env(
            "PATH",
            std::env::join_paths([root.path(), &foreign]).unwrap(),
        )
        .output()
        .unwrap();
    assert_eq!(stdout(&out), "real foreign\n");
}

#[test]
fn invalid_xdg_config_ignores_checkout_files_and_relative_config_override_fails() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    let checkout = root.path().join("checkout");
    fs::create_dir_all(home.join(".config/vega")).unwrap();
    fixture(&home, "vega-external", "echo foreign");
    fixture(&home, "configured", "echo home-config");
    fixture(&home, "checkout-chosen", "echo checkout-config");
    fs::write(
        home.join(".config/vega/plugins.toml"),
        format!(
            "[plugins.overrides]\nexternal = {:?}\n",
            home.join("configured")
        ),
    )
    .unwrap();
    for value in ["", "config"] {
        fs::create_dir_all(checkout.join(value).join("vega")).unwrap();
        fs::write(
            checkout.join(value).join("vega/plugins.toml"),
            format!(
                "[plugins.overrides]\nexternal = {:?}\n",
                home.join("checkout-chosen")
            ),
        )
        .unwrap();
        let out = cmd(&home)
            .current_dir(&checkout)
            .env("XDG_CONFIG_HOME", value)
            .arg("external")
            .output()
            .unwrap();
        assert!(out.status.success());
        assert_eq!(stdout(&out), "home-config\n");
    }
    fs::write(
        home.join(".config/vega/plugins.toml"),
        "[plugins.overrides]\nexternal = './checkout-chosen'\n",
    )
    .unwrap();
    let out = cmd(&home)
        .current_dir(&checkout)
        .env("XDG_CONFIG_HOME", "")
        .arg("external")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(stdout(&out).contains("use an absolute executable"));
    // Invalid HOME cannot turn a checkout's .config into user configuration.
    let out = cmd(&home)
        .current_dir(&checkout)
        .env("HOME", ".")
        .env("XDG_CONFIG_HOME", "")
        .arg("external")
        .output()
        .unwrap();
    assert_eq!(stdout(&out), "foreign\n");
}

#[test]
fn skills_indexes_registered_and_foreign_guides_and_honors_overrides() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let skills = |args: &[&str]| cmd(home).arg("skills").args(args).output().unwrap();
    let index = stdout(&skills(&[]));
    assert!(index.contains("\n  skills,\"Lists and loads"), "{index}");
    assert!(index.contains("\n  statusline,Renders"), "{index}");
    let statusline = include_str!("../../plugins/statusline/SKILL.md");
    assert_eq!(stdout(&skills(&["vega-statusline"])), statusline);

    fixture(home, "vega-skills", "exit 93");
    fixture(home, "vega-statusline", "exit 94");
    fixture(home, "vega-fails", "exit 23");
    fixture(home, "vega-empty", "exit 0");
    fixture(
        home,
        "vega-foreign",
        r#"
[ "$1" = --skill ] || exit 99
printf '%s\n' '---' 'name: vega-foreign' 'description: Shows a guide. Use when testing.' '---'
printf '%200000s\n' marker
"#,
    );
    let index = stdout(&skills(&[]));
    assert_eq!(index.matches("\n  skills,").count(), 1);
    assert_eq!(index.matches("\n  statusline,").count(), 1);
    assert!(
        index.contains("fails,no guide: `vega-fails --skill` exited 23"),
        "{index}"
    );
    assert!(
        index.contains("empty,no guide: `vega-empty --skill` printed nothing"),
        "{index}"
    );
    assert!(index.contains("foreign,Shows a guide."), "{index}");
    assert!(!index.contains("marker"));
    assert!(stdout(&skills(&["foreign"])).ends_with("marker\n"));
    assert_eq!(stdout(&skills(&["statusline"])), statusline);

    let replacement = home.join("replacement");
    fixture(
        home,
        "replacement",
        r#"
[ "$1" = --skill ] || exit 99
printf '%s\n' '---' 'name: vega-statusline' 'description: Replacement guide.' '---' 'Body'
"#,
    );
    for args in [&[][..], &["statusline"][..]] {
        let out = cmd(home)
            .arg("skills")
            .args(args)
            .env("VEGA_PLUGIN_STATUSLINE", &replacement)
            .output()
            .unwrap();
        assert!(out.status.success());
        assert!(stdout(&out).contains("Replacement guide."), "{out:?}");
        assert_eq!(
            String::from_utf8_lossy(&out.stderr),
            format!("vega: override statusline: {}\n", replacement.display())
        );
        let broken = cmd(home)
            .arg("skills")
            .args(args)
            .env("VEGA_PLUGIN_STATUSLINE", "relative")
            .output()
            .unwrap();
        assert_eq!(broken.status.success(), args.is_empty());
        assert!(stdout(&broken).contains("invalid override for statusline"));
        assert!(!stdout(&broken).contains("Renders the single-line"));
    }
}

#[test]
fn skills_times_out_a_slow_guide_without_losing_other_rows() {
    let dir = tempfile::tempdir().unwrap();
    fixture(dir.path(), "vega-slow", "exec /bin/sleep 10");
    fixture(dir.path(), "vega-inherited", "/bin/sleep 1 & exit 0");
    let out = cmd(dir.path())
        .arg("skills")
        .env("VEGA_SKILL_TIMEOUT_MS", "50")
        .output()
        .unwrap();
    assert!(out.status.success());
    assert!(stdout(&out).contains("slow,no guide: `vega-slow --skill` timed out"));
    assert!(stdout(&out).contains("inherited,no guide: `vega-inherited --skill` timed out"));
    assert!(stdout(&out).contains("\n  skills,"));
}

#[test]
fn history_guide_uses_registry_before_path_and_obeys_override() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    fixture(home, "vega-history", "exit 95");
    for name in ["history", "vega-history"] {
        let out = cmd(home).args(["skills", name]).output().unwrap();
        assert!(out.status.success());
        assert_eq!(out.stdout, vega_history::guide().as_bytes());
        assert!(out.stderr.is_empty());
    }
    let replacement = home.join("replacement");
    fixture(home, "replacement", "echo replacement-guide");
    let out = cmd(home)
        .args(["skills", "history"])
        .env("VEGA_PLUGIN_HISTORY", &replacement)
        .output()
        .unwrap();
    assert!(out.status.success());
    assert_eq!(out.stdout, b"replacement-guide\n");
    assert_eq!(
        stdout(&cmd(home).arg("skills").output().unwrap())
            .matches("\n  history,")
            .count(),
        1
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stderr),
        format!("vega: override history: {}\n", replacement.display())
    );
}

#[test]
fn ci_guide_uses_the_registered_entry_and_selected_override() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    fixture(home, "vega-ci", "exit 93");
    for name in ["ci", "vega-ci"] {
        let out = cmd(home).args(["skills", name]).output().unwrap();
        assert!(out.status.success());
        assert_eq!(stdout(&out), vega_ci::guide());
        assert!(out.stderr.is_empty());
    }
    let index = stdout(&cmd(home).arg("skills").output().unwrap());
    assert_eq!(index.matches("\n  ci,").count(), 1);
    fixture(home, "development-ci", "echo replacement-guide; exit 0");
    let replacement = home.join("development-ci");
    let out = cmd(home)
        .args(["skills", "ci"])
        .env("VEGA_PLUGIN_CI", &replacement)
        .output()
        .unwrap();
    assert!(out.status.success());
    assert_eq!(stdout(&out), "replacement-guide\n");
    assert_eq!(
        String::from_utf8_lossy(&out.stderr),
        format!("vega: override ci: {}\n", replacement.display())
    );
}
