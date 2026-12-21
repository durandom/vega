use super::*;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use vega_bd_sync::central::client_dir;

#[test]
fn rejects_workspace_and_server_overrides() {
    for argv in [
        "list --db other",
        "--database=other list",
        "ready --global",
        "init",
        "--actor a dolt pull",
        "bootstrap",
        "list --server-host=wrong",
        "-C first --directory=second list",
        "list -Cother",
        "-qCother ready",
        "--mem-profile=out ready",
        "-C",
    ] {
        let args = argv
            .split_whitespace()
            .map(str::to_string)
            .collect::<Vec<_>>();
        assert!(invocation(&args).is_err(), "{argv}");
    }
    let args = ["comments", "add", "issue", "--", "--db"].map(String::from);
    assert_eq!(invocation(&args).unwrap().1, args);
}

#[test]
fn counters_are_serialized() {
    let dir = tempfile::tempdir().unwrap();
    std::thread::scope(|s| {
        for i in 0..20 {
            let path = dir.path();
            s.spawn(move || record(path, i % 2 == 0).unwrap());
        }
    });
    assert_eq!(
        fs::read_to_string(dir.path().join("client.prom")).unwrap(),
        "vega_bd_client_attempts_total 20\nvega_bd_client_connection_failures_total 10\n"
    );
}

fn script(path: &Path, content: &str) {
    fs::write(path, format!("#!/bin/sh\nset -eu\n{content}\n")).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
}

fn repo(root: &Path, name: &str) -> PathBuf {
    let dir = root.join(name);
    fs::create_dir(&dir).unwrap();
    for args in [
        vec!["init", "-q"],
        vec![
            "remote",
            "add",
            "origin",
            &format!("https://example.org/team/{name}.git"),
        ],
    ] {
        assert!(Command::new("git")
            .current_dir(&dir)
            .args(args)
            .status()
            .unwrap()
            .success());
    }
    dir
}

#[test]
fn isolated_host_client() {
    // Scope all XDG, Git and credential overrides to a new test process.
    if std::env::var_os("VEGA_TEST_CENTRAL_CHILD").is_none() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let out = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "client::tests::isolated_host_client",
                "--nocapture",
            ])
            .current_dir(&root)
            .env_clear()
            .env("HOME", &root)
            .env("VEGA_TEST_CENTRAL_CHILD", "1")
            .env("PATH", format!("{}:/usr/bin:/bin", root.display()))
            .env("BEADS_ACTOR", "build/member")
            .env("BEADS_DIR", "/wrong")
            .env("BD_REAL", "/wrong")
            .env("BEADS_DOLT_SERVER_HOST", "wrong")
            .env("BEADS_DOLT_SERVER_SOCKET", "/wrong")
            .env("BEADS_DOLT_SERVER_TLS", "0")
            .env("BEADS_CREDENTIALS_FILE", "/wrong")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(String::from_utf8_lossy(&out.stdout).contains("1 passed"));
        return;
    }
    let root = std::env::current_dir().unwrap();
    let config_file = root.join(".config/vega/bd-central.toml");
    fs::create_dir_all(config_file.parent().unwrap()).unwrap();
    let main = repo(&root, "project");
    let member = repo(&root, "member");
    let key = "example.org/team/project";
    let common = main.join(".git");
    let data = client_dir(key, &common).unwrap();
    let binary = root.join("pinned");
    script(&binary, include_str!("../tests/fixtures/central-client.sh"));
    let text = format!(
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
        binary.display()
    );
    fs::write(&config_file, text.replace("tls = true", "tls = false")).unwrap();
    assert!(Config::load().is_err());
    let tailnet = text
        .replace("tls = true", "tls = false")
        .replace("sql.example", "beads-sql.tailc66a3b.ts.net");
    for invalid in [
        tailnet.replace("3306", "3307"),
        tailnet.replace("ts.net", "ts.net.example"),
        tailnet.replace("beads-sql", "other"),
        tailnet.replace("tls = false", ""),
    ] {
        fs::write(&config_file, invalid).unwrap();
        assert!(Config::load().is_err());
    }
    fs::write(&config_file, &tailnet).unwrap();
    let direct = Config::load().unwrap();
    fs::write(&config_file, tailnet.replace("tls = false", "tls = true")).unwrap();
    let encrypted = Config::load().unwrap();
    fs::write(&config_file, text.replace("sql.example", "127.0.0.1")).unwrap();
    assert!(Config::load().is_err());
    fs::write(&config_file, &text).unwrap();
    let cfg = Config::load().unwrap();
    assert_eq!(run(&["--version".into()], true).unwrap(), ExitCode::SUCCESS);
    assert!(cfg.attachment(&main).is_err());
    let p = Project {
        key: key.into(),
        common,
        dir: main.clone(),
        database: "CENTRAL".into(),
        data: data.join("dolt"),
        remote: String::new(),
        bd: "/unused".into(),
        since: 0,
        resumed: 0,
    };
    assert!(store::save_project(&p));
    fs::create_dir_all(&data).unwrap();
    let metadata = cfg.metadata(&cfg.projects[key]);
    fs::write(data.join("metadata.json"), metadata.to_string()).unwrap();
    fs::create_dir(main.join(".vega")).unwrap();
    fs::write(
        main.join(".vega/group.toml"),
        "members = [\"example.org/team/member\"]",
    )
    .unwrap();
    assert_eq!(cfg.attachment(&main).unwrap(), p);
    assert_eq!(cfg.attachment(&member).unwrap(), p);
    script(&root.join("hostname"), "echo triton");
    assert_eq!(credential().unwrap_err().code, "central_credential");
    // Run the real environment and output handling with an in-memory marker.
    let metrics = store::dir().unwrap();
    let call = |config: &Config, arg: &str, expected: &str| {
        let mut cmd = command(config, &p, &member);
        cmd.args([arg, expected]);
        invoke(
            cmd,
            Secret::new(root.display().to_string()),
            &metrics,
            Duration::from_secs(5),
            Stdio::null(),
        )
        .unwrap()
    };
    for (config, expected) in [
        (&cfg, "sql.example:3306:1"),
        (&direct, "beads-sql.tailc66a3b.ts.net:3306:0"),
        (&encrypted, "beads-sql.tailc66a3b.ts.net:3306:1"),
    ] {
        let metadata = config.metadata(&config.projects[key]);
        fs::write(data.join("metadata.json"), metadata.to_string()).unwrap();
        assert_eq!(config.attachment(&member).unwrap(), p);
        let ok = call(config, "ready", expected);
        assert!(ok.status.success());
        assert_eq!(ok.stdout, b"verified\n");
    }
    fs::write(data.join("metadata.json"), metadata.to_string()).unwrap();
    let failure = call(&cfg, "show", "sql.example:3306:1");
    assert_eq!(failure.status.code(), Some(17));
    assert_eq!(failure.stderr, b"dial tcp: [redacted]\n");
    assert_eq!(failure.stdout, b"[redacted]\n");
    assert_eq!(
        call(&cfg, "absent", "sql.example:3306:1").status.code(),
        Some(1)
    );
    assert_eq!(
        fs::read_to_string(metrics.join("client.prom")).unwrap(),
        "vega_bd_client_attempts_total 5\nvega_bd_client_connection_failures_total 1\n"
    );
    let mut slow = Command::new("sleep");
    slow.arg("10");
    let err = invoke(
        slow,
        Secret::new(root.display().to_string()),
        &metrics,
        Duration::from_millis(50),
        Stdio::null(),
    )
    .unwrap_err();
    assert_eq!(err.code, "central_unavailable");
    assert_eq!(
        fs::read_to_string(metrics.join("client.prom")).unwrap(),
        "vega_bd_client_attempts_total 6\nvega_bd_client_connection_failures_total 2\n"
    );
    let mut daemon = vega_bd_sync::bd::bd(&p, "daemon");
    assert_eq!(daemon.get_program(), "vega-bd");
    assert_eq!(
        daemon.get_args().collect::<Vec<_>>(),
        ["run", "--require-central", "--"]
    );
    daemon.arg("list");
    assert!(daemon.spawn().is_err()); // no plugin on this PATH, no fallback
    for name in ["redirect", "config.yaml", "dolt-server.port"] {
        fs::write(data.join(name), "/wrong").unwrap();
        assert!(cfg.attachment(&main).is_err());
        fs::remove_file(data.join(name)).unwrap();
    }
    fs::write(
        data.join("metadata.json"),
        metadata.to_string().replace("expected", "different"),
    )
    .unwrap();
    assert!(cfg.attachment(&member).is_err());
}
