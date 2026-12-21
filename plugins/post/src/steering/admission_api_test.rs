use super::*;

fn edit_rows(root: &Path, edit: impl FnOnce(&mut Vec<Value>)) {
    let file = root.join("rows.json");
    let mut rows: Vec<Value> = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    edit(&mut rows);
    fs::write(file, serde_json::to_vec(&rows).unwrap()).unwrap();
}
fn action(client: &mut vega_api::Client, key: &str, bead: &str, action: &str) {
    let preview = client
        .call(
            "steering.preview",
            json!({"project":key,"bead":bead,"action":action}),
        )
        .unwrap();
    assert_eq!(
        client
            .call(
                "steering.apply",
                json!({"project":key,"preview":preview["id"]})
            )
            .unwrap()["status"],
        "applied"
    );
}
fn capacity(root: &Path, left: f64) {
    let cap = root.join("capacity");
    fs::create_dir_all(&cap).unwrap();
    let now = time::OffsetDateTime::now_utc()
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap();
    fs::write(cap.join("status.json"),json!([{"Provider":"codex","AccountID":"fixture","WindowName":"primary","RemainingPercent":left,"ObservedAt":now}]).to_string()).unwrap();
    fs::write(cap.join("forecast.json"), "[]").unwrap();
    std::env::set_var("VEGA_CAPACITY_FIXTURE", cap);
}
fn terminal(root: &Path, repo: &Path, pane: &str, name: &str, dispatch: &str, bead: &str) {
    fs::write(root.join("terminal.json"),json!({"address":pane,"name":name,"argv":[],"labels":{"vega.dispatch":dispatch,"vega.bead":bead},"created_ms":0,"screen":"exact","cols":80,"rows":24,"state":"live","pid":999,"status":{"app":"codex","state":"idle"},"cwd":repo}).to_string()).unwrap();
}
fn ack(
    client: &mut vega_api::Client,
    key: &str,
    request: &Value,
    bead: &str,
    tier: &str,
    pane: &str,
) -> std::io::Result<Value> {
    client.call("steering.ack",json!({"project":key,"sequence":request["sequence"],"revision":request["revision"],"caller":{"host":"fixture","pane":pane},"ack":{"action":"start","bead":bead,"tier":tier,"reason":null,"dispatch":null}}))
}
fn guard(
    client: &mut vega_api::Client,
    key: &str,
    bead: &str,
    dispatch: &str,
    phase: &str,
    extra: Value,
) -> std::io::Result<Value> {
    let mut params = extra;
    params["project"] = json!(key);
    params["bead"] = json!(bead);
    params["dispatch"] = json!(dispatch);
    params["phase"] = json!(phase);
    params["caller"] = json!({"host":"fixture","pane":"t1"});
    client.call("steering.guard", params)
}
pub fn run(client: &mut vega_api::Client, key: &str, root: &Path, repo: &Path, config: &Path) {
    let mode = |mode: &str| {
        fs::write(
            config,
            format!("[projects.\"{key}\"]\nowner='fixture'\nmode='{mode}'\n"),
        )
        .unwrap()
    };
    mode("live");
    action(client, key, "a", "clear");
    edit_rows(root, |rows| {
        let b = rows.iter_mut().find(|r| r["id"] == "b").unwrap();
        b["priority"] = json!(1);
        b["created_at"] = json!("2026-01-01T00:00:00Z");
    });
    let request = crate::steering::test_live_review(key, vega_ci_watch::unix_now()).unwrap();
    let writes_before = fs::read_to_string(root.join("updates"))
        .unwrap()
        .lines()
        .count();
    assert!(ack(client, key, &request, "b", "balanced", "t2").is_err());
    assert!(ack(client, key, &request, "b", "flagship", "t1").is_err());
    // Missing capacity is unknown, even when the UAC is legitimate.
    std::env::set_var("VEGA_CAPACITY_FIXTURE", root.join("missing-capacity"));
    assert!(ack(client, key, &request, "b", "balanced", "t1").is_err());
    capacity(root, 19.999999);
    assert!(ack(client, key, &request, "b", "balanced", "t1").is_err());
    capacity(root, 20.0);
    let accepted = ack(client, key, &request, "b", "balanced", "t1").unwrap();
    let id = accepted["ack"]["dispatch"].as_str().unwrap().to_string();
    assert_eq!(
        ack(client, key, &request, "b", "balanced", "t1").unwrap()["ack"]["dispatch"],
        id
    );
    assert_eq!(
        fs::read_to_string(root.join("updates"))
            .unwrap()
            .lines()
            .count(),
        writes_before,
        "ack never claims or changes a bead"
    );
    let state = client
        .call("steering.dispatch", json!({"project":key}))
        .unwrap();
    assert_eq!(state["starts_today"], 1);
    assert_eq!(state["dispatches"][0]["phase"], "reserved");
    assert_eq!(
        client
            .call("steering.get", json!({"project":key,"bead":"b"}))
            .unwrap()["qualified"],
        false
    );
    assert!(
        guard(
            client,
            key,
            "b",
            &id,
            "launch",
            json!({"tier":"balanced","name":"worker","machine":"fixture"})
        )
        .is_err(),
        "UAC must claim before launch"
    );
    edit_rows(root, |rows| {
        let b = rows.iter_mut().find(|r| r["id"] == "b").unwrap();
        b["status"] = json!("in_progress");
        b["assignee"] = json!("fixture/repo");
    });
    guard(
        client,
        key,
        "b",
        &id,
        "check_launch",
        json!({"tier":"balanced"}),
    )
    .unwrap();
    action(client, key, "b", "hold");
    assert!(guard(
        client,
        key,
        "b",
        &id,
        "launch",
        json!({"tier":"balanced","name":"worker","machine":"fixture"})
    )
    .is_err());
    assert_eq!(
        client
            .call("steering.dispatch", json!({"project":key}))
            .unwrap()["dispatches"][0]["phase"],
        "reserved"
    );
    action(client, key, "b", "go");
    mode("off");
    assert!(guard(
        client,
        key,
        "b",
        &id,
        "launch",
        json!({"tier":"balanced","name":"worker","machine":"fixture"})
    )
    .is_err());
    mode("live");
    let begun = guard(
        client,
        key,
        "b",
        &id,
        "launch",
        json!({"tier":"balanced","name":"worker","machine":"fixture","branch":"worker-branch"}),
    )
    .unwrap();
    let nonce = begun["dispatch"]["nonce"].clone();
    assert!(
        guard(
            client,
            key,
            "b",
            &id,
            "launch",
            json!({"tier":"balanced","name":"worker","machine":"fixture"})
        )
        .is_err(),
        "an uncertain launch never starts a replacement"
    );
    let bin = root.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let hc = bin.join("hc");
    fs::write(&hc, include_str!("../../tests/fixtures/steering-hc.py")).unwrap();
    fs::set_permissions(hc, fs::Permissions::from_mode(0o700)).unwrap();
    std::env::set_var("PATH", format!("{}:/usr/bin:/bin", bin.display()));
    assert!(guard(
        client,
        key,
        "b",
        &id,
        "receipt",
        json!({"pane":"t9","nonce":nonce})
    )
    .is_err());
    assert_eq!(
        client
            .call("steering.dispatch", json!({"project":key}))
            .unwrap()["dispatches"][0]["phase"],
        "launching"
    );
    terminal(root, repo, "t9", "worker", &id, "b");
    assert_eq!(
        guard(
            client,
            key,
            "b",
            &id,
            "receipt",
            json!({"pane":"t9","nonce":nonce})
        )
        .unwrap()["dispatch"]["phase"],
        "running"
    );
    guard(client, key, "b", &id, "resume", json!({})).unwrap();
    action(client, key, "epic", "hold");
    for phase in ["resume", "recover", "merge", "push", "close"] {
        assert!(
            guard(client, key, "b", &id, phase, json!({})).is_err(),
            "Hold must stop {phase}"
        );
    }
    action(client, key, "epic", "clear");
    let recovery = guard(client, key, "b", &id, "recover", json!({})).unwrap();
    assert!(guard(client, key, "b", &id, "recover", json!({})).is_err());
    guard(
        client,
        key,
        "b",
        &id,
        "recovered",
        json!({"pane":"t9","nonce":recovery["dispatch"]["nonce"]}),
    )
    .unwrap();
    assert_eq!(
        client
            .call("steering.dispatch", json!({"project":key}))
            .unwrap()["starts_today"],
        2
    );
    edit_rows(root, |rows| {
        rows.push(json!({"id":"c","issue_type":"task","status":"open","priority":2,"created_at":"2026-01-02T00:00:00Z","labels":[]}))
    });
    action(client, key, "c", "go");
    let request = crate::steering::test_live_review(key, vega_ci_watch::unix_now()).unwrap();
    let accepted = ack(client, key, &request, "c", "balanced", "t1").unwrap();
    let second = accepted["ack"]["dispatch"].as_str().unwrap().to_string();
    edit_rows(root, |rows| {
        let c = rows.iter_mut().find(|r| r["id"] == "c").unwrap();
        c["status"] = json!("in_progress");
        c["assignee"] = json!("fixture/repo");
    });
    let begun = guard(
        client,
        key,
        "c",
        &second,
        "launch",
        json!({"tier":"balanced","name":"worker-2","machine":"fixture","branch":"worker-2-branch"}),
    )
    .unwrap();
    action(client, key, "c", "hold");
    terminal(root, repo, "t10", "worker-2", &second, "c");
    assert!(guard(
        client,
        key,
        "c",
        &second,
        "receipt",
        json!({"pane":"t10","nonce":begun["dispatch"]["nonce"]})
    )
    .is_err());
    let stopped = client
        .call("steering.dispatch", json!({"project":key}))
        .unwrap();
    assert!(stopped["stopped"].as_str().unwrap().contains("Hold"));
    assert_eq!(stopped["dispatches"][1]["phase"], "checkpoint_pending");
    assert_eq!(stopped["starts_today"], 3);
    assert!(fs::read_to_string(config).unwrap().contains("off"));
    assert_eq!(
        client.call("steering.get", json!({"project":key})).unwrap()["mode"],
        "off"
    );
    let rows: Vec<Value> =
        serde_json::from_slice(&fs::read(root.join("rows.json")).unwrap()).unwrap();
    assert!(rows
        .iter()
        .filter(|r| r["id"] == "b" || r["id"] == "c")
        .all(|r| r["status"] == "in_progress" && r["assignee"] == "fixture/repo"));
    assert!(client
        .call(
            "steering.reset",
            json!({"project":key,"caller":{"host":"fixture","pane":"t2"},"reason":"unverified"})
        )
        .is_err());
    client.call("steering.reset",json!({"project":key,"caller":{"host":"fixture","pane":"t1"},"reason":"operator inspected retained receipts"})).unwrap();
    assert_eq!(
        client.call("steering.get", json!({"project":key})).unwrap()["mode"],
        "off"
    );
    mode("live");
    terminal(root, repo, "t9", "worker", &id, "b");
    assert!(guard(
        client,
        key,
        "b",
        &id,
        "receipt",
        json!({"pane":"t99","nonce":recovery["dispatch"]["nonce"]})
    )
    .is_err());
    assert!(
        client
            .call("steering.dispatch", json!({"project":key}))
            .unwrap()["stopped"]
            .is_null(),
        "an unverified pane never proves a duplicate"
    );
    terminal(root, repo, "t99", "worker", &id, "b");
    assert!(guard(
        client,
        key,
        "b",
        &id,
        "receipt",
        json!({"pane":"t99","nonce":recovery["dispatch"]["nonce"]})
    )
    .is_err());
    let duplicate = client
        .call("steering.dispatch", json!({"project":key}))
        .unwrap();
    assert!(duplicate["stopped"].as_str().unwrap().contains("duplicate"));
    assert_eq!(duplicate["dispatches"][0]["pane"], "t9");
    assert!(duplicate["dispatches"][0]["result"]
        .as_str()
        .unwrap()
        .contains("t99"));
    client.call("steering.reset",json!({"project":key,"caller":{"host":"fixture","pane":"t1"},"reason":"both panes inspected"})).unwrap();
    mode("live");
    {
        let db = rusqlite::Connection::open(root.join("state/vega/steering.sqlite")).unwrap();
        db.execute("UPDATE live_day SET starts=9 WHERE project=?", [key])
            .unwrap();
    }
    assert!(guard(client, key, "b", &id, "resume", json!({})).is_err());
    let invariant = client
        .call("steering.dispatch", json!({"project":key}))
        .unwrap();
    assert!(invariant["stopped"].as_str().unwrap().contains("invariant"));
    assert_eq!(invariant["starts_today"], 9);
    assert!(client.call("health", json!({})).unwrap().is_object());
}
