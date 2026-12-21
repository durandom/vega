#![cfg(all(unix, not(feature = "client-only")))]
//! vegad without a broker (docs/design/vegad.md, Local mode): it stays up,
//! keeps the upstream check running and types the upgrade proposal into the
//! vega session itself. Temp HOME, a fake hc, a closed broker port.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Kills the relay when the test ends, pass or fail.
struct Relay(Child);

impl Drop for Relay {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .output()
        .expect("git runs");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn wait_for(what: &str, within: Duration, mut f: impl FnMut() -> Option<String>) -> String {
    let until = Instant::now() + within;
    loop {
        if let Some(v) = f() {
            return v;
        }
        assert!(Instant::now() < until, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(200));
    }
}

fn env(cmd: &mut Command, home: &Path, bin: &Path) {
    let git_dir = Command::new("sh")
        .args(["-c", "dirname \"$(command -v git)\""])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();
    cmd.env_clear()
        .env("HOME", home)
        .env("XDG_STATE_HOME", home.join("state"))
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("PATH", format!("{}:{git_dir}:/usr/bin:/bin", bin.display()))
        // A configured broker nobody listens on: refused at once.
        .env("VEGA_NATS_URL", "nats://127.0.0.1:9")
        .env("VEGA_TEST_NATIVE_HOST", "fixture")
        .env("VEGA_POST_HOST", "testhost")
        .env("FAKE_PID", std::process::id().to_string());
}

#[test]
fn without_a_broker_vegad_stays_up_and_types_the_upgrade_proposal() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().to_path_buf();
    let bin = home.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let py = Command::new("python3")
        .args(["-c", "import sys; print(sys.executable)"])
        .output()
        .unwrap();
    let py = String::from_utf8(py.stdout).unwrap();
    let hc = bin.join("hc");
    fs::write(
        &hc,
        format!("#!{}\n{}", py.trim(), include_str!("fixtures/hc-mail.py")),
    )
    .unwrap();
    fs::set_permissions(&hc, fs::Permissions::from_mode(0o755)).unwrap();
    // The terminal shows Claude's empty input box.
    fs::write(
        home.join("hc-screen"),
        "done\n────────\n❯ \n────────\n  status\n",
    )
    .unwrap();

    // The checkout: installed at A, its upstream at B (one commit ahead).
    let checkout: PathBuf = home.join("src/vega");
    fs::create_dir_all(&checkout).unwrap();
    git(&checkout, &["init", "-q"]);
    git(&checkout, &["commit", "-q", "--allow-empty", "-m", "a"]);
    let a = git(&checkout, &["rev-parse", "HEAD"]);
    git(&checkout, &["commit", "-q", "--allow-empty", "-m", "b"]);
    let b = git(&checkout, &["rev-parse", "HEAD"]);

    // One claude terminal, in the checkout.
    fs::write(
        home.join("hc.json"),
        serde_json::json!({"terminals":[{"argv":[],"labels":{},"created_ms":0,"screen":"exact","cols":80,"rows":24,"address":"t1","state":"live","name":"t1","cwd":checkout,"turn":0,"status":{"app":"claude-code","state":"idle"}}]}).to_string(),
    )
    .unwrap();
    let state = home.join("state/vega");
    fs::create_dir_all(&state).unwrap();
    // Local mode is available after the one-time identity cutover completed.
    let cutover = state.join("identity-cutover");
    fs::create_dir_all(&cutover).unwrap();
    let plan = serde_json::json!({"schema":2,"host":"testhost","inbox_only":false,"mappings":[],"original":{},"writes":{},"remove":[],"registry":{"host":"testhost","backup":{},"projection":{}},"registry_reads":[],"owned":{}});
    fs::write(cutover.join("journal.json"), plan.to_string()).unwrap();
    fs::write(
        cutover.join("approved.json"),
        serde_json::json!({"schema":2,"hosts":[plan],"grants":{}}).to_string(),
    )
    .unwrap();
    fs::write(
        cutover.join("complete.json"),
        r#"{"schema":2,"host":"testhost"}"#,
    )
    .unwrap();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    fs::write(
        state.join("install.json"),
        format!(
            r#"{{"checkout":"{}","commit":"{a}","by":"local","at":{now}}}"#,
            checkout.display()
        ),
    )
    .unwrap();
    // Fetched just now: the thread re-counts with local git, no fetch.
    fs::write(
        state.join("upgrade.json"),
        format!(r#"{{"fetched_at":{now},"upstream":"{b}","upstream_name":"origin/main","behind":1,"changes":[]}}"#),
    )
    .unwrap();

    let exe = env!("CARGO_BIN_EXE_vega-post");
    let mut cmd = Command::new(exe);
    let out = fs::File::create(home.join("relay.log")).unwrap();
    cmd.arg("relay").stdout(out).stderr(Stdio::null());
    env(&mut cmd, &home, &bin);
    let mut relay = Relay(cmd.spawn().unwrap());

    let prompts = home.join("prompts");
    // The fake pane shows Claude's empty input box, so nothing holds the
    // typing (the quiet wait on a screen without a known box is unit-tested:
    // main.rs, unknown_holds). The bound is for a loaded host.
    let typed = wait_for("the upgrade proposal", Duration::from_secs(45), || {
        fs::read_to_string(&prompts)
            .ok()
            .filter(|t| t.contains("vega upgrade available"))
    });
    assert!(relay.0.try_wait().unwrap().is_none(), "vegad exited");
    let history = home.join("state/vega/history-outbox/testhost");
    wait_for(
        "local mail history receipt",
        Duration::from_secs(15),
        || {
            let files = vega_herdr::history::pending(&history).ok()?;
            let events: Vec<serde_json::Value> = files
                .iter()
                .filter_map(|p| serde_json::from_slice(&fs::read(p).ok()?).ok())
                .collect();
            let local: Vec<_> = events
                .iter()
                .filter(|e| e["kind"] == "mail.local")
                .collect();
            if local.is_empty() {
                return None;
            }
            assert_eq!(local.len(), 1);
            assert_eq!(local[0]["data"]["pane"], "t1");
            assert!(local[0]["data"]["body"]
                .as_str()
                .unwrap()
                .contains("Ask the user"));
            Some("captured".into())
        },
    );
    let sent: Vec<serde_json::Value> = typed
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let sent: Vec<_> = sent
        .iter()
        .filter(|v| {
            v["text"]
                .as_str()
                .unwrap()
                .contains("vega upgrade available")
        })
        .collect();
    assert_eq!(sent.len(), 1, "{typed}");
    assert_eq!(sent[0]["pane"], "t1", "{typed}");
    let line = sent[0]["text"].as_str().unwrap();
    assert!(
        line.starts_with("[tool vega-upgrade] vega upgrade available: 1 commit"),
        "{line}"
    );
    assert!(line.contains("Ask the user"), "{line}");
    assert!(!line.contains('\n'));
    // Proposed once per upstream state.
    let check = fs::read_to_string(state.join("upgrade.json")).unwrap();
    assert!(check.contains(&format!(r#""proposed": "{b}""#)), "{check}");

    let mut st = Command::new(exe);
    st.args(["relay", "status"]);
    env(&mut st, &home, &bin);
    let out = String::from_utf8_lossy(&st.output().unwrap().stdout).into_owned();
    assert!(out.contains("vegad: running"), "{out}");
    assert!(
        out.contains("broker: local (broker nats://127.0.0.1:9 unreachable)"),
        "{out}"
    );
    assert!(
        out.contains("off: mail relay, registry, commands, beads sync, ci verdict mail"),
        "{out}"
    );

    let log = fs::read_to_string(home.join("relay.log")).unwrap_or_default();
    // Sample output with `--nocapture`.
    eprintln!("{out}---\n{log}---\n{typed}");
    assert!(
        log.contains("local: tool vega-upgrade mail typed into t1"),
        "{log}"
    );
}
