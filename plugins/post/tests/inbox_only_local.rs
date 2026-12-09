#![cfg(all(unix, not(feature = "client-only")))]
//! Simulated inbox-only host: local hc delivery must need no broker;
//! an explicit remote pane must still use quarantine, never an inbox publish.
use serde_json::json;
use std::{fs, os::unix::fs::PermissionsExt, path::Path, process::Command};

/// Runs before the shared fake core: a newer parent brief for t1 lands while
/// hc takes a send. The request line is handed on unchanged.
const NEW_BRIEF: &str = r#"import io, json, os, pathlib, sys
_line = sys.stdin.readline()
_home = pathlib.Path(os.environ['HOME'])
if json.loads(_line)['method'] == 'terminal.send' and (_home/'new-brief').exists():
    _briefs = _home/'state/vega/briefs'
    _briefs.mkdir(parents=True, exist_ok=True)
    (_briefs/'local_hc-7431').write_text((_home/'new-brief').read_text())
sys.stdin = io.StringIO(_line)
"#;

#[test]
fn locationless_group_member_routes_from_its_checkout_without_broker() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    fixture(home);
    let member = "github.com/team/service";
    let dir = home.join("state/vega/uac/v2");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join(format!("{}.json",vega_herdr::project::encode_component(member))),
        json!({"schema":2,"project":member,"pane":"t2","host":"inbox-test","at":1,"group":"github.com/team/coord"}).to_string()).unwrap();
    for args in [
        vec!["init", "-q"],
        vec![
            "remote",
            "add",
            "origin",
            "https://github.com/team/service.git",
        ],
    ] {
        assert!(Command::new("git")
            .args(args)
            .current_dir(home)
            .status()
            .unwrap()
            .success());
    }
    for query in [".", member, "service"] {
        assert!(
            run(home, &["send", "--uac", query, "group member report"], true)
                .contains("locally via hc")
        );
    }
    assert_eq!(prompted(home), ["t2", "t2", "t2"]);
}

/// The fake core with live terminals t1 (the caller), t2 and t3.
fn fixture(home: &Path) {
    fs::create_dir_all(home.join("bin")).unwrap();
    let py = Command::new("python3")
        .args(["-c", "import sys; print(sys.executable)"])
        .output()
        .unwrap();
    let py = String::from_utf8(py.stdout).unwrap();
    let hc = home.join("bin/hc");
    fs::write(
        &hc,
        format!(
            "#!{}\n{NEW_BRIEF}{}",
            py.trim(),
            include_str!("fixtures/hc-mail.py")
        ),
    )
    .unwrap();
    fs::set_permissions(hc, fs::Permissions::from_mode(0o755)).unwrap();
    let terminals: Vec<_> = [("t1", "alpha"), ("t2", "beta"), ("t3", "gamma")]
        .iter()
        .map(|(id, name)| {
            json!({"argv":[],"labels":{},"created_ms":0,"screen":"exact","cols":80,"rows":24,
                "address":id,"state":"live","name":name,"cwd":home,"turn":0,
                "status":{"app":"codex","state":"idle"}})
        })
        .collect();
    fs::write(
        home.join("hc.json"),
        json!({"terminals":terminals}).to_string(),
    )
    .unwrap();
}

/// One field of every send hc took, in order.
fn sends(home: &Path, field: &str) -> Vec<String> {
    fs::read_to_string(home.join("prompts"))
        .unwrap()
        .lines()
        .map(|line| {
            let v: serde_json::Value = serde_json::from_str(line).unwrap();
            v[field].as_str().unwrap().to_owned()
        })
        .collect()
}

/// The panes hc was asked to type into, in order.
fn prompted(home: &Path) -> Vec<String> {
    sends(home, "pane")
}

/// Every text hc typed, one after the other.
fn texts(home: &Path) -> String {
    sends(home, "text").join("\n")
}

/// `<machine>_<pane>` as state files spell an hc terminal.
fn key(machine: &str, pane: &str) -> String {
    format!(
        "{machine}_{}",
        vega_herdr::pane::hc_storage_token(pane).unwrap()
    )
}

fn command(home: &Path, args: &[&str]) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_vega-post"));
    cmd.args(args)
        .current_dir(home)
        .env_clear()
        .env("HOME", home)
        .env("XDG_STATE_HOME", home.join("state"))
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env(
            "PATH",
            format!("{}:/usr/bin:/bin", home.join("bin").display()),
        )
        .env("HC_TERMINAL_ID", "t1")
        .env("FAKE_PID", std::process::id().to_string())
        .env("VEGA_POST_HOST", "inbox-test")
        .env("VEGA_POST_INBOX_ONLY", "inbox-test")
        .env("VEGA_NATS_URL", "nats://127.0.0.1:9")
        .env("VEGA_NATS_NKEY", "/must-not-read-this-seed");
    cmd
}

fn run(home: &Path, args: &[&str], success: bool) -> String {
    let spool = home.join("state/vega/history-outbox/inbox-test");
    let before = vega_herdr::history::pending(&spool).unwrap().len();
    let out = command(home, args).output().unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.status.success(), success, "{args:?}: {text}");
    assert_eq!(
        vega_herdr::history::pending(&spool).unwrap().len(),
        before + usize::from(success),
        "only confirmed local delivery should enqueue one history receipt"
    );
    text
}

fn claim(home: &Path, project: &str, pane: &str, owner: &str, alias: &str) {
    let dir = home.join("state/vega/uac/v2");
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join(format!(
            "{}.json",
            vega_herdr::project::encode_component(project)
        )),
        json!({"schema":2,"project":project,"pane":pane,"host":owner,"at":1,
            "folder_name":"folder","origin_name":"origin","aliases":[alias]})
        .to_string(),
    )
    .unwrap();
}

#[test]
fn local_panes_and_local_uac_claims_need_no_broker() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    fixture(home);
    // Local history starts empty and queues without contacting the broker.
    assert!(!home.join("state/vega/history-outbox").exists());
    claim(home, "github.com/test/demo", "t2", "inbox-test", "merged");
    for args in [
        vec!["send", "t2", "hello"],
        vec!["send", "--host", "inbox-test", "t2", "hello"],
        vec!["send", "--now", "t2", "hello"],
        vec!["send", "--uac", "github.com/test/demo", "hello"],
        vec!["send", "--uac", "demo", "hello"],
        vec!["send", "--uac", "folder", "hello"],
        vec!["send", "--uac", "origin", "hello"],
        vec!["send", "--uac", "merged", "hello"],
    ] {
        assert!(run(home, &args, true).contains("locally via hc"));
    }
    // Resolve `.` from an actual temporary checkout, still without a broker.
    for args in [
        vec!["init", "-q"],
        vec![
            "remote",
            "add",
            "origin",
            "https://github.com/test/demo.git",
        ],
    ] {
        assert!(Command::new("git")
            .args(args)
            .current_dir(home)
            .status()
            .unwrap()
            .success());
    }
    assert!(run(home, &["send", "--uac", ".", "hello"], true).contains("locally via hc"));
    let prompts = texts(home);
    assert_eq!(prompts.matches("[vega-mux] from t1").count(), 9);
    assert!(prompts.contains("vega post send t1 --re "));
    assert!(!prompts.contains("quarantine"));
    assert_eq!(prompted(home), ["t2"; 9]);
    // By terminal ID, canonical address or name: the own terminal is refused.
    for target in ["t1", "hc:t1", "alpha"] {
        assert!(run(home, &["send", target, "hello"], false).contains("self_send"));
    }
    assert!(run(home, &["send", "closed", "hello"], false).contains("pane_gone"));
    let missing = run(home, &["send", "--uac", "missing", "hello"], false);
    assert!(missing.contains("no_uac") && missing.contains("vega mux"));
    claim(home, "github.com/test/dead", "t9", "inbox-test", "dead");
    assert!(run(home, &["send", "--uac", "dead", "hello"], false).contains("no_uac"));
    claim(home, "github.com/test/remote", "t2", "remote", "remote");
    assert!(run(home, &["send", "--uac", "remote", "hello"], false).contains("no_uac"));
    claim(home, "github.com/test/other", "t3", "inbox-test", "merged");
    assert!(run(home, &["send", "--uac", "merged", "hello"], false).contains("ambiguous_uac"));
    assert!(run(home, &["send", "--uber", "hello"], false).contains("vega mux"));

    // A same-host done report keeps parent supervision and queues local history.
    fs::create_dir_all(home.join("state/vega/parents")).unwrap();
    fs::write(
        home.join("state/vega/parents").join(key("local", "t1")),
        json!({"name":"child","parent":"t2","host":"inbox-test"}).to_string(),
    )
    .unwrap();
    let done = run(
        home,
        &["done", "--to", "t2", "--outcome", "succeeded", "finished"],
        true,
    );
    assert!(done.contains("done: succeeded") && done.contains("locally via hc"));
    let record: serde_json::Value = serde_json::from_slice(
        &fs::read(home.join("state/vega/done").join(key("local", "t1"))).unwrap(),
    )
    .unwrap();
    assert_eq!(record["outcome"], "succeeded");
    assert_eq!(record["summary"], "finished");

    // A newer parent brief arriving while hc takes the done prompt must
    // keep the report from becoming the outcome of the newer task.
    fs::remove_file(home.join("state/vega/done").join(key("local", "t1"))).unwrap();
    let future = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis()
        + 60_000;
    fs::write(home.join("new-brief"), future.to_string()).unwrap();
    run(
        home,
        &["done", "--to", "t2", "--outcome", "failed", "older task"],
        true,
    );
    assert!(!home
        .join("state/vega/done")
        .join(key("local", "t1"))
        .exists());
    assert!(home
        .join("state/vega/replied")
        .join(key("local", "t1"))
        .exists());
    let prompts = texts(home);
    assert!(prompts.contains("stale: report from t1"));
    assert!(prompts.contains("your newer brief stands"));
    assert!(prompts.contains("a newer brief supersedes this report"));
}

#[test]
fn a_send_hc_refuses_fails_without_a_receipt() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    fixture(home);
    // t2 turns blocked between the status read and the send.
    fs::write(home.join("race"), "blocked").unwrap();
    let failed = run(home, &["send", "t2", "never taken"], false);
    assert!(failed.contains("agent_blocked"), "{failed}");
    assert!(!failed.contains("sent:"), "{failed}");
    assert!(!home.join("prompts").exists());
}

#[test]
fn same_host_machine_label_keeps_its_supervision_key() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    fixture(home);
    fs::create_dir_all(home.join("state/vega/parents")).unwrap();
    fs::write(
        home.join("state/vega/parents")
            .join(key("inbox-test", "t2")),
        json!({"name":"child","parent":"t1","host":"inbox-test"}).to_string(),
    )
    .unwrap();
    run(home, &["send", "t2", "new work"], true);
    assert!(home
        .join("state/vega/briefs")
        .join(key("inbox-test", "t2"))
        .exists());
    assert!(!home
        .join("state/vega/briefs")
        .join(key("local", "t2"))
        .exists());
}

#[test]
fn explicit_remote_target_uses_quarantine() {
    use futures_util::StreamExt;
    use std::{net::TcpListener, process::Stdio, time::Duration};
    struct Server(std::process::Child);
    impl Drop for Server {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    fixture(home);
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let _server = Server(
        Command::new("nats-server")
            .args(["-a", "127.0.0.1", "-p", &port.to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let url = format!("nats://127.0.0.1:{port}");
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let mut client = None;
            for _ in 0..50 {
                if let Ok(c) = async_nats::connect(&url).await {
                    client = Some(c);
                    break;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            let client = client.expect("test broker starts");
            let mut requests = client.subscribe("vega.>").await.unwrap();
            client.flush().await.unwrap();
            let mut cmd = command(home, &["send", "--host", "remote", "t21", "hello"]);
            cmd.env("VEGA_NATS_URL", url).env_remove("VEGA_NATS_NKEY");
            let sender = tokio::task::spawn_blocking(move || cmd.output().unwrap());
            let req = tokio::time::timeout(Duration::from_secs(5), requests.next())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(
                req.subject.as_str(),
                "vega.quarantine.remote.t21.inbox-test"
            );
            assert_eq!(req.payload.as_ref(), b"hello");
            client
                .publish(req.reply.unwrap(), r#"{"ok":true,"code":"stored"}"#.into())
                .await
                .unwrap();
            client.flush().await.unwrap();
            let out = sender.await.unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stdout)
            );
            assert!(String::from_utf8_lossy(&out.stdout).contains("quarantined:"));
            assert!(!home.join("prompts").exists());
        });
}

#[test]
fn log_without_pane_lists_the_archive_across_panes() {
    use std::{net::TcpListener, process::Stdio, time::Duration};
    struct Server(std::process::Child);
    impl Drop for Server {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    fixture(home);
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let config = home.join("nats.conf");
    std::fs::write(
        &config,
        format!(
            "listen: 127.0.0.1:{port}\njetstream {{ store_dir: \"{}\", max_file_store: 64G }}\n",
            home.join("js").display()
        ),
    )
    .unwrap();
    let _server = Server(
        Command::new("nats-server")
            .arg("-c")
            .arg(&config)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let url = format!("nats://127.0.0.1:{port}");
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let js = rt.block_on(async {
        for _ in 0..50 {
            if let Ok(c) = async_nats::connect(&url).await {
                return async_nats::jetstream::new(c);
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("test broker did not start");
    });
    let logcmd = |args: &[&str]| {
        let mut cmd = command(home, args);
        cmd.env("VEGA_NATS_URL", &url).env_remove("VEGA_NATS_NKEY");
        cmd.output().unwrap()
    };
    // The first read creates the inbox stream (no machine key).
    let out = logcmd(&["log"]);
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("log: 0 messages"));
    rt.block_on(async {
        for (pane, text) in [("t1", "alpha"), ("t21", "beta"), ("t31", "gamma")] {
            let ack = js
                .publish(format!("vega.inbox.inbox-test.{pane}.other"), text.into())
                .await
                .unwrap();
            ack.await.unwrap();
        }
    });
    let out = logcmd(&["log"]);
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{text}");
    assert!(text.contains("3 of 3 messages"), "{text}");
    let pane = logcmd(&["log", "--pane", "t21"]);
    assert!(pane.status.success());
    assert!(String::from_utf8_lossy(&pane.stdout).contains("1 of 1 messages"));
    let absent = logcmd(&["log", "--pane", "t99"]);
    assert!(absent.status.success());
    assert!(String::from_utf8_lossy(&absent.stdout).contains("log: 0 messages"));
    for t in ["alpha", "beta", "gamma"] {
        assert!(text.contains(t), "{text}");
    }
}

#[test]
fn qualified_remote_hc_mail_fails_closed_without_registry_access() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    fixture(home);
    for target in ["remote/t2", "hc:remote/t2"] {
        let text = run(home, &["send", target, "hello"], false);
        assert!(text.contains("registry_unavailable"), "{text}");
        assert!(!text.contains("sent:"), "{text}");
        assert!(!home.join("prompts").exists());
        assert!(!home.join("state/vega/briefs").exists());
    }
}
