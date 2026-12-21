#![cfg(all(unix, not(feature = "client-only")))]
//! Actual CLI + relay + local broker, with the hc core faked.
//! Sending successfully is insufficient: every direction must type a pointer
//! and the recipient must read the original body from its own inbox.
use serde_json::{json, Value};
use std::{
    fs,
    io::Write,
    net::TcpListener,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

struct Proc(Child);
impl Drop for Proc {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn write(path: &Path, v: &Value) {
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, v.to_string()).unwrap();
    fs::rename(tmp, path).unwrap();
}
fn wait(home: &Path, what: &str, mut ready: impl FnMut() -> bool) {
    let until = Instant::now() + Duration::from_secs(35);
    while !ready() {
        assert!(
            Instant::now() < until,
            "waiting for {what}: {}",
            fs::read_to_string(home.join("relay.log")).unwrap_or_default()
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}
struct Fixture {
    home: tempfile::TempDir,
    url: String,
    host: String,
    exe: PathBuf,
    _nats: Proc,
    relay: Option<Proc>,
}
impl Fixture {
    fn new() -> Self {
        Self::new_host("testhost")
    }
    fn new_host(host: &str) -> Self {
        let home = tempfile::tempdir().unwrap();
        let h = home.path();
        let bin = h.join("bin");
        fs::create_dir(&bin).unwrap();
        let py = Command::new("python3")
            .args(["-c", "import sys; print(sys.executable)"])
            .output()
            .unwrap();
        let py = String::from_utf8(py.stdout).unwrap();
        fs::write(
            bin.join("hc"),
            format!("#!{}\n{}", py.trim(), include_str!("fixtures/hc-mail.py")),
        )
        .unwrap();
        fs::set_permissions(bin.join("hc"), fs::Permissions::from_mode(0o755)).unwrap();
        let exe = bin.join("vega-post");
        fs::copy(env!("CARGO_BIN_EXE_vega-post"), &exe).unwrap();
        let terminals:Vec<_>=["t1","t2","io/t9","t5"].iter().map(|p| json!({"argv":[],"labels":{},"created_ms":0,"screen":"exact","cols":80,"rows":24,"address":p,"state":"live","name":p,"cwd":h,"turn":0,"status":{"app":"claude-code","state":"idle"}})).collect();
        write(&h.join("hc.json"), &json!({"terminals":terminals}));
        let cutover = h.join("state/vega/identity-cutover");
        fs::create_dir_all(&cutover).unwrap();
        let plan = json!({"schema":2,"host":host,"inbox_only":false,"mappings":[],"original":{},"writes":{},"remove":[],"registry":{"host":host,"backup":{},"projection":{}},"registry_reads":[],"owned":{}});
        write(&cutover.join("journal.json"), &plan);
        write(
            &cutover.join("approved.json"),
            &json!({"schema":2,"hosts":[plan],"grants":{}}),
        );
        write(
            &cutover.join("complete.json"),
            &json!({"schema":2,"host":host}),
        );
        let port = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let conf = h.join("nats.conf");
        fs::write(
            &conf,
            format!(
                "listen: 127.0.0.1:{port}\njetstream {{ store_dir: \"{}\", max_file_store: 64G }}\n",
                h.join("js").display()
            ),
        )
        .unwrap();
        let nats = Proc(
            Command::new("nats-server")
                .arg("-c")
                .arg(conf)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap(),
        );
        let url = format!("nats://127.0.0.1:{port}");
        runtime().block_on(async {
            let until = Instant::now() + Duration::from_secs(10);
            let c = loop {
                if let Ok(c) = async_nats::connect(&url).await {
                    break c;
                }
                assert!(Instant::now() < until);
                tokio::time::sleep(Duration::from_millis(50)).await;
            };
            async_nats::jetstream::new(c)
                .create_key_value(async_nats::jetstream::kv::Config {
                    bucket: vega_registry::BUCKET.into(),
                    ..Default::default()
                })
                .await
                .unwrap();
        });
        Self {
            home,
            url,
            host: host.into(),
            exe,
            _nats: nats,
            relay: None,
        }
    }
    fn command(&self, args: &[&str], pane: Option<&str>) -> Command {
        let h = self.home.path();
        let mut c = Command::new(&self.exe);
        c.args(args)
            .env_clear()
            .env("HOME", h)
            .env("XDG_STATE_HOME", h.join("state"))
            .env("XDG_CONFIG_HOME", h.join("config"))
            .env("PATH", format!("{}:/usr/bin:/bin", h.join("bin").display()))
            .env("FAKE_PID", std::process::id().to_string())
            .env("VEGA_TEST_NATIVE_HOST", "fixture")
            .env("VEGA_POST_HOST", &self.host)
            .env("VEGA_NATS_URL", &self.url)
            .env("VEGA_POST_TEST_SPEEDUP", "20")
            .current_dir(h);
        if let Some(p) = pane {
            c.env("HC_TERMINAL_ID", p);
        }
        if h.join("ci-gh").exists() {
            c.env("VEGA_CI_GH", h.join("ci-gh"));
        }
        c
    }
    fn post(&self, args: &[&str], pane: &str) -> String {
        let o = self.command(args, Some(pane)).output().unwrap();
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        );
        assert!(o.status.success(), "{args:?}: {text}");
        text
    }
    fn start(&mut self) {
        self.start_with_mode("stream (hc events.subscribe)");
    }
    fn start_with_mode(&mut self, mode: &str) {
        let mut c = self.command(&["relay"], None);
        c.stdout(fs::File::create(self.home.path().join("relay.log")).unwrap())
            .stderr(Stdio::null());
        self.relay = Some(Proc(c.spawn().unwrap()));
        wait(self.home.path(), "watchers", || {
            self.log().contains(mode)
                && self
                    .log()
                    .contains(&format!("relay: {} watching", self.host))
        });
    }
    fn log(&self) -> String {
        fs::read_to_string(self.home.path().join("relay.log")).unwrap_or_default()
    }
    fn prompts(&self, pane: &str) -> Vec<Value> {
        fs::read_to_string(self.home.path().join("prompts"))
            .unwrap_or_default()
            .lines()
            .filter_map(|s| serde_json::from_str::<Value>(s).ok())
            .filter(|v| v["pane"] == pane)
            .collect()
    }
    fn status(&self, pane: &str, status: &str, seq: u64) {
        let file = self.home.path().join("hc.json");
        let mut v: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        for t in v["terminals"].as_array_mut().unwrap() {
            if t["address"] == pane {
                t["status"]["state"] = json!(status);
            }
        }
        write(&file, &v);
        self.event(json!({"method":"event","params":{"seq":seq,"terminal":pane,"type":"status","data":{"status":{"state":status}}}}));
    }
    fn event(&self, v: Value) {
        writeln!(
            fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(self.home.path().join("events"))
                .unwrap(),
            "{v}"
        )
        .unwrap();
    }
}
fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

fn merged_pr(h: &Path) {
    let gh = h.join("ci-gh");
    fs::write(&gh, "#!/bin/sh\nprintf 'HTTP/2.0 200 OK\\n\\n{\"state\":\"closed\",\"merged\":true,\"head\":{\"sha\":\"abcdef01\"}}\\n'\n").unwrap();
    fs::set_permissions(&gh, fs::Permissions::from_mode(0o755)).unwrap();
}

fn watch_pr(h: &Path, pane: &str) -> PathBuf {
    let target = vega_ci_watch::Target::pr("github.com", "o/r", 42);
    let watch = h.join(format!(
        "state/vega/ci/watch/{}__{}.json",
        target.key(),
        pane.replace([':', '/'], "_")
    ));
    fs::create_dir_all(watch.parent().unwrap()).unwrap();
    write(
        &watch,
        &json!({
            "target":target,
            "pane":pane, "since":0
        }),
    );
    watch
}

#[test]
fn missed_local_creation_recovers_a_headless_codex_workers_watch_pointer_and_ack() {
    let mut worker = Fixture::new_host("rhea");
    let h = worker.home.path().to_path_buf();
    merged_pr(&h);
    worker.start();
    // The local stream missed creation. terminal.list and terminal.get see
    // this live worker, whose parent belongs to a different machine.
    let path = h.join("hc.json");
    let mut inventory: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    inventory["terminals"].as_array_mut().unwrap().push(json!({
        "address":"t34", "name":"worker", "state":"live",
        "argv":["codex"], "cwd":h, "labels":{"vega.mode":"headless"}, "created_ms":0,
        "screen":"exact", "cols":80, "rows":24, "turn":0,
        "parent":"ganymede/t1", "status":{"app":"codex","state":"idle"}
    }));
    write(&path, &inventory);
    let watch = watch_pr(&h, "t34");
    wait(&h, "CI verdict despite missed creation", || {
        assert!(!worker.log().contains("unwatched"), "{}", worker.log());
        !worker.prompts("t34").is_empty()
    });
    let inbox = worker.post(&["inbox"], "t34");
    assert!(inbox.contains("merged") && inbox.contains("o/r"), "{inbox}");
    assert!(inbox.contains("acked: 1"), "{inbox}");
    let reread = worker.post(&["inbox"], "t34");
    assert!(reread.contains("0 messages for t34"), "{reread}");
    assert!(!watch.exists());
}

#[test]
fn remote_worker_ci_watch_mails_the_owning_core_after_a_local_snapshot() {
    let mut origin = Fixture::new_host("ganymede");
    let mut worker = Fixture::new_host("rhea");
    worker.url = origin.url.clone();
    let h = worker.home.path();
    write(
        &h.join("hc.json"),
        &json!({"terminals":[{
            "address":"t34", "name":"remote-worker", "state":"live",
            "argv":[], "cwd":h, "labels":{}, "created_ms":0,
            "screen":"exact", "cols":80, "rows":24, "turn":0,
            "parent":"ganymede/t1", "status":{"app":"codex","state":"idle"}
        }]}),
    );
    worker.start();

    let h = origin.home.path().to_path_buf();
    merged_pr(&h);
    origin.start(); // the local snapshot has no t34
    let watch = watch_pr(&h, "hc:rhea/t34");
    wait(&h, "CI verdict pointer on rhea", || {
        !worker.prompts("t34").is_empty()
    });
    assert!(!origin.log().contains("unwatched"), "{}", origin.log());
    assert!(origin.prompts("t34").is_empty());
    let inbox = worker.post(&["inbox"], "t34");
    assert!(inbox.contains("merged"), "{inbox}");
    assert!(inbox.contains("o/r"), "{inbox}");
    assert!(!watch.exists(), "merged PR ends the watch after mailing");
}

#[test]
fn hc_mail_is_delivered_and_read_in_every_direction_and_spelling() {
    let mut f = Fixture::new();
    f.start();
    for (sender, recipient, target) in [
        ("t5", "t2", "hc:t2"),
        ("t1", "t2", "t2"),
        ("t2", "t5", "t5"),
        ("t2", "t1", "hc:t1"),
    ] {
        let body = format!("mail-{sender}-{recipient}");
        let before = f.prompts(recipient).len();
        f.post(&["send", target, &body], sender);
        wait(f.home.path(), &body, || f.prompts(recipient).len() > before);
        let inbox = f.post(&["inbox"], recipient);
        assert!(inbox.contains(&body), "{inbox}");
    }
    let entries = runtime().block_on(async {
        let c = async_nats::connect(&f.url).await.unwrap();
        let kv = vega_registry::bucket(&c).await.unwrap();
        vega_registry::read(&c, &kv).await.unwrap()
    });
    let a = entries
        .entries
        .get(&vega_registry::agent_key("testhost", "hc:t2"))
        .unwrap();
    assert_eq!(a["backend"], "hc");
    assert_eq!(a["address"], "hc:t2");
    assert_eq!(a["kind"], "claude");
    assert!(!entries
        .entries
        .contains_key(&vega_registry::agent_key("testhost", "io/t9")));
    assert!(
        !f.log().contains("pane gone:"),
        "a snapshot removed a live terminal: {}",
        f.log()
    );

    // Done uses plain send; a fresh blocked status refuses even urgent mail.
    f.status("t2", "done", 10);
    let n = f.prompts("t2").len();
    f.post(&["send", "t2", "done-recipient"], "t1");
    wait(f.home.path(), "done pointer", || f.prompts("t2").len() > n);
    assert!(!f.prompts("t2").last().unwrap()["args"]
        .as_array()
        .unwrap()
        .contains(&json!("--if")));
    assert!(f.post(&["inbox"], "t2").contains("done-recipient"));
    f.status("t2", "blocked", 11);
    let n = f.prompts("t2").len();
    f.post(&["send", "--now", "t2", "blocked-recipient"], "t1");
    wait(f.home.path(), "blocked refusal", || {
        f.log().contains("t2 is blocked")
    });
    assert_eq!(f.prompts("t2").len(), n);
    f.status("t2", "working", 12);
    wait(f.home.path(), "urgent queued pointer", || {
        f.prompts("t2").len() > n
    });
    assert!(f.post(&["inbox"], "t2").contains("blocked-recipient"));

    // Missed events: restart subscription and recover from a fresh snapshot.
    f.status("t2", "idle", 13);
    f.event(json!({"method":"missed","params":{}}));
    let n = f.prompts("t2").len();
    f.post(&["send", "hc:t2", "after-missed"], "t1");
    wait(f.home.path(), "resnapshot delivery", || {
        f.prompts("t2").len() > n
    });
    assert!(f.post(&["inbox"], "t2").contains("after-missed"));
}

#[test]
fn polling_fallback_delivers_without_an_event_stream() {
    let mut f = Fixture::new();
    let parents = f.home.path().join("state/vega/parents");
    fs::create_dir_all(&parents).unwrap();
    let adopted = json!({"name":"t2","parent":"t5","host":"testhost"});
    write(&parents.join("local_hc-7432"), &adopted);
    let file = f.home.path().join("hc.json");
    let mut terminals: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    terminals["terminals"][1]["parent"] = json!("t1");
    write(&file, &terminals);
    fs::write(f.home.path().join("poll-mode"), "").unwrap();
    let mut c = f.command(&["relay"], None);
    c.stdout(fs::File::create(f.home.path().join("relay.log")).unwrap())
        .stderr(Stdio::null());
    f.relay = Some(Proc(c.spawn().unwrap()));
    wait(f.home.path(), "poll mode", || {
        f.log().contains("hc mode: poll") && f.log().contains("relay: testhost watching")
    });
    f.post(&["send", "hc:t2", "poll-mail"], "t5");
    wait(f.home.path(), "poll delivery", || {
        !f.prompts("t2").is_empty()
    });
    assert!(f.post(&["inbox"], "t2").contains("poll-mail"));
    let saved: Value =
        serde_json::from_slice(&fs::read(parents.join("local_hc-7432")).unwrap()).unwrap();
    assert_eq!(
        saved, adopted,
        "native parent must not overwrite vega adoption"
    );
}

#[test]
fn invalid_subscription_replies_fall_back_to_polling_and_deliver_mail() {
    for (broken, reason) in [
        ("wrong-id", "invalid events.subscribe reply"),
        (
            "missing-seq",
            "events.subscribe: result.seq: required field missing",
        ),
    ] {
        let mut f = Fixture::new();
        fs::write(f.home.path().join("broken-subscription"), broken).unwrap();
        f.start_with_mode(&format!("hc mode: poll (terminal.list; {reason})"));
        assert!(!f.log().contains("stream (hc events.subscribe)"));
        f.post(&["send", "hc:t2", "invalid-subscription-mail"], "t5");
        wait(
            f.home.path(),
            "poll delivery after rejected subscription",
            || !f.prompts("t2").is_empty(),
        );
        assert!(f
            .post(&["inbox"], "t2")
            .contains("invalid-subscription-mail"));
    }
}

#[test]
fn hc_parent_queue_done_silence_and_closure_use_the_existing_ledger() {
    let mut f = Fixture::new();
    let state = f.home.path().join("state/vega");
    let file = f.home.path().join("hc.json");
    let mut terminals: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    terminals["terminals"][1]["parent"] = json!("t1");
    write(&file, &terminals);
    f.start();
    assert!(state.join("parents/local_hc-7432").exists());
    assert!(
        !state.join("briefs/local_hc-7432").exists(),
        "discovery is not a new brief"
    );
    f.status("t2", "working", 1);
    f.post(&["send", "t2", "peer-queued"], "t5");
    wait(f.home.path(), "peer queue", || !f.prompts("t2").is_empty());
    assert!(f.post(&["inbox"], "t2").contains("peer-queued"));
    let before = f.prompts("t2").len();
    f.post(&["send", "hc:t2", "parent-queued"], "t1");
    wait(f.home.path(), "parent queue", || {
        f.prompts("t2").len() > before
    });
    assert!(!f.prompts("t2").last().unwrap()["args"]
        .as_array()
        .unwrap()
        .contains(&json!("--if")));
    let inbox = f.post(&["inbox"], "t2");
    assert!(inbox.contains("parent-queued"));
    f.post(
        &[
            "done",
            "--to",
            "t1",
            "--outcome",
            "succeeded",
            "finished-task",
        ],
        "t2",
    );
    wait(f.home.path(), "done ledger", || {
        state.join("done/local_hc-7432").exists()
    });
    assert!(fs::read_to_string(state.join("done/local_hc-7432"))
        .unwrap()
        .contains("finished-task"));
    f.status("t2", "done", 2);
    wait(f.home.path(), "parent pointer", || {
        !f.prompts("t1").is_empty()
    });
    assert!(f.post(&["inbox"], "t1").contains("finished-task"));

    // A new brief settles the previous report; an unreported turn is silent.
    f.post(&["send", "t2", "new-task"], "t1");
    wait(f.home.path(), "settled report", || {
        !state.join("done/local_hc-7432").exists()
    });
    f.status("t2", "working", 3);
    f.status("t2", "idle", 4);
    wait(f.home.path(), "silent ledger", || {
        state.join("silent/local_hc-7432").exists()
    });
    f.post(&["inbox"], "t2");

    // Busy child closes before reading ordinary mail: bounce goes to its sender.
    f.status("t2", "working", 5);
    f.post(&["send", "t2", "closed-unread"], "t5");
    wait(f.home.path(), "unread mail seen", || {
        f.log().matches("seen: t5 -> t2").count() >= 2
    });
    let file = f.home.path().join("hc.json");
    let mut v: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    v["terminals"]
        .as_array_mut()
        .unwrap()
        .retain(|t| t["address"] != "t2");
    write(&file, &v);
    f.event(
        json!({"method":"event","params":{"seq":6,"terminal":"t2","type":"finished","data":{}}}),
    );
    wait(f.home.path(), "bounce", || {
        f.log().contains("bounce: t2 unread, mailed t5")
    });
    assert!(f
        .post(&["inbox"], "t5")
        .contains("t2 on testhost closed before it read your mail"));
    assert!(!state.join("silent/local_hc-7432").exists());
    assert!(!state.join("parents/local_hc-7432").exists());
}

#[test]
fn hc_snapshot_cleans_closed_children_and_working_children_do_not_need_parent() {
    let mut f = Fixture::new();
    let state = f.home.path().join("state/vega");
    // Durable leftovers from before a relay restart: working, finished, absent.
    for (pane, encoded) in [("t2", "7432"), ("t3", "7433"), ("t4", "7434")] {
        for kind in ["parents", "silent", "done"] {
            fs::create_dir_all(state.join(kind)).unwrap();
            let value = match kind {
                "parents" => json!({"name":pane,"parent":"t1","host":"testhost"}),
                "done" => json!({"outcome":"succeeded","summary":"durable report"}),
                _ => json!({}),
            };
            write(
                &state.join(kind).join(format!("local_hc-{encoded}")),
                &value,
            );
        }
    }
    let file = f.home.path().join("hc.json");
    let mut v: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    v["terminals"][1]["status"]["state"] = json!("working");
    v["terminals"].as_array_mut().unwrap().push(json!({
        "argv":[],"cwd":"/fixture","created_ms":0,"screen":"exact","cols":80,"rows":24,"labels":{},"address":"t3", "state":"finished", "parent":"t1"
    }));
    write(&file, &v);
    f.start();
    wait(f.home.path(), "snapshot cleanup and metadata", || {
        !state.join("parents/local_hc-7433").exists()
            && !state.join("parents/local_hc-7434").exists()
            && f.home.path().join("labels").exists()
    });
    // Allow several attention/metadata ticks with the parent idle.
    std::thread::sleep(Duration::from_secs(2));
    for kind in ["parents", "silent", "done"] {
        assert!(state.join(kind).join("local_hc-7432").exists());
        for encoded in ["7433", "7434"] {
            assert!(!state
                .join(kind)
                .join(format!("local_hc-{encoded}"))
                .exists());
        }
    }
    assert!(
        f.prompts("t1").is_empty(),
        "working child woke parent: {:?}",
        f.prompts("t1")
    );

    // A removed event clears durable state too, even without unread mail.
    f.event(
        json!({"method":"event","params":{"seq":1,"terminal":"t2","type":"removed","data":{}}}),
    );
    wait(f.home.path(), "removed child ledgers", || {
        ["parents", "silent", "done"]
            .iter()
            .all(|kind| !state.join(kind).join("local_hc-7432").exists())
    });
}

#[test]
fn hc_status_race_keeps_pointer_pending_and_local_delivery_uses_hc() {
    let mut f = Fixture::new();
    f.start();
    fs::write(f.home.path().join("race"), "blocked").unwrap();
    f.post(&["send", "t2", "racing-status"], "t5");
    wait(f.home.path(), "atomic refusal", || {
        f.log().contains("pointer failed: t2: agent_blocked")
    });
    assert!(f.prompts("t2").is_empty());
    fs::remove_file(f.home.path().join("race")).unwrap();
    wait(f.home.path(), "pending retry", || {
        !f.prompts("t2").is_empty()
    });
    assert!(f.post(&["inbox"], "t2").contains("racing-status"));
    // Inbox-only direct path also uses the target backend, without a broker.
    let before = f.prompts("t2").len();
    let out = f
        .command(&["send", "hc:t2", "local-hc-body"], Some("t5"))
        .env("VEGA_POST_INBOX_ONLY", "testhost")
        .env("VEGA_NATS_URL", "nats://127.0.0.1:9")
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(f.prompts("t2").len(), before + 1);
    assert!(f.prompts("t2").last().unwrap()["text"]
        .as_str()
        .unwrap()
        .contains("local-hc-body"));
}

#[test]
fn peer_pointer_reaches_working_codex_with_a_plain_placeholder_immediately() {
    let mut f = Fixture::new();
    let home = f.home.path();
    let file = home.join("hc.json");
    let mut terminals: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    terminals["terminals"][1]["parent"] = json!("t1");
    terminals["terminals"][1]["status"] = json!({"app":"codex", "state":"working"});
    write(&file, &terminals);
    fs::write(home.join("hc-screen"), "output\n› Ask Codex to do anything\n\n  GPT-6.1-Sol medium · vega.sidebar-config · sidebar-config · Working · 475K window · Context 29% used\n  ← for agents · ? for shortcuts\n").unwrap();
    f.start();
    f.post(&["send", "hc:t2", "steer-working-codex"], "t5");
    // The fixture's deadline is 35 s, below the 60 s quiet hold.
    wait(f.home.path(), "peer pointer without a draft hold", || {
        !f.prompts("t2").is_empty()
    });
    assert!(!f.log().contains("pointer held: t2"), "{}", f.log());
    assert!(!f.prompts("t2")[0]["args"]
        .as_array()
        .unwrap()
        .contains(&json!("--if")));
    assert!(f.post(&["inbox"], "t2").contains("steer-working-codex"));
}

#[test]
fn pointer_waits_for_a_draft_in_an_hc_input_box_and_goes_at_once_on_an_empty_one() {
    let mut f = Fixture::new();
    f.start();
    f.status("t2", "working", 1);
    let screen = f.home.path().join("hc-screen");
    fs::write(
        &screen,
        "done\n────────\n❯ half a sentence\n────────\n status\n",
    )
    .unwrap();
    f.post(&["send", "t2", "drafted"], "t5");
    wait(f.home.path(), "hold logged", || {
        f.log().contains("pointer held: t2 has a draft")
    });
    assert!(f.prompts("t2").is_empty(), "pointer joined a draft");
    fs::write(&screen, "done\n────────\n❯ \n────────\n status\n").unwrap();
    wait(f.home.path(), "pointer after the box emptied", || {
        !f.prompts("t2").is_empty()
    });
}

#[test]
fn broker_mail_by_name_uses_the_live_local_headless_terminal_inbox() {
    let mut f = Fixture::new();
    let h = f.home.path().to_path_buf();
    let file = h.join("hc.json");
    let mut inventory: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    let rows = inventory["terminals"].as_array_mut().unwrap();
    rows[1]["name"] = json!("pi-draft");
    rows[1]["labels"]["vega.mode"] = json!("headless");
    rows[1]["status"] = json!({"app":"codex","state":"working"});
    rows[2]["name"] = json!("pi-draft"); // io/t9, on a different core
    rows[3]["name"] = json!("myself");
    let mut closed = rows[1].clone();
    closed["address"] = json!("t8");
    closed["state"] = json!("finished");
    rows.push(closed);
    write(&file, &inventory);
    f.start();
    let sent = f.post(&["send", "pi-draft", "brief by name"], "t5");
    assert!(sent.contains("sent: t2"), "{sent}");
    wait(&h, "pointer on the named headless worker", || {
        !f.prompts("t2").is_empty()
    });
    assert!(f.post(&["inbox"], "t2").contains("brief by name"));
    assert!(f.prompts("io/t9").is_empty());

    inventory["terminals"][0]["name"] = json!("pi-draft");
    write(&file, &inventory);
    for (name, code) in [
        ("pi-draft", "ambiguous_agent"),
        ("myself", "self_send"),
        ("no-such-worker", "pane_gone"),
    ] {
        let out = f
            .command(&["send", name, "must not arrive"], Some("t5"))
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1), "{out:?}");
        let text = String::from_utf8(out.stdout).unwrap();
        assert!(text.contains(code), "{text}");
    }
    assert!(!f.post(&["inbox"], "t2").contains("must not arrive"));
}

#[test]
fn inbox_only_ambiguous_hc_name_requires_an_explicit_terminal_id() {
    let f = Fixture::new();
    let file = f.home.path().join("hc.json");
    let mut terminals: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    // t2 and t5 share a name; t1 keeps its own.
    terminals["terminals"][1]["name"] = json!("shared-worker");
    terminals["terminals"][3]["name"] = json!("shared-worker");
    write(&file, &terminals);
    let send = |target: &str, body: &str| {
        f.command(&["send", target, body], Some("t1"))
            .env("VEGA_POST_INBOX_ONLY", "testhost")
            .env("VEGA_NATS_URL", "nats://127.0.0.1:9")
            .output()
            .unwrap()
    };
    let out = send("shared-worker", "ambiguous-body");
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("ambiguous_agent"), "{text}");
    assert!(text.contains("use an explicit terminal ID"), "{text}");
    assert!(!f.home.path().join("prompts").exists());
    let out = send("no-such-worker", "unknown-body");
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("pane_gone"), "{text}");
    assert!(!f.home.path().join("prompts").exists());

    for target in ["t2", "hc:t2"] {
        let body = format!("explicit-{target}");
        let before = f.prompts("t2").len();
        let out = send(target, &body);
        assert!(out.status.success(), "{out:?}");
        let prompts = f.prompts("t2");
        assert_eq!(prompts.len(), before + 1);
        assert!(prompts.last().unwrap()["text"]
            .as_str()
            .unwrap()
            .contains(&body));
    }
    assert!(f.prompts("t5").is_empty());
}

#[test]
fn theme_symbols_reach_hc_labels_without_restarting_the_relay() {
    let mut f = Fixture::new();
    let home = f.home.path().to_owned();
    let dir = home.join("config").join("vega");
    fs::create_dir_all(&dir).unwrap();
    let replace = |glyph: &str| {
        let next = dir.join("theme.next");
        fs::write(
            &next,
            format!("live_claude = false\n[symbols.hosts]\ntesthost = '{glyph}'\n"),
        )
        .unwrap();
        fs::rename(next, dir.join("theme.toml")).unwrap();
    };
    let observed = |glyph: &str| {
        wait(&home, "updated host glyph on t1", || {
            fs::read_to_string(home.join("labels"))
                .unwrap_or_default()
                .lines()
                .filter_map(|s| serde_json::from_str::<Value>(s).ok())
                .any(|v| v["pane"] == "t1" && v["labels"]["vega.host"] == glyph)
        });
    };
    replace("A");
    f.start();
    observed("A");
    // Match deploy's atomic replacement. There is no hc event, change to
    // mode or relay restart to force a new metadata publication.
    replace("◉");
    observed("◉");
    assert!(f.relay.as_mut().unwrap().0.try_wait().unwrap().is_none());
}

fn theme_fixture() -> Fixture {
    let f = Fixture::new();
    let home = f.home.path();
    fs::create_dir_all(home.join("config/vega")).unwrap();
    fs::write(
        home.join("config/vega/theme.toml"),
        "mode = \"light\"\nlive_claude = true\n",
    )
    .unwrap();
    fs::create_dir_all(home.join(".claude")).unwrap();
    write(
        &home.join(".claude/settings.json"),
        &json!({"theme":"dark","model":"keep"}),
    );
    // A recorded different mode makes the watcher emit a real theme event.
    write(
        &home.join("state/vega/theme.json"),
        &json!({"mode":"dark","source":"fixed","at":1}),
    );
    fs::write(
        home.join("hc-screen"),
        "answer\n────────\n❯ \n────────\n  status\n",
    )
    .unwrap();
    f
}

#[test]
fn theme_change_reaches_idle_hc_claude_through_guarded_send() {
    let mut f = theme_fixture();
    f.start();
    wait(f.home.path(), "hc theme command", || {
        f.prompts("t2")
            .iter()
            .any(|p| p["text"] == "/config theme=light")
    });
    let prompts = f.prompts("t2");
    let theme = prompts
        .iter()
        .find(|p| p["text"] == "/config theme=light")
        .unwrap();
    assert_eq!(
        theme["args"],
        json!(["send", "--if", "idle", "t2", "/config theme=light"])
    );
    // vegad may write the log line after the prompt lands: wait for it.
    wait(f.home.path(), "durable live request log", || {
        f.log().contains("durable live request for light")
    });
    let home = f.home.path();
    // The file adapter must finish its own key merge before live sends.
    // The fixture records the disk value observed at the start of each send.
    wait(home, "all live local panes saw the applied theme", || {
        ["t1", "t2", "t5"].iter().all(|pane| {
            fs::read_to_string(home.join(format!("merged-{pane}"))).is_ok_and(|s| s == "light")
        })
    });
    let current: Value =
        serde_json::from_slice(&fs::read(home.join(".claude/settings.json")).unwrap()).unwrap();
    assert_eq!(current["theme"], "light");
    assert_eq!(current["model"], "keep");
    assert!(current.get("hooks").is_none());
    let edits = current["edits"]
        .as_array()
        .expect("live sends must not restore an older copy over the other edits");
    assert_eq!(edits.len(), 3);
    for pane in ["t1", "t2", "t5"] {
        assert!(edits.iter().any(|entry| entry == pane));
    }
}

#[test]
fn live_theme_does_not_create_missing_claude_settings() {
    let mut f = theme_fixture();
    let settings = f.home.path().join(".claude").join("settings.json");
    fs::remove_file(&settings).unwrap();
    f.start();
    wait(f.home.path(), "live settings guard", || {
        f.log().contains("theme: live journal: missing")
    });
    assert!(!settings.exists());
    assert!(!f.home.path().join("prompts").exists());
}

#[test]
fn delivered_theme_timeout_is_not_retyped_after_fixture_relay_restart() {
    let mut f = theme_fixture();
    fs::write(f.home.path().join("theme-timeout-t2"), "").unwrap();
    let env = vega_theme_sync::Env::at(f.home.path());
    // Match Fixture::command's XDG paths rather than Env::at's defaults.
    let env = vega_theme_sync::Env {
        state: f.home.path().join("state"),
        config: f.home.path().join("config"),
        ..env
    };
    f.start();
    wait(f.home.path(), "persisted failed theme send", || {
        vega_theme_sync::live::Journal::load(&env)
            .ok()
            .and_then(|j| j.panes.get("t2").cloned())
            .is_some_and(|p| {
                !p.pending && p.error.as_deref().is_some_and(|e| e.contains("hc_timeout"))
            })
    });
    let settings = f.home.path().join(".claude/settings.json");
    let current: Value = serde_json::from_slice(&fs::read(&settings).unwrap()).unwrap();
    // t5 may run after the t2 timeout receipt is persisted.
    let edits = current["edits"]
        .as_array()
        .expect("an uncertain send must not roll back settings edits");
    for pane in ["t1", "t2"] {
        assert!(edits.iter().any(|entry| entry == pane));
    }
    assert!(current.get("hooks").is_none());
    // Stop only the test relay (the hc core and HOME are fakes).
    drop(f.relay.take());
    assert_eq!(f.prompts("t2").len(), 1);
    let before = f.prompts("t1").len();
    assert_eq!(before, 1);
    assert_eq!(
        vega_theme_sync::state::read(&env).unwrap().mode,
        vega_theme_sync::Mode::Light
    );
    f.start();
    // Startup reconciles the saved request; the uncertain receipt is terminal.
    assert_eq!(f.prompts("t2").len(), 1);
    assert_eq!(
        f.prompts("t1").len(),
        before,
        "successful receipt was replayed"
    );
    let journal = vega_theme_sync::live::Journal::load(&env).unwrap();
    assert_eq!(journal.panes["t2"].attempts, 1);
    assert!(!journal.panes["t2"].pending);
    assert!(journal.panes["t2"]
        .error
        .as_deref()
        .unwrap()
        .contains("maybe delivered"));
}

#[test]
fn inbox_only_unique_hc_name_resolves_to_its_terminal() {
    let f = Fixture::new();
    let file = f.home.path().join("hc.json");
    let mut terminals: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    terminals["terminals"][1]["name"] = json!("hc-worker");
    write(&file, &terminals);
    let out = f
        .command(&["send", "hc-worker", "hc-name-body"], Some("t5"))
        .env("VEGA_POST_INBOX_ONLY", "testhost")
        .env("VEGA_NATS_URL", "nats://127.0.0.1:9")
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let prompts = f.prompts("t2");
    assert_eq!(prompts.len(), 1);
    assert!(prompts[0]["text"]
        .as_str()
        .unwrap()
        .contains("hc-name-body"));
    let args = prompts[0]["args"].as_array().unwrap();
    assert_eq!(args[0], "send");
    assert_eq!(args[args.len() - 2], "t2");
    assert!(f.prompts("t5").is_empty());
}

#[test]
fn machine_qualified_mail_crosses_hosts_and_reads_the_remote_inbox() {
    let mut sender = Fixture::new();
    let mut receiver = Fixture::new_host("remote");
    receiver.url = sender.url.clone();
    let plans: Vec<Value> = [&sender, &receiver]
        .iter()
        .map(|f| {
            serde_json::from_slice(
                &fs::read(
                    f.home
                        .path()
                        .join("state/vega/identity-cutover/journal.json"),
                )
                .unwrap(),
            )
            .unwrap()
        })
        .collect();
    for f in [&sender, &receiver] {
        write(
            &f.home
                .path()
                .join("state/vega/identity-cutover/approved.json"),
            &json!({"schema":2,"hosts":plans,"grants":{}}),
        );
    }
    sender.start();
    receiver.start();
    let before = sender.prompts("t2").len();
    sender.post(&["send", "hc:remote/t2", "cross-host convention"], "t1");
    wait(receiver.home.path(), "remote idle pointer", || {
        !receiver.prompts("t2").is_empty()
    });
    assert_eq!(sender.prompts("t2").len(), before);
    assert!(receiver
        .post(&["inbox"], "t2")
        .contains("cross-host convention"));
    // puck is inbox-only: it never beats, yet its hc terminals are addressable.
    let out = sender
        .command(
            &["send", "puck/t2", "to the inbox-only machine"],
            Some("t1"),
        )
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    // The fixture has no puck inbox stream, so delivery stops there, after
    // the machine check passed.
    assert!(!text.contains("machine_host"), "{text}");
    assert!(text.contains("no_inbox"), "{text}");
    for args in [
        vec!["send", "unknown/t2", "must not send"],
        vec![
            "send",
            "unknown/t2",
            "--from-tool",
            "vega-test",
            "must not send",
        ],
        vec!["send", "remote/t2", "--host", "testhost", "must not send"],
    ] {
        let out = sender.command(&args, Some("t1")).output().unwrap();
        assert!(!out.status.success());
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(text.contains("machine_host"), "{text}");
    }
    assert!(!receiver.post(&["inbox"], "t2").contains("must not send"));
    assert!(!sender.post(&["inbox"], "t2").contains("must not send"));
    sender.relay.take();
    receiver.relay.take();
    runtime().block_on(async {
        let c = async_nats::connect(&sender.url).await.unwrap();
        async_nats::jetstream::new(c)
            .delete_key_value(vega_registry::BUCKET)
            .await
            .unwrap();
    });
    let out = sender
        .command(&["send", "remote/t2", "unavailable registry"], Some("t1"))
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("registry_unavailable"));
    assert!(!receiver
        .post(&["inbox"], "t2")
        .contains("unavailable registry"));
}

#[test]
fn rpc_inventory_attributes_project_from_foreground_cwd() {
    let mut f = Fixture::new();
    let repo = f.home.path().join("rally-coach");
    fs::create_dir(&repo).unwrap();
    for args in [
        vec!["init", "-q"],
        vec![
            "remote",
            "add",
            "origin",
            "https://github.com/team/rally-coach.git",
        ],
    ] {
        assert!(Command::new("git")
            .current_dir(&repo)
            .args(args)
            .status()
            .unwrap()
            .success());
    }
    let file = f.home.path().join("hc.json");
    let mut terminals: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    terminals["terminals"][1]["foreground"] =
        json!({"argv":["claude"],"cwd":repo,"name":"claude","pid":std::process::id()});
    terminals["terminals"][1]["labels"] = json!({"vega.project":"vega"});
    write(&file, &terminals);
    // CLI ls deliberately drops foreground/labels and flattens status; only
    // RPC discovery can publish this agent in its active project.
    f.start();
    wait(f.home.path(), "foreground project in registry", || {
        runtime().block_on(async {
            let c = async_nats::connect(&f.url).await.unwrap();
            let kv = vega_registry::bucket(&c).await.unwrap();
            let view = vega_registry::read(&c, &kv).await.unwrap();
            view.entries
                .get(&vega_registry::agent_key("testhost", "hc:t2"))
                .is_some_and(|a| {
                    a["project"] == "github.com/team/rally-coach" && a["kind"] == "claude"
                })
        })
    });
}

#[test]
fn qualified_send_checks_hc_when_registry_has_not_seen_new_terminal() {
    let sender = Fixture::new();
    let mut receiver = Fixture::new_host("remote");
    receiver.url = sender.url.clone();
    // A fresh host with no agent entry reproduces the post-spawn race. There
    // is deliberately no lineage record: any qualified send must work.
    runtime().block_on(async {
        let c = async_nats::connect(&sender.url).await.unwrap();
        async_nats::jetstream::new(c.clone())
            .create_stream(async_nats::jetstream::stream::Config {
                name: "VEGA_INBOX_remote".into(),
                subjects: vec!["vega.inbox.remote.>".into()],
                ..Default::default()
            })
            .await
            .unwrap();
        let kv = vega_registry::bucket(&c).await.unwrap();
        let at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        kv.put(
            vega_registry::beat_key("remote"),
            json!({"schema":2,"at":at}).to_string().into(),
        )
        .await
        .unwrap();
    });
    let source: Value =
        serde_json::from_slice(&fs::read(sender.home.path().join("hc.json")).unwrap()).unwrap();
    let mut terminal = source["terminals"][1].clone();
    terminal["address"] = json!("remote/t2");
    // The fake result and recorded params use the pinned hc 0.1.19 schema,
    // in addition to the production RPC boundary's validation.
    vega_herdr::hc::validate_result("terminal.get", &terminal).unwrap();
    write(
        &sender.home.path().join("remote-hc.json"),
        &json!({"terminals":[terminal]}),
    );
    sender.post(&["send", "remote/t2", "first send after spawn"], "t1");
    assert!(receiver
        .post(&["inbox"], "t2")
        .contains("first send after spawn"));
    let lookups = || fs::read_to_string(sender.home.path().join("remote-lookups")).unwrap();
    for line in lookups().lines() {
        let request: Value = serde_json::from_str(line).unwrap();
        assert_eq!(request["method"], "terminal.get");
        assert_eq!(request["params"]["terminal"], "remote/t2");
        // hc::rpc validates these params against the pinned schema before invoking the fake.
    }
    for inventory in [
        {
            terminal["state"] = json!("finished");
            vega_herdr::hc::validate_result("terminal.get", &terminal).unwrap();
            json!({"terminals":[terminal]})
        },
        json!({"terminals":[]}),
        json!({"terminals":[],"unavailable":true}),
    ] {
        write(&sender.home.path().join("remote-hc.json"), &inventory);
        let out = sender
            .command(&["send", "remote/t2", "must remain gone"], Some("t1"))
            .output()
            .unwrap();
        assert!(!out.status.success(), "{out:?}");
        assert!(
            String::from_utf8_lossy(&out.stdout).contains("pane_gone"),
            "{out:?}"
        );
    }
    let before = lookups();
    for args in [
        vec!["send", "unknown/t2", "unknown host"],
        vec!["send", "remote/t2", "--host", "testhost", "wrong host"],
    ] {
        let out = sender.command(&args, Some("t1")).output().unwrap();
        assert!(!out.status.success());
        assert!(String::from_utf8_lossy(&out.stdout).contains("machine_host"));
    }
    let out = sender
        .command(
            &["send", "w1:p9", "--host", "remote", "legacy pane ID"],
            Some("t1"),
        )
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert_eq!(
        lookups(),
        before,
        "a rejected legacy pane ID must never be checked through hc"
    );
    assert!(!receiver.post(&["inbox"], "t2").contains("must remain gone"));
}

#[test]
fn pause_holds_mail_across_restart_and_resume_coalesces_each_terminal() {
    let mut f = Fixture::new();
    f.start();
    for recipient in ["t2", "t5"] {
        let paused = f.post(&["pause", "30m", "--pane", recipient], "t1");
        assert!(paused.contains("paused until"), "{paused}");
        assert!(f
            .post(&["status"], recipient)
            .contains("pause: paused until"));
        let sent = f.post(&["send", recipient, "held-first"], "t1");
        assert!(sent.contains("paused until"), "{sent}");
        wait(f.home.path(), "held mail observed", || {
            f.log().contains(&format!("-> {recipient}"))
        });
        assert!(f.prompts(recipient).is_empty());
    }
    // Kill only our fixture's relay. The new process loads the persisted deadlines.
    drop(f.relay.take());
    f.start();
    for recipient in ["t2", "t5"] {
        f.post(&["send", recipient, "held-second"], "t1");
        wait(f.home.path(), "new relay holds mail", || {
            f.log().contains(&format!("-> {recipient}"))
        });
        assert!(f.prompts(recipient).is_empty());
        let resumed = f.post(&["resume", "--pane", recipient], "t1");
        assert!(resumed.contains("resumed"));
        wait(f.home.path(), "one resumed summary", || {
            f.prompts(recipient).len() == 1
        });
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(f.prompts(recipient).len(), 1);
        let inbox = f.post(&["inbox"], recipient);
        assert!(
            inbox.contains("held-first") && inbox.contains("held-second"),
            "{inbox}"
        );
        f.post(&["resume"], recipient); // repeated resume is a successful no-op
    }
}

#[test]
fn pause_expires_and_urgent_and_parent_mail_break_through_without_cancelling_it() {
    let mut f = Fixture::new();
    // Establish a remote parent too: this must agree with inbox's from_parent mark.
    let parents = f.home.path().join("state/vega/parents");
    fs::create_dir_all(&parents).unwrap();
    write(
        &parents.join("local_hc-7432"),
        &json!({"name":"t2","parent":"t1","host":"testhost"}),
    );
    f.start();
    f.post(&["pause", "30m"], "t2");
    for (sender, args) in [
        ("t5", vec!["send", "--now", "t2", "urgent-pause"]),
        ("t5", vec!["send", "t2", "stop"]),
        ("t1", vec!["send", "t2", "parent-pause"]),
    ] {
        let before = f.prompts("t2").len();
        f.post(&args, sender);
        wait(f.home.path(), "breakthrough", || {
            f.prompts("t2").len() == before + 1
        });
        assert!(f.post(&["status"], "t2").contains("pause: paused until"));
        let inbox = f.post(&["inbox"], "t2");
        assert!(inbox.contains(args.last().unwrap()), "{inbox}");
    }
    // An ordinary peer remains held after all the breakthroughs.
    f.post(&["send", "t2", "after-breakthrough"], "t5");
    wait(f.home.path(), "held peer", || {
        f.log().contains("paused by pane owner or agent")
    });
    assert_eq!(f.prompts("t2").len(), 3);
    f.post(&["pause", "2s"], "t2");
    wait(f.home.path(), "automatic expiry", || {
        f.prompts("t2").len() == 4
    });
    assert!(f.post(&["status"], "t2").contains("pointers enabled"));
    assert!(f.post(&["inbox"], "t2").contains("after-breakthrough"));
}

#[test]
fn paused_remote_sender_visibility_limits_and_unread_pointer_summary() {
    let mut f = Fixture::new();
    f.start();
    f.post(&["send", "t2", "older-unread"], "t1");
    wait(f.home.path(), "old pointer", || f.prompts("t2").len() == 1);
    f.post(&["pause", "30m"], "t2");
    let sent = f
        .command(
            &["send", "--host", "testhost", "t2", "remote-held"],
            Some("t1"),
        )
        .env("VEGA_POST_HOST", "remotehost")
        .output()
        .unwrap();
    assert!(
        sent.status.success(),
        "{}",
        String::from_utf8_lossy(&sent.stdout)
    );
    assert!(String::from_utf8_lossy(&sent.stdout).contains("paused until"));
    wait(f.home.path(), "remote paused arrival", || {
        f.log().contains("paused by pane owner or agent")
    });
    for invalid in ["3h", "0m", "18446744073709551615h"] {
        let out = f.command(&["pause", invalid], Some("t2")).output().unwrap();
        assert_eq!(out.status.code(), Some(2));
        assert!(String::from_utf8_lossy(&out.stdout).contains("2h"));
    }
    f.post(&["resume"], "t2");
    wait(f.home.path(), "summary despite unread old pointer", || {
        f.prompts("t2").len() == 2
    });
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(f.prompts("t2").len(), 2);
    let inbox = f.post(&["inbox"], "t2");
    assert!(inbox.contains("older-unread") && inbox.contains("remote-held"));
}

#[test]
fn paused_restart_recovers_stored_parent_and_urgent_mail() {
    let mut f = Fixture::new();
    f.start();
    f.post(&["pause", "30m"], "t2");
    drop(f.relay.take());
    f.post(&["send", "--now", "t2", "urgent-while-down"], "t5");
    f.start();
    wait(f.home.path(), "stored urgent breaks pause", || {
        f.prompts("t2").len() == 1
    });
    assert!(f.post(&["inbox"], "t2").contains("urgent-while-down"));
    drop(f.relay.take());
    let parents = f.home.path().join("state/vega/parents");
    fs::create_dir_all(&parents).unwrap();
    write(
        &parents.join("local_hc-7432"),
        &json!({"name":"t2","parent":"t1","host":"remotehost"}),
    );
    let sent = f
        .command(
            &["send", "--host", "testhost", "t2", "parent-while-down"],
            Some("t1"),
        )
        .env("VEGA_POST_HOST", "remotehost")
        .output()
        .unwrap();
    assert!(
        sent.status.success(),
        "{}",
        String::from_utf8_lossy(&sent.stdout)
    );
    f.start();
    wait(f.home.path(), "stored parent breaks pause", || {
        f.prompts("t2").len() == 2
    });
    let inbox = f.post(&["inbox"], "t2");
    assert!(
        inbox.contains("parent-while-down") && inbox.contains("from_parent: yes"),
        "{inbox}"
    );
}

#[test]
fn inbox_only_hosts_refuse_pause_without_saving_a_deadline() {
    let f = Fixture::new();
    for args in [
        vec!["pause", "30m", "--pane", "t2"],
        vec!["resume", "--pane", "t2"],
    ] {
        let output = f
            .command(&args, None)
            .env("VEGA_POST_INBOX_ONLY", "testhost")
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(1));
        let text = String::from_utf8_lossy(&output.stdout);
        assert!(
            text.contains("unsupported_role") && text.contains("broker-backed"),
            "{text}"
        );
    }
    assert!(!f.home.path().join("state/vega/post-pauses").exists());
}

#[test]
fn service_hosts_follow_the_private_beats_after_reconciliation() {
    let mut f = Fixture::new();
    let config = f.home.path().join("config/vega");
    fs::create_dir_all(&config).unwrap();
    fs::write(config.join("inbox-only"), "corp\n").unwrap();
    let put = |url: &str, host: &str| {
        runtime().block_on(async {
            let client = async_nats::connect(url).await.unwrap();
            let kv = vega_registry::bucket(&client).await.unwrap();
            // An offline member retains its beat.
            kv.put(
                vega_registry::beat_key(host),
                json!({"schema": 2, "at": 1}).to_string().into(),
            )
            .await
            .unwrap();
        });
    };
    for host in ["corp", "puck", "rhea"] {
        put(&f.url, host);
    }
    f.start();
    let path = f.home.path().join("state/vega/service-hosts.json");
    let includes = |expected: Value| {
        wait(f.home.path(), "private service hosts", || {
            fs::read(&path)
                .ok()
                .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
                .is_some_and(|v| v["private"] == expected)
        });
    };
    includes(json!(["rhea", "testhost"]));
    put(&f.url, "triton");
    includes(json!(["rhea", "testhost", "triton"]));
    fs::write(config.join("inbox-only"), "corp\nrhea\n").unwrap();
    includes(json!(["testhost", "triton"]));
}
