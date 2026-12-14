#![cfg(all(unix, not(feature = "client-only")))]
#[path = "../../../crates/vega-herdr/tests/fixtures/rex/cli.rs"]
mod fixture;
use fixture::{Fixture, BLOCK};
use serde_json::{json, Value};
use std::{
    fs,
    net::TcpListener,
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
fn wait(f: &Fixture, mut ready: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(35);
    while !ready() {
        assert!(
            Instant::now() < end,
            "{}",
            fs::read_to_string(f.root().join("relay.log")).unwrap_or_default()
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}
#[test]
fn headless_rex_vegad_publishes_inventory_and_keeps_even_urgent_mail_for_inbox() {
    let f = Fixture::new();
    f.control(json!({"no_report":true}));
    let exe = f.root().join(".local/bin/vega-post");
    fs::copy(env!("CARGO_BIN_EXE_vega-post"), &exe).unwrap();
    let exe = exe.to_str().unwrap();
    let cutover = f.root().join("state/vega/identity-cutover");
    fs::create_dir_all(&cutover).unwrap();
    let plan = json!({"schema":2,"host":"rex-fixture","inbox_only":false,"mappings":[],"original":{},"writes":{},"remove":[],"registry":{"host":"rex-fixture","backup":{},"projection":{}},"registry_reads":[],"owned":{}});
    for (name, value) in [
        ("journal.json", plan.clone()),
        (
            "approved.json",
            json!({"schema":2,"hosts":[plan],"grants":{}}),
        ),
        ("complete.json", json!({"schema":2,"host":"rex-fixture"})),
    ] {
        fs::write(cutover.join(name), value.to_string()).unwrap();
    }
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let cfg = f.root().join("nats.conf");
    fs::write(
        &cfg,
        format!(
            "listen: 127.0.0.1:{port}\njetstream {{ store_dir: \"{}\", max_file_store: 64G }}\n",
            f.root().join("js").display()
        ),
    )
    .unwrap();
    let _broker = Proc(
        Command::new("nats-server")
            .arg("-c")
            .arg(&cfg)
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
    let client = rt.block_on(async {
        let end = Instant::now() + Duration::from_secs(10);
        loop {
            match async_nats::connect(&url).await {
                Ok(c) => break c,
                Err(_) => {
                    assert!(Instant::now() < end);
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            }
        }
    });
    rt.block_on(async {
        async_nats::jetstream::new(client)
            .create_key_value(async_nats::jetstream::kv::Config {
                bucket: vega_registry::BUCKET.into(),
                ..Default::default()
            })
            .await
            .unwrap();
    });
    let log = fs::File::create(f.root().join("relay.log")).unwrap();
    let mut relay = Proc(
        f.command(exe)
            .arg("relay")
            .env_remove("REX_BLOCK")
            .env("VEGA_NATS_URL", &url)
            .stdout(log)
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let socket = f.root().join("run/vega/vegad.sock");
    wait(&f, || {
        assert!(relay.0.try_wait().unwrap().is_none());
        vega_api::Client::connect(&socket)
            .is_ok_and(|mut c| c.call("inventory.get", json!({})).is_ok())
    });
    let mut api = vega_api::Client::connect(&socket).unwrap();
    let inventory = api.call("inventory.get", json!({})).unwrap();
    assert_eq!(inventory["terminals"][0]["id"]["machine"], "rex-fixture");
    assert_eq!(inventory["terminals"][0]["agent"]["status"], "unknown");
    let disk: Value =
        serde_json::from_slice(&fs::read(f.root().join("state/vega/mux/inventory.json")).unwrap())
            .unwrap();
    assert_eq!(inventory, disk);
    let send = f
        .command(exe)
        .args(["send", BLOCK, "--now", "inbox-only Rex body"])
        .env_remove("REX_BLOCK")
        .env("VEGA_NATS_URL", &url)
        .output()
        .unwrap();
    assert!(
        send.status.success(),
        "{}{}",
        String::from_utf8_lossy(&send.stdout),
        String::from_utf8_lossy(&send.stderr)
    );
    assert!(String::from_utf8_lossy(&send.stdout).contains("read with vega post inbox"));
    wait(&f, || {
        fs::read_to_string(f.root().join("relay.log"))
            .unwrap_or_default()
            .contains("pointer held:")
    });
    f.assert_no_input();
    // A different registry/mail host can address Rex through the existing broker route.
    let remote_target = BLOCK.replacen("rex:", "rex:rex-fixture/", 1);
    let peer = f
        .command(exe)
        .args(["send", &remote_target, "peer Rex body"])
        .env_remove("REX_BLOCK")
        .env("VEGA_POST_HOST", "peer-fixture")
        .env("VEGA_NATS_URL", &url)
        .output()
        .unwrap();
    assert!(
        peer.status.success(),
        "{}{}",
        String::from_utf8_lossy(&peer.stdout),
        String::from_utf8_lossy(&peer.stderr)
    );
    let inbox = f
        .command(exe)
        .arg("inbox")
        .env("VEGA_NATS_URL", &url)
        .output()
        .unwrap();
    assert!(
        inbox.status.success(),
        "{}{}",
        String::from_utf8_lossy(&inbox.stdout),
        String::from_utf8_lossy(&inbox.stderr)
    );
    assert!(String::from_utf8_lossy(&inbox.stdout).contains("inbox-only Rex body"));
    assert!(String::from_utf8_lossy(&inbox.stdout).contains("peer Rex body"));
    let registry = rt.block_on(async {
        let c = async_nats::connect(&url).await.unwrap();
        let kv = vega_registry::bucket(&c).await.unwrap();
        let bytes = kv
            .get(vega_registry::agent_key("rex-fixture", BLOCK))
            .await
            .unwrap()
            .unwrap();
        serde_json::from_slice::<Value>(&bytes).unwrap()
    });
    assert_eq!(registry["backend"], "rex");
    assert_eq!(registry["address"], remote_target);
    let health = f
        .command(exe)
        .args(["relay", "check", "--json"])
        .env("VEGA_NATS_URL", &url)
        .output()
        .unwrap();
    assert!(
        health.status.success(),
        "{}",
        String::from_utf8_lossy(&health.stdout)
    );
    let health: Value = serde_json::from_slice(&health.stdout).unwrap();
    assert!(health["checks"]
        .as_array()
        .unwrap()
        .iter()
        .any(|c| c["name"] == "mux" && c["ok"] == true));
    f.control(json!({"offline":true}));
    let down = f
        .command(exe)
        .args(["relay", "check", "--json"])
        .env("VEGA_NATS_URL", &url)
        .output()
        .unwrap();
    assert!(!down.status.success());
    let down: Value = serde_json::from_slice(&down.stdout).unwrap();
    assert!(down["checks"]
        .as_array()
        .unwrap()
        .iter()
        .any(|c| c["name"] == "mux" && c["ok"] == false));
    f.assert_no_input();
}
