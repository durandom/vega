use super::*;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;
use vega_bd_sync::central::client_dir;

fn marker() -> Result<Secret, Failure> {
    Ok(Secret::new(std::env::var("HOME").unwrap()))
}

fn git(dir: &Path, args: &[&str]) {
    assert!(Command::new("git")
        .current_dir(dir)
        .args(args)
        .status()
        .unwrap()
        .success());
}

#[test]
fn isolated_attachment() {
    // All registration writes go to a disposable home in the child.
    if std::env::var_os("VEGA_ATTACHMENT_CHILD").is_none() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path().canonicalize().unwrap();
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "central::tests::isolated_attachment",
                "--nocapture",
            ])
            .current_dir(&root)
            .env_clear()
            .env("HOME", &root)
            .env("VEGA_ATTACHMENT_CHILD", "1")
            .env("PATH", "/usr/bin:/bin")
            .env("BEADS_DIR", "/wrong")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(root.join("completed").exists());
        return;
    }
    let root = std::env::current_dir().unwrap();
    let main = root.join("Library/Mobile Documents/iCloud/project");
    let linked = root.join("linked");
    let key = "example.org/team/project";
    fs::create_dir_all(main.join(".beads")).unwrap();
    fs::write(main.join(".beads/PRIME.md"), "preserve").unwrap();
    git(&main, &["init", "-q"]);
    git(
        &main,
        &[
            "-c",
            "user.name=test",
            "-c",
            "user.email=test@example.org",
            "commit",
            "-qm",
            "test",
            "--allow-empty",
        ],
    );
    git(
        &main,
        &[
            "remote",
            "add",
            "origin",
            "https://example.org/team/project.git",
        ],
    );
    git(
        &main,
        &[
            "worktree",
            "add",
            "--detach",
            "-q",
            linked.to_str().unwrap(),
        ],
    );
    let bin = root.join("client");
    fs::write(&bin, include_str!("../tests/fixtures/identity.sh")).unwrap();
    fs::set_permissions(&bin, fs::Permissions::from_mode(0o700)).unwrap();
    let config_file = root.join(".config/vega/bd-central.toml");
    fs::create_dir_all(config_file.parent().unwrap()).unwrap();
    fs::write(
        config_file,
        format!(
            r#"host = "sql.example"
port = 3306
user = "client"
tls = true
bd = "{}"
[projects."{key}"]
database = "CENTRAL"
prefix = "test"
project_id = "expected"
"#,
            bin.display()
        ),
    )
    .unwrap();
    let config = Arc::new(Config::load().unwrap());
    fs::create_dir(root.join(".local")).unwrap();
    let state_link = root.join(".local/state");
    std::os::unix::fs::symlink(root.join("Library/Mobile Documents"), &state_link).unwrap();
    assert!(client_dir(key, &main.join(".git")).is_err());
    fs::remove_file(state_link).unwrap();
    let dir = client_dir(key, &main.join(".git")).unwrap();
    let probe = |p: &Project, db: &vega_bd_sync::central::Database| {
        client::probe(&config, p, db, marker()?, PROBE)
    };
    assert!(config.attach(&main, Some("OTHER"), None, probe).is_err());
    assert!(config.attach(&main, None, Some("other"), probe).is_err());
    assert!(!root.join("calls").exists());
    let response = root.join("response");
    let good = serde_json::json!([{"db":"CENTRAL","project_id":"expected","prefix":"test"}]);
    for field in ["db", "project_id", "prefix"] {
        let mut bad = good.clone();
        bad[0][field] = "wrong".into();
        fs::write(&response, bad.to_string()).unwrap();
        let err = config.attach(&linked, None, None, probe).unwrap_err();
        assert_eq!(err.code, "central_identity");
        assert!(store::projects().is_empty());
        assert!(!dir.join("metadata.json").exists());
    }
    fs::write(&response, good.to_string()).unwrap();
    let p = config.attach(&linked, None, None, probe).unwrap();
    assert_eq!(p.dir, main);
    assert_eq!(p.beads_dir(), Some(dir.as_path()));
    assert_eq!(
        p,
        config
            .attach(&main, Some("CENTRAL"), Some("test"), probe)
            .unwrap()
    );
    assert_eq!(p, config.attachment(&linked).unwrap());
    assert_eq!(
        fs::read_to_string(root.join("calls"))
            .unwrap()
            .lines()
            .count(),
        5
    );
    assert_eq!(store::projects(), std::slice::from_ref(&p));
    assert!(!p.data.exists());
    assert_eq!(fs::read_dir(main.join(".beads")).unwrap().count(), 1);
    assert!(!linked.join(".beads").exists());
    let mut stale = p.clone();
    stale.remote = "legacy".into();
    assert_eq!(
        health(config.clone(), &[stale, p.clone()], marker, BUDGET),
        ["central_attachment", "ok"]
    );
    assert_eq!(
        health(
            config.clone(),
            std::slice::from_ref(&p),
            marker,
            Duration::ZERO
        ),
        ["unknown"]
    );
    let stall = root.join("stall");
    fs::write(&stall, "").unwrap();
    let start = Instant::now();
    assert_eq!(
        health(config.clone(), std::slice::from_ref(&p), marker, BUDGET),
        ["central_unavailable"]
    );
    assert!(start.elapsed() < Duration::from_secs(10));
    assert!(
        fs::read_to_string(store::dir().unwrap().join("client.prom"))
            .unwrap()
            .contains("vega_bd_client_connection_failures_total 1\n")
    );
    fs::remove_file(stall).unwrap();
    fs::write(&response, "[]").unwrap();
    assert!(config.attach(&linked, None, None, probe).is_err());
    assert_eq!(config.attachment(&main).unwrap(), p);
    super::super::deregister(Some(linked.display().to_string()), None).unwrap();
    super::super::deregister(Some(linked.display().to_string()), None).unwrap();
    assert!(store::projects().is_empty());
    assert!(!dir.join("metadata.json").exists());
    assert_eq!(
        fs::read_to_string(main.join(".beads/PRIME.md")).unwrap(),
        "preserve"
    );
    assert_eq!(
        fs::read_to_string(root.join("calls"))
            .unwrap()
            .lines()
            .count(),
        8
    );
    fs::write(root.join("completed"), "").unwrap();
}
