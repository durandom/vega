#![cfg(all(unix, not(feature = "client-only")))]
//! The real relay and its one inventory writer, with a fake core and scratch homes.
use serde_json::json;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

struct Relay(Child);
impl Drop for Relay {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn real_relay_serves_the_same_snapshot_it_writes_without_a_broker() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path();
    let bin = home.join("bin");
    fs::create_dir(&bin).unwrap();
    let python = Command::new("python3")
        .args(["-c", "import sys; print(sys.executable)"])
        .output()
        .unwrap();
    assert!(python.status.success());
    let hc = bin.join("hc");
    fs::write(
        &hc,
        format!(
            "#!{}\n{}",
            String::from_utf8_lossy(&python.stdout).trim(),
            include_str!("fixtures/hc-mail.py")
        ),
    )
    .unwrap();
    fs::set_permissions(&hc, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(home.join("hc.json"), json!({"terminals": []}).to_string()).unwrap();
    let state = home.join("state/vega");
    let cutover = state.join("identity-cutover");
    fs::create_dir_all(&cutover).unwrap();
    let plan = json!({"schema":2,"host":"api-fixture","inbox_only":false,"mappings":[],"original":{},"writes":{},"remove":[],"registry":{"host":"api-fixture","backup":{},"projection":{}},"registry_reads":[],"owned":{}});
    fs::write(cutover.join("journal.json"), plan.to_string()).unwrap();
    fs::write(
        cutover.join("approved.json"),
        json!({"schema":2,"hosts":[plan],"grants":{}}).to_string(),
    )
    .unwrap();
    fs::write(
        cutover.join("complete.json"),
        json!({"schema":2,"host":"api-fixture"}).to_string(),
    )
    .unwrap();
    let log = fs::File::create(home.join("relay.log")).unwrap();
    // Keep an unrelated Cargo build from triggering the relay's upgrade watcher.
    let executable = bin.join("vega-post");
    fs::copy(env!("CARGO_BIN_EXE_vega-post"), &executable).unwrap();
    let mut relay = Relay(
        Command::new(executable)
            .arg("relay")
            .env_clear()
            .env("HOME", home)
            .env("XDG_STATE_HOME", home.join("state"))
            .env("XDG_CONFIG_HOME", home.join("config"))
            .env("XDG_RUNTIME_DIR", home.join("run"))
            .env("HC_SESSION", "api-fixture")
            .env("VEGA_TEST_NATIVE_HOST", "fixture")
            .env("VEGA_POST_HOST", "api-fixture")
            .env("VEGA_NATS_URL", "nats://127.0.0.1:9")
            .env("FAKE_PID", std::process::id().to_string())
            .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
            .stdin(Stdio::null())
            .stdout(log)
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let path = home.join("run/vega/vegad.sock");
    let until = Instant::now() + Duration::from_secs(20);
    let mut client = loop {
        if let Ok(mut client) = vega_api::Client::connect(&path) {
            if client.call("inventory.get", json!({})).is_ok() {
                break client;
            }
        }
        assert!(relay.0.try_wait().unwrap().is_none(), "relay exited");
        assert!(
            Instant::now() < until,
            "{}",
            fs::read_to_string(home.join("relay.log")).unwrap()
        );
        std::thread::sleep(Duration::from_millis(100));
    };
    let snapshot = client.call("inventory.get", json!({})).unwrap();
    let disk: serde_json::Value =
        serde_json::from_slice(&fs::read(state.join("mux/inventory.json")).unwrap()).unwrap();
    assert_eq!(snapshot, disk);
    assert!(snapshot["terminals"].as_array().unwrap().is_empty());
    let health: vega_api::Health =
        serde_json::from_value(client.call("health", json!({})).unwrap()).unwrap();
    assert!(health.inventory_age_ms.is_some());
    let second = vega_api::Client::connect(&path).unwrap();
    drop(second);
    let subscription = client.call("inventory.watch", json!({})).unwrap();
    assert_eq!(subscription["snapshot"], disk);
    let event = client.event().unwrap();
    assert_eq!(event.event, "heartbeat");
    assert_eq!(event.data["rev"], disk["rev"]);
    assert!(
        !home.join("prompts").exists(),
        "fixture has no terminals to send to"
    );
}
