#![cfg(all(unix, not(feature = "client-only")))]
//! Actual CLI/startup path against a local broker and isolated owner state.
use serde_json::{json, Value};
use std::fs;
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Child, Command, Output, Stdio};
use std::time::Duration;

// These bounds detect hangs, not performance regressions. Fresh executables,
// broker startup and daemon scheduling can all take seconds on a busy host.
const TEST_TIMEOUT: Duration = Duration::from_secs(120);

async fn connect_broker(url: &str) -> async_nats::Client {
    tokio::time::timeout(TEST_TIMEOUT, async {
        loop {
            match async_nats::connect(url).await {
                Ok(client) => return client,
                Err(_) => tokio::time::sleep(Duration::from_millis(50)).await,
            }
        }
    })
    .await
    .expect("broker did not become ready within test timeout")
}

struct Server(Child, Option<std::path::PathBuf>);
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
        if let Some(path) = &self.1 {
            // wait() reaps the daemon, not a child forked immediately before
            // kill(). The next phase owns the state only after this lock is free.
            if let Ok(lock) = fs::File::options().read(true).write(true).open(path) {
                wait_for(|| match lock.try_lock() {
                    Ok(()) => true,
                    Err(fs::TryLockError::WouldBlock) => false,
                    Err(fs::TryLockError::Error(error)) => panic!("relay lock: {error}"),
                });
            }
        }
    }
}
/// A core without terminals as `<home>/bin/hc`: it answers `terminal.list`
/// with an empty inventory, fails every other call, and logs each method to
/// the invoking command's `$HC_SESSION.calls`. Never a real core.
fn fake_hc(home: &Path) {
    const HC: &str = r#"
import json, os, sys
request = json.loads(sys.stdin.readline())
with open(os.environ['HC_SESSION'] + '.calls', 'a') as f: f.write(request['method'] + '\n')
if request['method'] != 'terminal.list': sys.exit(1)
print(json.dumps({'jsonrpc':'2.0','id':request['id'],'result':{'terminals':[],'hidden_finished':0,'machines':[]}}), flush=True)
"#;
    let py = isolated_command("python3", home)
        .args(["-c", "import sys; print(sys.executable)"])
        .output()
        .unwrap();
    let py = String::from_utf8(py.stdout).unwrap();
    let hc = home.join("bin").join("hc");
    fs::write(&hc, format!("#!{}{HC}", py.trim())).unwrap();
    fs::set_permissions(&hc, fs::Permissions::from_mode(0o755)).unwrap();
}
fn post(home: &Path, url: &str, args: &[&str]) -> Output {
    post_as(home, url, "a", args)
}
fn post_as(home: &Path, url: &str, host: &str, args: &[&str]) -> Output {
    vega_herdr::output_within(&mut post_command(home, url, host, args), TEST_TIMEOUT)
        .unwrap()
        .expect("command timed out")
}
fn isolated_command(program: impl AsRef<std::ffi::OsStr>, home: &Path) -> Command {
    static NEXT_SESSION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let session = NEXT_SESSION.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let mut cmd = Command::new(program);
    cmd.env_clear()
        .env("HOME", home)
        .env("HC_SESSION", home.join(format!("scratch-hc-{session}")))
        .env("XDG_STATE_HOME", home.join("state"))
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("XDG_CACHE_HOME", home.join("cache"))
        .env("XDG_RUNTIME_DIR", home.join("run"))
        .env(
            "PATH",
            format!(
                "{}:{}",
                home.join("bin").display(),
                std::env::var("PATH").unwrap()
            ),
        )
        .current_dir(home);
    cmd
}
fn post_command(home: &Path, url: &str, host: &str, args: &[&str]) -> Command {
    let mut cmd = isolated_command(env!("CARGO_BIN_EXE_vega-post"), home);
    cmd.args(args)
        .env("VEGA_TEST_NATIVE_HOST", "fixture")
        .env("VEGA_POST_HOST", host)
        .env("VEGA_NATS_URL", url)
        // vegad's cadences (identity retry, registry refresh) at 1/20.
        .env("VEGA_POST_TEST_SPEEDUP", "20");
    cmd
}
#[track_caller]
fn wait_for(mut ready: impl FnMut() -> bool) {
    let until = std::time::Instant::now() + TEST_TIMEOUT;
    while !ready() {
        assert!(
            std::time::Instant::now() < until,
            "timed out waiting for daemon state"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}
fn quiesced(home: &Path, url: &str, host: &str, reason: &str) -> Server {
    quiesced_command(home, url, host, reason, &["relay", "--once"])
}
fn quiesced_command(home: &Path, url: &str, host: &str, reason: &str, args: &[&str]) -> Server {
    let logfile = home.join("quiesced.log");
    let mut cmd = post_command(home, url, host, args);
    cmd.stdout(fs::File::create(&logfile).unwrap())
        .stderr(Stdio::null());
    let session = cmd
        .get_envs()
        .find(|(key, _)| *key == "HC_SESSION")
        .unwrap()
        .1
        .unwrap()
        .to_owned();
    let calls = std::path::PathBuf::from(format!("{}.calls", session.to_string_lossy()));
    let mut child = Server(
        cmd.spawn().unwrap(),
        Some(home.join(format!("state/vega/post-relay-{host}.lock"))),
    );
    wait_for(|| {
        fs::read_to_string(&logfile)
            .unwrap_or_default()
            .contains(reason)
            && fs::read_to_string(home.join(format!("state/vega/post-relay-{host}.broker")))
                .unwrap_or_default()
                .contains("identity quiesced")
    });
    assert!(
        child.0.try_wait().unwrap().is_none(),
        "cutover failure must stay alive"
    );
    // Check the actual shared state API under the child's isolated HOME,
    // without mutating the test runner's process-global environment.
    success(
        isolated_command(std::env::current_exe().unwrap(), home)
            .args(["--exact", "quiesced_state_probe", "--nocapture"])
            .env("VEGA_POST_HOST", host)
            .env("VEGA_IDENTITY_STATE_PROBE", "1")
            .output()
            .unwrap(),
    );
    let status = post_as(home, url, host, &["relay", "status"]);
    assert!(!String::from_utf8_lossy(&status.stdout).contains("off:"));
    success(status);
    if !args.contains(&"--once") {
        // The API is available during identity approval, but demand must not
        // open the read-model source gate or start the shared mux inventory.
        let mut api = vega_api::Client::connect_until(
            &home.join("run/vega/vegad.sock"),
            std::time::Instant::now() + TEST_TIMEOUT,
        )
        .unwrap();
        assert_eq!(api.hello().host.as_deref(), Some(host));
        api.call("health", json!({})).unwrap();
        api.call("ui.want", json!({"client":"status", "ttl_s":120}))
            .unwrap();
        assert!(api.call("inventory.get", json!({})).is_err());
        assert!(api.call("attention.get", json!({})).is_err());
    }
    // Audit this startup only. A fake hc launched by an earlier approved
    // daemon may finish after that daemon was killed; it owns another log.
    let new = fs::read_to_string(calls).unwrap_or_default();
    assert!(
        new.lines()
            .all(|l| ["terminal.list", "doc.get"].contains(&l)),
        "quiesced daemon started project work: {new}"
    );
    child
}

#[test]
fn quiesced_state_probe() {
    if std::env::var_os("VEGA_IDENTITY_STATE_PROBE").is_some() {
        assert!(vega_herdr::state::relay_running());
        assert!(!vega_herdr::state::relay_local());
    }
}

fn success(out: Output) {
    assert!(
        out.status.success(),
        "{} {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}
#[test]
fn startup_requires_approval_migrates_restarts_and_rollback_blocks_forward_start() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().canonicalize().unwrap();
    let home = home.as_path();
    fs::create_dir_all(home.join("bin")).unwrap();
    fake_hc(home);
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
    let _server = Server(
        isolated_command("nats-server", home)
            .arg("-c")
            .arg(conf)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
        None,
    );
    let url = format!("nats://127.0.0.1:{port}");
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let (c, kv) = rt.block_on(async {
        let c = connect_broker(&url).await;
        let kv = async_nats::jetstream::new(c.clone())
            .create_key_value(async_nats::jetstream::kv::Config {
                bucket: vega_registry::BUCKET.into(),
                history: 1,
                ..Default::default()
            })
            .await
            .unwrap();
        (c, kv)
    });
    drop(quiesced(home, &url, "a", "identity_cutover"));
    let repo = home.join("repo");
    fs::create_dir_all(&repo).unwrap();
    assert!(isolated_command("git", home)
        .arg("init")
        .arg("-q")
        .arg(&repo)
        .status()
        .unwrap()
        .success());
    assert!(isolated_command("git", home)
        .arg("-C")
        .arg(&repo)
        .args(["remote", "add", "origin", "git@github.com:team/repo.git"])
        .status()
        .unwrap()
        .success());
    let m = json!({"old_key":"~/repo/.git","project":"github.com/team/repo","location":{"common_dir":repo.join(".git"),"checkout":repo}});
    fs::write(home.join("mappings.json"), json!([m]).to_string()).unwrap();
    let state = home.join("state/vega");
    fs::create_dir_all(state.join("uac")).unwrap();
    let legacy = state.join("uac/local_~_repo_.git");
    let original=json!({"project":"~/repo/.git","pane":"p1","host":"a","at":7,"tracker":"task","folder_name":"repo"}).to_string();
    fs::write(&legacy, &original).unwrap();
    let old = json!({"project":"~/repo/.git","pane":"p1","host":"a","at":3,"folder_name":"repo","origin_name":"historic","aliases":["registry-only"]});
    // A second owner's pending legacy pin holds ordinary reconciliation on
    // the first owner after its local migration has completed.
    let b = home.join("b");
    fs::create_dir_all(b.join("bin")).unwrap();
    fs::copy(home.join("bin/hc"), b.join("bin/hc")).unwrap();
    fs::copy(home.join("mappings.json"), b.join("mappings.json")).unwrap();
    let old_pin = json!({"project":"~/repo/.git","seat":"s","lane":"l","tier":"t","model":null,"at":3,"expires":1});
    rt.block_on(async {
        kv.put("a.uac.old", old.to_string().into()).await.unwrap();
        kv.put("b.lanista.old", old_pin.to_string().into())
            .await
            .unwrap();
    });
    // Cover every local record kind, then generate the file consumed by the
    // real preview CLI. Distinct keys per payload source are covered below in
    // the collector unit fixture; this fixture also exercises pure plan checks.
    for (path, value) in [
        ("uac-status/local_~_repo_.git", json!(1792573200_i64)),
        (
            "badges/__repo_.git.json",
            json!({"project":"~/repo/.git","at":8}),
        ),
        (
            "notes/5000.json",
            json!({"id":5000,"host":"a","project":"~/repo/.git","cause":"test","title":"test","body":"body","resolved":null}),
        ),
        ("notes/seen.json", json!({"read":{"a":4000},"cleared":{}})),
        (
            "hygiene.json",
            json!({"daily":{"~/repo/.git":{"at":8}},"waiting":{}}),
        ),
        (
            "pagerduty/state.json",
            json!({"version":1,"incidents":{"I":{"delivered":{"to":{"Board":{"project":"~/repo/.git"}}}}}}),
        ),
        (
            "bd/projects/__repo_.git.json",
            json!({"key":"~/repo/.git","dir":repo,"database":"TEST","remote":"http://remote/TEST","bd":"/bin/bd","data":repo.join(".beads/dolt"),"since":1,"resumed":2}),
        ),
        (
            "bd/state/__repo_.git.json",
            serde_json::to_value(vega_bd_sync::store::State::default()).unwrap(),
        ),
        (
            "bd/git/__repo_.git.json",
            serde_json::to_value(vega_bd_sync::git::GitState::default()).unwrap(),
        ),
    ] {
        let path = state.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, value.to_string()).unwrap();
    }
    fs::create_dir_all(state.join("lanes")).unwrap();
    fs::write(
        state.join("lanes/local_~_repo_.git"),
        "{\"actor\":\"a/fix\",\"since\":3,\"pane\":\"p1\"}\n",
    )
    .unwrap();
    let source_bytes = fs::read(&legacy).unwrap();
    success(post(
        home,
        &url,
        &["identity", "mappings", "--output", "mappings.json"],
    ));
    let generated: Value =
        serde_json::from_slice(&fs::read(home.join("mappings.json")).unwrap()).unwrap();
    assert_eq!(generated, json!([m]));
    assert_eq!(fs::read(&legacy).unwrap(), source_bytes);
    // Failure reports all unresolved paths and keeps an existing export intact.
    let bad_note = state.join("notes/5001.json");
    fs::write(&bad_note, json!({"project":"~/missing/.git"}).to_string()).unwrap();
    for args in [
        vec!["remote", "rename", "origin", "upstream"],
        vec![
            "remote",
            "add",
            "other",
            "https://github.com/team/other.git",
        ],
    ] {
        assert!(isolated_command("git", home)
            .arg("-C")
            .arg(&repo)
            .args(args)
            .status()
            .unwrap()
            .success());
    }
    let failed = post(
        home,
        &url,
        &["identity", "mappings", "--output", "mappings.json"],
    );
    assert_eq!(failed.status.code(), Some(1));
    let error = String::from_utf8(failed.stdout).unwrap();
    assert!(error.contains("error{code,message,hint}") && error.contains("~/missing/.git"));
    assert!(
        error.contains("~/repo/.git")
            && error.contains("project_remote_ambiguous")
            && error.contains("vega.projectRemote")
    );
    assert!(isolated_command("git", home)
        .arg("-C")
        .arg(&repo)
        .args(["config", "vega.projectRemote", "upstream"])
        .status()
        .unwrap()
        .success());
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(home.join("mappings.json")).unwrap()).unwrap(),
        generated
    );
    fs::remove_file(bad_note).unwrap();
    success(post(
        home,
        &url,
        &[
            "identity",
            "preview",
            "--mappings",
            "mappings.json",
            "--output",
            "a.json",
        ],
    ));
    assert_eq!(fs::read_to_string(&legacy).unwrap(), original);
    assert!(!state.join("identity-cutover/journal.json").exists());
    success(post_as(
        &b,
        &url,
        "b",
        &[
            "identity",
            "preview",
            "--mappings",
            "mappings.json",
            "--output",
            "b.json",
        ],
    ));
    fs::write(home.join("grants.json"), "{}").unwrap();
    success(post(
        home,
        &url,
        &[
            "identity",
            "audit",
            "--plan",
            "a.json",
            "--plan",
            b.join("b.json").to_str().unwrap(),
            "--host",
            "a",
            "--host",
            "b",
            "--grants",
            "grants.json",
            "--output",
            "approved.json",
        ],
    ));
    fs::create_dir_all(state.join("identity-cutover")).unwrap();
    // A running, quiesced daemon retries when the audited bundle arrives.
    let mut waiting = quiesced_command(home, &url, "a", "identity_cutover", &["relay"]);
    fs::copy(
        home.join("approved.json"),
        state.join("identity-cutover/approved.json"),
    )
    .unwrap();
    let marker = state.join("identity-cutover/complete.json");
    wait_for(|| marker.exists());
    wait_for(|| {
        fs::read_to_string(home.join("quiesced.log"))
            .unwrap()
            .contains("heartbeat only")
    });
    // Make A's one-shot startup beat stale without sleeping for FRESH. A
    // continuing guard block must refresh it on the normal 15-second cadence
    // (sped up here), rather than the 120-second failure backoff that exceeds
    // FRESH (90 s) and that VEGA_POST_TEST_SPEEDUP leaves alone.
    rt.block_on(async {
        kv.put("a.beat", json!({"schema":2,"at":1}).to_string().into())
            .await
            .unwrap();
    });
    wait_for(|| {
        rt.block_on(async {
            vega_registry::get_one(&c, "a.beat")
                .await
                .unwrap()
                .is_some_and(|v| v["schema"] == 2 && v["at"].as_i64().unwrap() > 1)
        })
    });
    assert!(waiting.0.try_wait().unwrap().is_none());
    rt.block_on(async {
        assert_eq!(
            vega_registry::get_one(&c, "b.lanista.old").await.unwrap(),
            Some(old_pin)
        );
    });
    let b_cutover = b.join("state/vega/identity-cutover");
    fs::create_dir_all(&b_cutover).unwrap();
    fs::copy(home.join("approved.json"), b_cutover.join("approved.json")).unwrap();
    success(post_as(&b, &url, "b", &["relay", "--once"]));
    success(post(home, &url, &["identity", "verify"]));
    wait_for(|| {
        fs::read_to_string(home.join("quiesced.log"))
            .unwrap()
            .contains("registry: in sync")
    });
    drop(waiting);
    let recovery_log = fs::read_to_string(home.join("quiesced.log")).unwrap();
    assert_eq!(recovery_log.matches("identity: quiesced").count(), 1);
    assert!(recovery_log.contains("leaving quiesced startup"));
    let journal = fs::read(state.join("identity-cutover/journal.json")).unwrap();
    assert!(!legacy.exists());
    let v2 = state.join(format!(
        "uac/v2/{}.json",
        vega_herdr::project::encode_component("github.com/team/repo")
    ));
    let claim: Value = serde_json::from_slice(&fs::read(&v2).unwrap()).unwrap();
    assert_eq!(claim["tracker"], "task");
    assert_eq!(claim["at"], 3);
    assert!(claim["aliases"]
        .as_array()
        .unwrap()
        .contains(&json!("registry-only")));
    let plan: Value = serde_json::from_slice(&fs::read(home.join("a.json")).unwrap()).unwrap();
    let uac_key = vega_registry::uac_key("a", "github.com/team/repo");
    let expected = plan["registry"]["projection"][&uac_key].clone();
    rt.block_on(async {
        assert!(kv.get("a.uac.old").await.unwrap().is_none());
        let published =
            vega_registry::get_one(&c, &vega_registry::uac_key("a", "github.com/team/repo"))
                .await
                .unwrap()
                .unwrap();
        assert_eq!(published, vega_registry::uac_entry("a", &claim).unwrap());
        assert_eq!(published, expected);
    });
    // Real io-win beat shape: a native v2 publisher enrolled after flag day,
    // absent from the frozen plans. Both rejoin and ordinary reconcile pass.
    let fresh = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    rt.block_on(async {
        kv.put(
            "io-win.beat",
            json!({"schema":2,"at":fresh}).to_string().into(),
        )
        .await
        .unwrap();
        kv.delete("a.orchestration").await.unwrap();
    });
    success(post(home, &url, &["relay", "--once"]));
    success(post(home, &url, &["identity", "verify"]));

    // The recurring guard responds to protocol changes after successful startup.
    let log = home.join("post-cutover.log");
    let running = Server(
        post_command(home, &url, "a", &["relay"])
            .stdout(fs::File::create(&log).unwrap())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
        Some(state.join("post-relay-a.lock")),
    );
    wait_for(|| {
        fs::read_to_string(&log)
            .unwrap()
            .contains("registry: in sync")
    });
    rt.block_on(async {
        kv.put(
            "io-win.beat",
            json!({"schema":1,"at":fresh}).to_string().into(),
        )
        .await
        .unwrap();
    });
    wait_for(|| fs::read_to_string(&log).unwrap().contains("heartbeat only"));
    rt.block_on(async {
        kv.put(
            "io-win.beat",
            json!({"schema":2,"at":fresh}).to_string().into(),
        )
        .await
        .unwrap();
    });
    wait_for(|| {
        fs::read_to_string(&log)
            .unwrap()
            .matches("registry: in sync")
            .count()
            >= 2
    });
    drop(running);

    // Without completion, even this v2 peer must be in the migration inventory.
    fs::remove_file(&marker).unwrap();
    drop(quiesced(home, &url, "a", "unplanned live host: io-win"));
    assert!(!marker.exists());
    assert!(!post(home, &url, &["identity", "verify"]).status.success());
    fs::write(&marker, json!({"schema":2,"host":"a"}).to_string()).unwrap();
    rt.block_on(async {
        kv.delete("io-win.beat").await.unwrap();
    });

    // Even a completed offline host cannot rejoin an online mixed protocol.
    rt.block_on(async {
        kv.put("old.beat",json!({"at":std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs()}).to_string().into()).await.unwrap();
    });
    drop(quiesced(home, &url, "a", "mixed version"));
    rt.block_on(async {
        kv.delete("old.beat").await.unwrap();
    });
    // Even byte-identical planned legacy values may not reappear after completion.
    rt.block_on(async {
        kv.put("a.uac.old", old.to_string().into()).await.unwrap();
    });
    drop(quiesced(
        home,
        &url,
        "a",
        "legacy project key active after completion",
    ));
    rt.block_on(async {
        kv.delete("a.uac.old").await.unwrap();
    });
    // Simulate interruption immediately before completion marker persistence.
    fs::remove_file(&marker).unwrap();
    let _ = post(home, &url, &["relay", "--once"]);
    assert!(marker.exists());
    assert_eq!(
        fs::read(state.join("identity-cutover/journal.json")).unwrap(),
        journal
    );
    // relay --once performs its ordinary registry reconcile as well as startup.
    rt.block_on(async {
        assert_eq!(
            vega_registry::get_one(&c, &uac_key).await.unwrap(),
            Some(expected)
        );
    });
    // The exported ACL alone is insufficient: this deliberately overprivileged
    // broker allows STREAM.INFO. Live inbox startup must fail without a marker.
    let reader = home.join("reader");
    fs::create_dir_all(reader.join("bin")).unwrap();
    fs::copy(home.join("bin/hc"), reader.join("bin/hc")).unwrap();
    let cutover = reader.join("state/vega/identity-cutover");
    fs::create_dir_all(&cutover).unwrap();
    fs::create_dir_all(reader.join("config/vega")).unwrap();
    fs::write(reader.join("config/vega/inbox-only"), "reader\n").unwrap();
    let mut approved: Value =
        serde_json::from_slice(&fs::read(home.join("approved.json")).unwrap()).unwrap();
    // Inbox-only restricts registry writes, but real inbox hosts have local
    // claims and badges too. Exercise their actual startup and rollback path.
    let mappings: Vec<vega_herdr::cutover::Mapping> =
        serde_json::from_value(approved["hosts"][0]["mappings"].clone()).unwrap();
    let reader_original = vega_herdr::cutover::Snapshot::from([
        ("uac/local_~_repo_.git".into(), json!({"project":"~/repo/.git","host":"reader","pane":"r1","at":7}).to_string().into_bytes()),
        ("badges/__repo_.git.json".into(), json!({"project":"~/repo/.git","at":8,"notes":0,"decisions":0,"waiting":0,"waiting_panes":[]}).to_string().into_bytes()),
    ]);
    for (path, bytes) in &reader_original {
        let path = reader.join("state/vega").join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }
    let local = vega_herdr::cutover::prepare(&reader_original, &mappings, "reader").unwrap();
    approved["hosts"].as_array_mut().unwrap().push(json!({"schema":2,"host":"reader","inbox_only":true,"mappings":mappings,"original":reader_original,"writes":local.writes,"remove":local.remove,"registry":{"host":"reader","backup":{},"projection":{}},"owned":{},"registry_reads":[uac_key]}));
    approved["grants"] = json!({"reader":{"publish":[vega_registry::direct_get_subject(&uac_key)],"subscribe":["_INBOX_reader.>"]}});
    fs::write(cutover.join("approved.json"), approved.to_string()).unwrap();
    drop(quiesced(&reader, &url, "reader", "request was allowed"));
    assert!(!cutover.join("complete.json").exists());
    for path in local.writes.keys() {
        assert!(reader.join("state/vega").join(path).exists());
    }
    success(post_as(&reader, &url, "reader", &["identity", "rollback"]));
    for (path, bytes) in &reader_original {
        assert_eq!(
            fs::read(reader.join("state/vega").join(path)).unwrap(),
            *bytes
        );
    }
    for path in local.writes.keys() {
        assert!(!reader.join("state/vega").join(path).exists());
    }
    success(post(home, &url, &["identity", "rollback"]));
    success(post(home, &url, &["identity", "rollback"]));
    assert_eq!(fs::read_to_string(legacy).unwrap(), original);
    assert!(!v2.exists());
    assert!(!marker.exists());
    rt.block_on(async {
        assert_eq!(
            vega_registry::get_one(&c, "a.uac.old").await.unwrap(),
            Some(old)
        );
    });
    drop(quiesced(home, &url, "a", "rollback"));
}

#[test]
fn inbox_mappings_need_no_broker_and_reject_exports_into_live_state() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().canonicalize().unwrap();
    // An invalid endpoint would fail if this inbox-only host tried connecting.
    let url = "not-a-nats-url";
    success(post_as(
        &home,
        url,
        "puck",
        &["identity", "mappings", "--output", "mappings.json"],
    ));
    assert_eq!(
        fs::read_to_string(home.join("mappings.json")).unwrap(),
        "[]"
    );

    let state = home.join("state/vega");
    let original = b"source bytes must stay unchanged";
    fs::write(state.join("existing.json"), original).unwrap();
    std::os::unix::fs::symlink(&state, home.join("state-alias")).unwrap();
    std::os::unix::fs::symlink(state.join("existing.json"), home.join("file-alias.json")).unwrap();
    for output in [
        "state/vega/new.json",
        "state/vega/existing.json",
        "state-alias/new.json",
        "state-alias/existing.json",
        "file-alias.json",
    ] {
        let failed = post_as(
            &home,
            url,
            "puck",
            &["identity", "mappings", "--output", output],
        );
        assert_eq!(failed.status.code(), Some(1));
        let error = String::from_utf8(failed.stdout).unwrap();
        assert!(
            error.contains("error{code,message,hint}")
                && error.contains("outside the live vega state root"),
            "{error}"
        );
        assert_eq!(fs::read(state.join("existing.json")).unwrap(), original);
        assert!(!state.join("new.json").exists());
        assert!(!state.join("existing.cutover-tmp").exists());
        assert!(!state.join("new.cutover-tmp").exists());
    }
    assert!(fs::symlink_metadata(home.join("file-alias.json"))
        .unwrap()
        .file_type()
        .is_symlink());
    let temp = home.join("mappings.cutover-tmp");
    std::os::unix::fs::symlink(state.join("existing.json"), &temp).unwrap();
    let failed = post_as(
        &home,
        url,
        "puck",
        &["identity", "mappings", "--output", "mappings.json"],
    );
    assert_eq!(failed.status.code(), Some(1));
    assert!(String::from_utf8(failed.stdout)
        .unwrap()
        .contains("unsafe cutover temporary file"));
    assert_eq!(fs::read(state.join("existing.json")).unwrap(), original);
    assert_eq!(
        fs::read_to_string(home.join("mappings.json")).unwrap(),
        "[]"
    );
    assert!(fs::symlink_metadata(&temp)
        .unwrap()
        .file_type()
        .is_symlink());
    fs::remove_file(&temp).unwrap();
    // A stale plain temp from an interrupted write is safe to replace. Even
    // when hard-linked, unlinking it must preserve the source bytes.
    fs::hard_link(state.join("existing.json"), &temp).unwrap();
    success(post_as(
        &home,
        url,
        "puck",
        &["identity", "mappings", "--output", "mappings.json"],
    ));
    assert_eq!(fs::read(state.join("existing.json")).unwrap(), original);
    assert!(!temp.exists());
    let outside = home.join("outside.json");
    fs::write(&outside, b"outside bytes").unwrap();
    let inside_link = state.join("outside-link.json");
    std::os::unix::fs::symlink(&outside, &inside_link).unwrap();
    let failed = post_as(
        &home,
        url,
        "puck",
        &[
            "identity",
            "mappings",
            "--output",
            "state/vega/outside-link.json",
        ],
    );
    assert_eq!(failed.status.code(), Some(1));
    assert!(String::from_utf8(failed.stdout)
        .unwrap()
        .contains("outside the live vega state root"));
    assert!(fs::symlink_metadata(&inside_link)
        .unwrap()
        .file_type()
        .is_symlink());
    assert_eq!(fs::read_link(&inside_link).unwrap(), outside);
    assert_eq!(fs::read(&outside).unwrap(), b"outside bytes");
    success(post_as(
        &home,
        url,
        "puck",
        &["identity", "mappings", "--output", "suffix.cutover-tmp"],
    ));
    assert_eq!(
        fs::read_to_string(home.join("suffix.cutover-tmp")).unwrap(),
        "[]"
    );
    assert!(!home.join("suffix.cutover-tmp.next").exists());
}

#[test]
fn identity_commands_take_host_and_broker_from_vegad_env() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().canonicalize().unwrap();
    let state = home.join("state/vega");
    fs::create_dir_all(&state).unwrap();
    // A WSL shell: `hostname -s` (io-wsl) is not the registry host vegad pins.
    fs::write(
        state.join("vegad.env"),
        "VEGA_POST_HOST=io\nVEGA_NATS_URL=not-a-nats-url\n",
    )
    .unwrap();
    let mut cmd = post_command(&home, "", "", &["identity", "rollback"]);
    cmd.env_remove("VEGA_POST_HOST").env_remove("VEGA_NATS_URL");
    let out = vega_herdr::output_within(&mut cmd, TEST_TIMEOUT)
        .unwrap()
        .expect("command timed out");
    assert_eq!(out.status.code(), Some(1), "no journal to roll back");
    // Rollback took vegad's relay lock, keyed by the vegad.env host.
    let locks: Vec<_> = fs::read_dir(&state)
        .unwrap()
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter(|n| n.ends_with(".lock"))
        .collect();
    assert_eq!(locks, ["post-relay-io.lock"]);

    // Loading the service environment must preserve an explicit shell host.
    let mut cmd = post_command(&home, "", "shell-host", &["identity", "rollback"]);
    cmd.env_remove("VEGA_NATS_URL");
    let out = cmd.output().unwrap();
    assert_eq!(out.status.code(), Some(1), "no journal to roll back");
    assert!(state.join("post-relay-shell-host.lock").exists());

    // verify reaches the broker from vegad.env, not from this shell.
    fs::create_dir_all(state.join("identity-cutover")).unwrap();
    fs::write(
        state.join("identity-cutover/approved.json"),
        r#"{"schema":2,"hosts":[],"grants":{}}"#,
    )
    .unwrap();
    let mut cmd = post_command(&home, "", "", &["identity", "verify"]);
    cmd.env_remove("VEGA_POST_HOST").env_remove("VEGA_NATS_URL");
    let out = vega_herdr::output_within(&mut cmd, TEST_TIMEOUT)
        .unwrap()
        .expect("command timed out");
    let text =
        String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{text}");
    // Without vegad.env's URL this would be "no broker configured".
    assert!(text.contains("broker unreachable"), "{text}");
    assert!(!text.contains("no broker configured"), "{text}");
}

/// Every file below the vega state root except daemon logs, locks and status.
fn state_files(state: &Path) -> std::collections::BTreeMap<String, Vec<u8>> {
    fn walk(root: &Path, dir: &Path, out: &mut std::collections::BTreeMap<String, Vec<u8>>) {
        for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(root, &path, out);
            } else {
                let rel = path.strip_prefix(root).unwrap().display().to_string();
                if !rel.starts_with("post-relay") && !rel.starts_with("identity-cutover/rekey") {
                    out.insert(rel, fs::read(&path).unwrap());
                }
            }
        }
    }
    let mut out = std::collections::BTreeMap::new();
    walk(state, state, &mut out);
    out
}

#[test]
fn rekey_journals_a_new_generation_replays_and_rolls_back() {
    use vega_herdr::project::encode_component as hex;
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().canonicalize().unwrap();
    let home = home.as_path();
    fs::create_dir_all(home.join("bin")).unwrap();
    fake_hc(home);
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
    let _server = Server(
        isolated_command("nats-server", home)
            .arg("-c")
            .arg(conf)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
        None,
    );
    let url = format!("nats://127.0.0.1:{port}");
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let kv = rt.block_on(async {
        let client = connect_broker(&url).await;
        async_nats::jetstream::new(client)
            .create_key_value(async_nats::jetstream::kv::Config {
                bucket: vega_registry::BUCKET.into(),
                history: 1,
                ..Default::default()
            })
            .await
            .unwrap()
    });
    // The project got its first remote after the flag day.
    let repo = home.join("repo");
    let git = |args: &[&str]| {
        assert!(isolated_command("git", home)
            .arg("-C")
            .arg(&repo)
            .args(args)
            .status()
            .unwrap()
            .success())
    };
    fs::create_dir_all(&repo).unwrap();
    git(&["init", "-q"]);
    let common = repo.join(".git");
    let old = format!("local:a:{}", common.display());
    git(&["remote", "add", "titan", "ssh://git.example:2222/r.git"]);
    let new = "git.example:2222/r";
    let state = home.join("state/vega");
    let v2 = |kind: &str, id: &str| {
        state
            .join(kind)
            .join("v2")
            .join(format!("{}.json", hex(id)))
    };
    let sync = |kind: &str, id: &str| {
        state
            .join("bd")
            .join(kind)
            .join("v2")
            .join(hex(id))
            .join(format!("{}.json", hex(common.to_str().unwrap())))
    };
    let put = |path: &Path, v: Value| {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, v.to_string()).unwrap();
    };
    let location = json!({"common_dir":common,"checkout":repo});
    put(
        &v2("uac", &old),
        json!({"schema":2,"project":old,"host":"a","pane":"p1","at":7,"tracker":"task","common_dir":common,"checkout":repo,"locations":[location],"folder_name":"repo"}),
    );
    put(
        &v2("uac-status", &old),
        json!({"schema":2,"project":old,"at":5}),
    );
    put(
        &v2("badges", &old),
        json!({"schema":2,"project":old,"at":5,"notes":1,"decisions":0,"waiting":0,"waiting_panes":[]}),
    );
    fs::create_dir_all(state.join("lanes/v2")).unwrap();
    fs::write(
        v2("lanes", &old),
        format!(
            "{}\n",
            json!({"actor":"a/fix","since":3,"pane":"p1","schema":2,"project":old})
        ),
    )
    .unwrap();
    put(
        &state.join("notes/5000.json"),
        json!({"schema":2,"id":5000,"host":"a","project":old,"cause":"bd-sync:TEST","resolved":null,"title":"t","body":"b"}),
    );
    let record =
        |id: &str, value: Value| json!({"schema":2,"project":id,"common_dir":common,"value":value});
    put(
        &sync("projects", &old),
        record(
            &old,
            json!({"key":old,"common":common,"dir":repo,"database":"TEST","remote":"http://remote/TEST","bd":"/bin/bd","data":repo.join(".beads/dolt"),"since":1,"resumed":2}),
        ),
    );
    let stopped = vega_bd_sync::store::State {
        stopped: Some(30),
        stop_reason: Some("conflict".into()),
        ..Default::default()
    };
    put(
        &sync("state", &old),
        record(&old, serde_json::to_value(&stopped).unwrap()),
    );
    put(
        &sync("git", &old),
        record(
            &old,
            serde_json::to_value(vega_bd_sync::git::GitState::default()).unwrap(),
        ),
    );
    // A completed flag day whose journal and bundle the rekey never touches.
    let cutover = state.join("identity-cutover");
    put(
        &cutover.join("complete.json"),
        json!({"schema":2,"host":"a"}),
    );
    fs::write(cutover.join("journal.json"), "flag-day journal").unwrap();
    put(
        &cutover.join("approved.json"),
        json!({"schema":2,"hosts":[],"grants":{}}),
    );
    let pin = json!({"schema":2,"project":old,"seat":"s","lane":"l","tier":"t","model":null,"at":3,"expires":1});
    let old_pin = vega_registry::pins::key("a", &old, "s", "l", "t");
    let new_pin = vega_registry::pins::key("a", new, "s", "l", "t");
    rt.block_on(async {
        kv.put(&old_pin, pin.to_string().into()).await.unwrap();
    });
    let before = state_files(&state);
    let rekey = |args: &[&str]| {
        let mut all = vec!["identity", "rekey"];
        all.extend_from_slice(args);
        post(home, &url, &all)
    };
    let preview = || {
        rekey(&[
            "preview",
            "--from",
            &old,
            "--checkout",
            repo.to_str().unwrap(),
            "--output",
            "plan.json",
        ])
    };
    let failed = |out: Output, needle: &str| {
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        assert_eq!(out.status.code(), Some(1), "{text}");
        assert!(text.contains(needle), "{needle}: {text}");
    };

    // Conflicting joins block the preview with no change.
    put(
        &v2("uac", new),
        json!({"schema":2,"project":new,"host":"a","pane":"p9","at":9}),
    );
    failed(preview(), "conflicting join");
    fs::remove_file(v2("uac", new)).unwrap();
    rt.block_on(async {
        let mut other = pin.clone();
        other["project"] = json!(new);
        other["at"] = 4.into();
        kv.put(&new_pin, other.to_string().into()).await.unwrap();
    });
    failed(preview(), "divergent pin");
    rt.block_on(async { kv.delete(&new_pin).await.unwrap() });
    put(
        &cutover.join("approved.json"),
        json!({"schema":2,"hosts":[],"grants":{"d":{"publish":[vega_registry::direct_get_subject(&vega_registry::uac_key("a", &old))],"subscribe":[]}}}),
    );
    failed(preview(), "Slayer");
    put(
        &cutover.join("approved.json"),
        json!({"schema":2,"hosts":[],"grants":{}}),
    );
    assert_eq!(state_files(&state), before);
    assert!(!home.join("plan.json").exists());

    success(preview());
    assert_eq!(state_files(&state), before, "preview changes nothing");

    // Power loss after the generation was saved and one file written.
    let plan: Value = serde_json::from_slice(&fs::read(home.join("plan.json")).unwrap()).unwrap();
    let rekeys = cutover.join("rekey");
    fs::create_dir_all(&rekeys).unwrap();
    fs::copy(home.join("plan.json"), rekeys.join("1.json")).unwrap();
    let (path, bytes) = plan["writes"].as_object().unwrap().iter().next().unwrap();
    let bytes: Vec<u8> = serde_json::from_value(bytes.clone()).unwrap();
    put(&state.join(path), serde_json::from_slice(&bytes).unwrap());
    drop(quiesced(
        home,
        &url,
        "a",
        "rekey generation 1 is incomplete",
    ));
    // Another plan cannot jump the pending generation; the same one replays.
    let mut other = plan.clone();
    other["from"] = json!("local:a:/elsewhere");
    fs::write(home.join("other.json"), other.to_string()).unwrap();
    failed(rekey(&["apply", "--plan", "other.json"]), "another plan");
    success(rekey(&["apply", "--plan", "plan.json"]));
    assert!(rekeys.join("1.done").exists());

    let read = |p: &Path| serde_json::from_slice::<Value>(&fs::read(p).unwrap()).unwrap();
    assert_eq!(read(&v2("uac", new))["tracker"], "task");
    assert_eq!(read(&v2("uac", new))["at"], 7);
    assert!(!v2("uac", &old).exists() && !v2("badges", &old).exists());
    assert!(fs::read_to_string(v2("lanes", new))
        .unwrap()
        .contains("\"since\":3"));
    assert_eq!(read(&state.join("notes/5000.json"))["project"], new);
    assert_eq!(
        read(&state.join("notes/5000.json"))["cause"],
        "bd-sync:TEST"
    );
    let s: vega_bd_sync::store::State =
        serde_json::from_value(read(&sync("state", new))["value"].clone()).unwrap();
    assert_eq!(s.stopped, Some(30));
    assert_eq!(read(&sync("projects", new))["value"]["key"], new);
    assert!(!sync("projects", &old).exists());
    assert_eq!(
        fs::read(cutover.join("journal.json")).unwrap(),
        b"flag-day journal"
    );
    assert_eq!(
        state_files(&state)["identity-cutover/approved.json"],
        before["identity-cutover/approved.json"]
    );
    rt.block_on(async {
        assert!(kv.get(&old_pin).await.unwrap().is_none());
        let moved: Value =
            serde_json::from_slice(&kv.get(&new_pin).await.unwrap().unwrap()).unwrap();
        assert_eq!(
            (
                moved["at"].as_i64(),
                moved["expires"].as_i64(),
                moved["project"].as_str()
            ),
            (Some(3), Some(1), Some(new))
        );
        assert!(kv
            .get(vega_registry::uac_key("a", new))
            .await
            .unwrap()
            .is_some());
    });
    // A finished generation is not reapplied; its records are now the new ones.
    failed(
        rekey(&["apply", "--plan", "plan.json"]),
        "changed since preview",
    );

    // Rollback refuses once a rekeyed record changed after the apply.
    let note = fs::read(state.join("notes/5000.json")).unwrap();
    fs::write(state.join("notes/5000.json"), b"{}").unwrap();
    failed(rekey(&["rollback"]), "drop newer work");
    fs::write(state.join("notes/5000.json"), &note).unwrap();
    // Flag-day rollback waits for the rekey generations.
    failed(
        post(home, &url, &["identity", "rollback"]),
        "rekey generation 1",
    );
    // An interrupted rollback (intent saved, one file restored) replays.
    fs::write(rekeys.join("1.rollback"), "rollback\n").unwrap();
    fs::write(
        v2("uac", &old),
        &before[&format!("uac/v2/{}.json", hex(&old))],
    )
    .unwrap();
    failed(
        rekey(&["apply", "--plan", "plan.json"]),
        "rollback of rekey generation 1",
    );
    success(rekey(&["rollback"]));
    assert_eq!(state_files(&state), before, "exact original bytes");
    rt.block_on(async {
        assert!(kv.get(&new_pin).await.unwrap().is_none());
        assert!(kv
            .get(vega_registry::uac_key("a", new))
            .await
            .unwrap()
            .is_none());
        assert_eq!(
            serde_json::from_slice::<Value>(&kv.get(&old_pin).await.unwrap().unwrap()).unwrap(),
            pin
        );
    });
    failed(rekey(&["rollback"]), "no rekey generation");
    // A new rekey after the rollback becomes generation 2; 1 stays.
    success(preview());
    success(rekey(&["apply", "--plan", "plan.json"]));
    assert!(rekeys.join("1.json").exists() && rekeys.join("2.done").exists());
}
