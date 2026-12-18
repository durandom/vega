//! Database validation through the init command, before any remote mutation.
use std::process::Command;

#[test]
fn adopt_accepts_hyphens_and_rejects_unsafe_database_names() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    assert!(Command::new("git")
        .args(["init", "-q"])
        .current_dir(&repo)
        .status()
        .unwrap()
        .success());
    let run = |database: &str, remote: &str| {
        Command::new(env!("CARGO_BIN_EXE_vega-bd"))
            .args(["init", "--adopt", "--database", database])
            .current_dir(&repo)
            .env("HOME", tmp.path())
            .env("VEGA_BD_REMOTE", remote)
            .env("XDG_CONFIG_HOME", tmp.path().join("config"))
            .env("XDG_STATE_HOME", tmp.path().join("state"))
            // No existing local beads: init must stop before probing the remote.
            .env("BD_REAL", "/usr/bin/false")
            .output()
            .unwrap()
    };
    let o = run("oparl-lite-2", "http://dolt.example:8080");
    let out = String::from_utf8_lossy(&o.stdout);
    assert_eq!(o.status.code(), Some(1), "{out}");
    assert!(out.contains("nothing_to_adopt"), "{out}");
    let o = run("oparl-lite-2", "");
    assert!(String::from_utf8_lossy(&o.stdout).contains("remote_unconfigured"));
    let config = tmp.path().join("config/vega");
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(config.join("bd.remote"), "http://dolt.example:8080\n").unwrap();
    let o = run("oparl-lite-2", "");
    assert!(String::from_utf8_lossy(&o.stdout).contains("nothing_to_adopt"));
    for name in ["a/b", "a`b", "a?b", ""] {
        let o = run(name, "http://dolt.example:8080");
        let out = String::from_utf8_lossy(&o.stdout);
        assert!(out.contains("usage"), "{name:?}: {out}");
        assert!(out.contains("underscores and hyphens"), "{out}");
    }
}

#[test]
fn init_missing_sql_endpoint_stops_before_credentials_or_sql() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    let bin = tmp.path().join("bin");
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::create_dir_all(&bin).unwrap();
    assert!(Command::new("git")
        .args(["init", "-q"])
        .current_dir(&repo)
        .status()
        .unwrap()
        .success());
    let dolt = bin.join("dolt");
    // The remote probe reports a missing database. SQL must never be invoked.
    std::fs::write(&dolt, "#!/bin/sh\ncase \"$1\" in\ninit|remote) exit 0;;\nfetch) echo \"$*\" >\"$FETCH_ARGS\"; echo 'database not found'; exit 1;;\n*) touch \"$SQL_CALLED\"; exit 1;;\nesac\n").unwrap();
    std::fs::set_permissions(&dolt, std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = std::env::join_paths(
        std::iter::once(bin).chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_vega-bd"))
        .args(["init", "--database", "TEST"])
        .current_dir(&repo)
        .env("HOME", tmp.path())
        .env("XDG_CONFIG_HOME", tmp.path().join("config"))
        .env("XDG_STATE_HOME", tmp.path().join("state"))
        .env("PATH", path)
        .env("BD_REAL", "/usr/bin/false")
        .env("VEGA_BD_REMOTE", "http://dolt.example:8080")
        .env_remove("VEGA_BD_SQL")
        .env("SQL_CALLED", tmp.path().join("sql-called"))
        .env("FETCH_ARGS", tmp.path().join("fetch-args"))
        .env("DOLT_REMOTE_USER", "goern")
        .output()
        .unwrap();
    let out = String::from_utf8_lossy(&output.stdout);
    assert_eq!(output.status.code(), Some(1), "{out}");
    assert!(out.contains("sql_unconfigured"), "{out}");
    assert!(!tmp.path().join("sql-called").exists());
    // The probe authenticates as DOLT_REMOTE_USER (dolt itself would default to root).
    let fetch = std::fs::read_to_string(tmp.path().join("fetch-args")).unwrap();
    assert!(fetch.starts_with("fetch --user goern probe "), "{fetch}");
    assert!(!tmp.path().join("config/vega/secrets.toml").exists());
}

#[test]
fn init_refuses_tracked_beads_before_calling_bd_and_allows_cleanup_retry() {
    use std::os::unix::fs::PermissionsExt;
    for adopt in [false, true] {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        std::fs::create_dir_all(repo.join(".beads")).unwrap();
        let git = |args: &[&str]| {
            let o = Command::new("git")
                .args(args)
                .current_dir(&repo)
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .output()
                .unwrap();
            assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
            o.stdout
        };
        git(&["init", "-q"]);
        git(&["config", "user.name", "Fixture"]);
        git(&["config", "user.email", "fixture@example.invalid"]);
        git(&["config", "core.hooksPath", "/dev/null"]);
        let config = repo.join(".beads/config.yaml");
        std::fs::write(&config, "# original local config\n").unwrap();
        git(&["add", ".beads"]);
        git(&["commit", "-qm", "Initial fixture"]);
        git(&["config", "core.hooksPath", ".beads/hooks"]);
        // Both dirty tracked files and newly staged paths must survive rejection.
        std::fs::write(&config, "# local edits\n").unwrap();
        std::fs::write(repo.join(".beads/new file"), "local state\n").unwrap();
        git(&["add", ".beads/new file"]);
        let before = git(&["status", "--porcelain=v1"]);
        let bd = tmp.path().join("bd");
        std::fs::write(&bd, "#!/bin/sh\ntouch \"$BD_CALLED\"\nexit 1\n").unwrap();
        std::fs::set_permissions(&bd, std::fs::Permissions::from_mode(0o755)).unwrap();
        let called = tmp.path().join("called");
        let run = || {
            let mut cmd = Command::new(env!("CARGO_BIN_EXE_vega-bd"));
            cmd.arg("init");
            if adopt {
                cmd.arg("--adopt");
            }
            cmd.current_dir(&repo)
                .env("HOME", tmp.path())
                .env("XDG_CONFIG_HOME", tmp.path().join("config"))
                .env("XDG_STATE_HOME", tmp.path().join("state"))
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("VEGA_BD_REMOTE", "http://dolt.example.invalid:8080")
                .env("BD_REAL", &bd)
                .env("BD_CALLED", &called)
                .output()
                .unwrap()
        };
        let o = run();
        let out = String::from_utf8_lossy(&o.stdout);
        assert_eq!(o.status.code(), Some(1), "{out}");
        assert!(out.contains("beads_git_cleanup_required"), "{out}");
        assert!(
            out.contains("git config --local --unset core.hooksPath"),
            "{out}"
        );
        assert!(out.contains("git rm -r --cached -- .beads"), "{out}");
        assert!(out.contains(".beads/ is ignored"), "{out}");
        assert!(out.contains(".git/info/exclude"), "{out}");
        assert!(out.contains("still unpushed"), "{out}");
        assert!(out.contains("git commit --amend --no-edit"), "{out}");
        assert!(
            out.contains("git commit -m 'Stop tracking local beads state'"),
            "{out}"
        );
        assert!(!called.exists(), "preflight must run before bd");
        assert_eq!(git(&["status", "--porcelain=v1"]), before);
        assert_eq!(std::fs::read_to_string(&config).unwrap(), "# local edits\n");
        git(&["config", "--local", "--unset", "core.hooksPath"]);
        git(&["rm", "-r", "--cached", "--", ".beads"]);
        git(&[
            "-c",
            "core.hooksPath=/dev/null",
            "commit",
            "-qm",
            "Stop tracking local beads state",
        ]);
        assert!(git(&["ls-files", "--", ".beads"]).is_empty());
        assert!(config.exists());
        // Use adopt on retry so the stub stops before remote provisioning.
        if adopt {
            let o = run();
            let out = String::from_utf8_lossy(&o.stdout);
            assert!(out.contains("nothing_to_adopt"), "{out}");
            assert!(called.exists());
        }
    }
}

#[test]
fn adopt_refuses_beads_hook_without_tracked_files_but_preserves_custom_hooks() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    assert!(Command::new("git")
        .args(["init", "-q"])
        .current_dir(&repo)
        .status()
        .unwrap()
        .success());
    for (hooks, blocked) in [(".beads/hooks", true), ("custom/hooks", false)] {
        assert!(Command::new("git")
            .args(["config", "core.hooksPath", hooks])
            .current_dir(&repo)
            .status()
            .unwrap()
            .success());
        let o = Command::new(env!("CARGO_BIN_EXE_vega-bd"))
            .args(["init", "--adopt"])
            .current_dir(&repo)
            .env("HOME", tmp.path())
            .env("XDG_CONFIG_HOME", tmp.path().join("config"))
            .env("XDG_STATE_HOME", tmp.path().join("state"))
            .env("VEGA_BD_REMOTE", "http://dolt.example.invalid:8080")
            .env("BD_REAL", "/usr/bin/false")
            .output()
            .unwrap();
        let out = String::from_utf8_lossy(&o.stdout);
        assert_eq!(o.status.code(), Some(1), "{out}");
        if blocked {
            assert!(out.contains("beads_git_cleanup_required"), "{out}");
            assert!(!out.contains("git rm"), "{out}");
        } else {
            assert!(out.contains("nothing_to_adopt"), "{out}");
        }
        let o = Command::new("git")
            .args(["config", "--local", "--get", "core.hooksPath"])
            .current_dir(&repo)
            .output()
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&o.stdout).trim(), hooks);
    }
}

#[test]
fn adopt_checks_the_checkout_holding_resolved_beads() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    let worktree = tmp.path().join("worktree");
    std::fs::create_dir_all(repo.join(".beads/dolt")).unwrap();
    let git = |dir: &std::path::Path, args: &[&str]| {
        let o = Command::new("git")
            .current_dir(dir)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .args([
                "-c",
                "core.hooksPath=/dev/null",
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.invalid",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    };
    git(&repo, &["init", "-q"]);
    let config = repo.join(".beads/config.yaml");
    std::fs::write(&config, "# tracked in main checkout\n").unwrap();
    git(&repo, &["add", ".beads"]);
    git(&repo, &["commit", "-qm", "Initial fixture"]);
    git(
        &repo,
        &[
            "worktree",
            "add",
            "-qb",
            "fixture",
            worktree.to_str().unwrap(),
        ],
    );
    git(&worktree, &["rm", "-r", "--cached", ".beads"]);
    let bd = tmp.path().join("bd");
    std::fs::write(&bd, "#!/bin/sh\nif [ \"$1\" = info ]; then printf '{\"database_path\":\"%s\"}\\n' \"$FIXTURE_DATA\"; else touch \"$UNEXPECTED_BD_CALL\"; exit 1; fi\n").unwrap();
    std::fs::set_permissions(&bd, std::fs::Permissions::from_mode(0o755)).unwrap();
    let unexpected = tmp.path().join("unexpected");
    let o = Command::new(env!("CARGO_BIN_EXE_vega-bd"))
        .args(["init", "--adopt"])
        .current_dir(&worktree)
        .env("HOME", tmp.path())
        .env("XDG_CONFIG_HOME", tmp.path().join("config"))
        .env("XDG_STATE_HOME", tmp.path().join("state"))
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("VEGA_BD_REMOTE", "http://dolt.example.invalid:8080")
        .env("BD_REAL", &bd)
        .env("FIXTURE_DATA", repo.join(".beads/dolt"))
        .env("UNEXPECTED_BD_CALL", &unexpected)
        .output()
        .unwrap();
    let out = String::from_utf8_lossy(&o.stdout);
    assert_eq!(o.status.code(), Some(1), "{out}");
    assert!(out.contains("beads_git_cleanup_required"), "{out}");
    assert!(!unexpected.exists(), "must stop before remote calls");
    assert_eq!(
        std::fs::read_to_string(config).unwrap(),
        "# tracked in main checkout\n"
    );
}
