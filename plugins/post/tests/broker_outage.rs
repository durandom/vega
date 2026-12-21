#![cfg(all(unix, not(feature = "client-only")))]
//! A broker that goes away while vegad runs (docs/design/vegad.md, Broker
//! outage, vega-lhc.205): a local nats-server, killed mid-run and started
//! again on the same port. vegad keeps labelling hc's terminals, logs the
//! outage once, notes it for the human and reconnects. Temp HOME, fake hc.
//!
//! vegad runs with its loop cadences at 1/SPEEDUP (`VEGA_POST_TEST_SPEEDUP`,
//! src/pace.rs): the loss, the probe backoff, the sidebar renewal and the
//! bounce retry take seconds, not the minutes of production. Each phase may
//! meet any step of the backoff, so the bounds below come from vegad's own;
//! the waits end on their condition, only a failure waits a bound out.

use std::fs;
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// The divisor of vegad's loop cadences in this test.
const SPEEDUP: u64 = 20;
/// Local mode's longest gap between probes (`PROBE_EVERY`, main.rs).
const PROBE_GAP: Duration = Duration::from_secs(60 / SPEEDUP);
/// One bounded broker step: the probe's connect, the setup (`outage::CALL`,
/// not sped up).
const BROKER_CALL: Duration = vega_registry::BROKER_WAIT;
/// A changed row reaching hc: the next metadata refresh, up to one
/// `REGISTRY_EVERY` (15 s, main.rs) away, then the sidebar's 5 s tick (`TICK`,
/// sidebar.rs). hc labels are sent when they change, never renewed.
const RELABEL: Duration = Duration::from_secs((15 + 5) / SPEEDUP);
/// The retry of a bounce the broker could not check (`CI_RETRY`, main.rs).
const BOUNCE_RETRY: Duration = Duration::from_secs(30 / SPEEDUP);
/// Headroom for a machine busy with a full check, and vegad's 1 s loop tick.
/// Only a failure waits this.
const LOAD: Duration = Duration::from_secs(20);

/// The next probe at the worst backoff step, its connect and the setup.
fn through_next_probe() -> Duration {
    PROBE_GAP + BROKER_CALL + BROKER_CALL + LOAD
}

/// Kills the process when the test ends, pass or fail.
struct Proc(Child);

impl Drop for Proc {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Two claude terminals; t1 closes once `$HOME/t1-closed` exists. Labels for
/// t2 sent while vegad's state says local also go to `local-reports`.
const FAKE_HC: &str = include_str!("fixtures/hc-outage.py");

fn broker(conf: &Path) -> Proc {
    Proc(
        Command::new("nats-server")
            .arg("-c")
            .arg(conf)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("nats-server on PATH (mise)"),
    )
}

#[track_caller]
fn wait_for(log: &Path, what: &str, within: Duration, mut ready: impl FnMut() -> bool) {
    let until = Instant::now() + within;
    while !ready() {
        assert!(
            Instant::now() < until,
            "timed out waiting for {what}; vegad log:\n{}",
            fs::read_to_string(log).unwrap_or_default()
        );
        std::thread::sleep(Duration::from_millis(200));
    }
}

fn local_reports(home: &Path) -> Vec<String> {
    fs::read_to_string(home.join("local-reports"))
        .unwrap_or_default()
        .lines()
        .map(String::from)
        .collect()
}

/// The role t2 gets during the outage; vegad passes a foreign role on.
const ROLE: &str = "gate-reviewer";

/// Whether a `terminal.label` request is vegad's row for t2 with that role.
fn relabelled(report: &str) -> bool {
    let p: serde_json::Value = serde_json::from_str(report).unwrap();
    p["terminal"] == "t2"
        && p["labels"]["vega.role"] == ROLE
        && p["labels"]["vega.host"].is_string()
}

#[test]
fn a_lost_broker_leaves_the_sidebar_running_and_vegad_reconnects() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().canonicalize().unwrap();
    let home = home.as_path();
    let bin = home.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let py = Command::new("python3")
        .args(["-c", "import sys; print(sys.executable)"])
        .output()
        .unwrap();
    let py = String::from_utf8(py.stdout).unwrap();
    fs::write(bin.join("hc"), format!("#!{}\n{FAKE_HC}", py.trim())).unwrap();
    fs::set_permissions(bin.join("hc"), fs::Permissions::from_mode(0o755)).unwrap();
    let state = home.join("state/vega");
    // Startup past the one-time identity cutover.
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

    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let conf = home.join("nats.conf");
    fs::write(
        &conf,
        format!(
            "listen: 127.0.0.1:{port}\njetstream {{ store_dir: \"{}\", max_file_store: 64G }}\n",
            home.join("js").display()
        ),
    )
    .unwrap();
    let mut nats = broker(&conf);
    let url = format!("nats://127.0.0.1:{port}");
    // The registry bucket, as titan has it; identity startup reads it.
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let mut client = None;
            for _ in 0..100 {
                if let Ok(c) = async_nats::connect(&url).await {
                    client = Some(c);
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            async_nats::jetstream::new(client.expect("broker starts"))
                .create_key_value(async_nats::jetstream::kv::Config {
                    bucket: vega_registry::BUCKET.into(),
                    history: 1,
                    ..Default::default()
                })
                .await
                .unwrap();
        });

    // A private copy: any cargo run in this target dir re-links the original,
    // and vegad would take that for an upgrade and exec it mid-test.
    let exe = bin.join("vega-post");
    fs::copy(env!("CARGO_BIN_EXE_vega-post"), &exe).unwrap();
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    let cmd = |args: &[&str]| {
        let mut c = Command::new(&exe);
        c.args(args)
            .env_clear()
            .env("HOME", home)
            .env("XDG_STATE_HOME", home.join("state"))
            .env("XDG_CONFIG_HOME", home.join("config"))
            .env("PATH", &path)
            .env("VEGA_NATS_URL", &url)
            .env("VEGA_TEST_NATIVE_HOST", "fixture")
            .env("VEGA_POST_HOST", "testhost")
            .env("VEGA_POST_TEST_SPEEDUP", SPEEDUP.to_string())
            // The test hosts every terminal's process, the sender's too.
            .env("FAKE_PID", std::process::id().to_string())
            .current_dir(home);
        c
    };
    let log_file = home.join("relay.log");
    let mut relay = cmd(&["relay"]);
    relay
        .stdout(fs::File::create(&log_file).unwrap())
        .stderr(Stdio::null());
    let relay = Proc(relay.spawn().unwrap());
    let log = || fs::read_to_string(&log_file).unwrap_or_default();
    let broker_state =
        || fs::read_to_string(state.join("post-relay-testhost.broker")).unwrap_or_default();

    wait_for(
        &log_file,
        "the broker loop",
        Duration::from_secs(30),
        || log().contains("relay: testhost watching"),
    );
    assert_eq!(broker_state().trim(), "connected");
    // t2 mails t1, which closes unread during the outage.
    let sent = cmd(&["send", "t1", "hello"])
        .env("HC_TERMINAL_ID", "t2")
        .output()
        .unwrap();
    assert!(sent.status.success(), "{sent:?}");
    wait_for(&log_file, "the mail", Duration::from_secs(20), || {
        log().contains("seen: t2 -> t1")
    });

    // Accepted HDD pauses must not turn into a setup failure or outage.
    // Only stop this test's child broker; resume before observing failures.
    assert_eq!(unsafe { libc::kill(nats.0.id() as i32, libc::SIGSTOP) }, 0);
    let paused_read = cmd(&["log", "--limit", "1"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    std::thread::sleep(Duration::from_secs(11));
    assert_eq!(unsafe { libc::kill(nats.0.id() as i32, libc::SIGCONT) }, 0);
    let read = paused_read.wait_with_output().unwrap();
    assert!(read.status.success(), "archive read after pause: {read:?}");
    assert_eq!(broker_state().trim(), "connected");
    assert!(!log().contains("broker: lost"), "{}", log());
    assert!(!log().contains("broker: setup failed"), "{}", log());

    // The broker goes away.
    let _ = nats.0.kill();
    let _ = nats.0.wait();
    wait_for(&log_file, "local mode", BROKER_CALL + LOAD, || {
        broker_state().starts_with("local")
    });
    let lost = log();
    assert_eq!(
        lost.matches("broker: lost").count(),
        1,
        "the outage is logged once:\n{lost}"
    );
    // No counts while the client is away: only one in flight at the kill can
    // fail (docs/design/vegad.md, Broker outage), not one per poll.
    assert!(lost.matches("count failed").count() <= 1, "{lost}");
    let notes = || -> Vec<serde_json::Value> {
        fs::read_dir(state.join("notes"))
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| serde_json::from_str(&fs::read_to_string(e.path()).ok()?).ok())
            .filter(|n: &serde_json::Value| n["kind"] == "broker")
            .collect()
    };
    let outage = notes();
    assert_eq!(outage.len(), 1, "{outage:?}");
    assert!(outage[0]["resolved"].is_null(), "{outage:?}");
    fs::write(home.join("t1-closed"), "").unwrap();
    wait_for(
        &log_file,
        "the closed pane",
        Duration::from_secs(20),
        || log().contains("bounce: t1 closed with unread mail; bounced once the broker is back"),
    );

    // A broker that accepts the connection but not the setup (no JetStream)
    // does not end the outage: same note, still local.
    let bare = home.join("bare.conf");
    fs::write(&bare, format!("listen: 127.0.0.1:{port}\n")).unwrap();
    let mut half = broker(&bare);
    wait_for(&log_file, "the failed setup", through_next_probe(), || {
        log().contains("broker: setup failed")
    });
    wait_for(
        &log_file,
        "local mode again",
        Duration::from_secs(10),
        || broker_state().starts_with("local"),
    );
    let outage = notes();
    assert_eq!(outage.len(), 1, "one note per outage: {outage:?}");
    assert!(outage[0]["resolved"].is_null(), "{outage:?}");
    assert!(!log().contains("outage note cleared"), "{}", log());
    let _ = half.0.kill();
    let _ = half.0.wait();

    // The sidebar keeps labelling without the broker: a role t2 gets only
    // now, in local mode, reaches hc as `hc label t2 vega.role=...`.
    assert!(
        !local_reports(home).iter().any(|r| relabelled(r)),
        "{:?}",
        local_reports(home)
    );
    fs::write(home.join("t2-role"), ROLE).unwrap();
    wait_for(
        &log_file,
        "a label change without the broker",
        RELABEL + LOAD,
        || local_reports(home).iter().any(|r| relabelled(r)),
    );
    assert!(
        broker_state().starts_with("local"),
        "labelled in local mode: {}",
        broker_state()
    );
    assert!(
        relay.0.id() > 0 && cmd(&["relay", "status"]).output().is_ok(),
        "vegad answers"
    );

    // The broker comes back on the same port.
    let _nats = broker(&conf);
    wait_for(&log_file, "the reconnect", through_next_probe(), || {
        broker_state().trim() == "connected"
            && log().matches("relay: testhost watching").count() == 2
    });
    let back = log();
    eprintln!("{back}");
    assert!(
        back.contains("broker: reachable, leaving local mode"),
        "{back}"
    );
    assert!(back.contains("broker: outage note cleared"), "{back}");
    assert_eq!(back.matches("broker: lost").count(), 1, "{back}");
    let outage = notes();
    assert!(outage[0]["resolved"].is_i64(), "{outage:?}");
    // The sender hears of the closed pane after all: a first try that fails
    // is retried after 30 s (docs/design/vegad.md, Broker outage).
    wait_for(
        &log_file,
        "the bounce",
        BOUNCE_RETRY + BROKER_CALL + LOAD,
        || log().contains("bounce: t1 unread, mailed t2 on testhost"),
    );
}
