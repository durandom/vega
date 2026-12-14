use super::*;

#[test]
fn scratch_cached_views_and_api() {
    let root = tempfile::tempdir().unwrap();
    let result = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "read_model::tests::scratch_views_fixture",
            "--nocapture",
        ])
        .env_clear()
        .env("HOME", root.path())
        .env("XDG_CONFIG_HOME", root.path().join("config"))
        .env("XDG_STATE_HOME", root.path().join("state"))
        .env("HC_SESSION", "read-model-fixture")
        .env("VEGA_POST_HOST", "fixture")
        .env("VEGA_READ_FIXTURE", root.path())
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
}

#[test]
fn scratch_views_fixture() {
    let Some(root) = std::env::var_os("VEGA_READ_FIXTURE").map(PathBuf::from) else {
        return;
    };
    let root = root.join("state/vega");
    let now = now_ms();
    let write = |path: &str, data: Value| {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, data.to_string()).unwrap();
    };
    write(
        "badges/v2/project.json",
        json!({"schema":2,"project":"org/project","at":now/1000,"decisions":1,"decision_texts":[{"id":"issue-1","question":"Choose?"}],"waiting_panes":[{"pane":"hc:t7"}]}),
    );
    write(
        "badges/remote/peer/project.json",
        json!({"schema":2,"project":"org/project","at":now/1000,"notes":1,"waiting_panes":[{"pane":"hc:t8"}]}),
    );
    write(
        "keychains.json",
        json!({"at":now/1000,"local":"fixture","rows":[{"host":"fixture","state":"unlocked","at":now/1000}]}),
    );
    let note = Note {
        host: "fixture".into(),
        project: Some("org/project".into()),
        title: "Review".into(),
        kind: "ask".into(),
        ..Default::default()
    };
    let store = Store {
        dir: root.join("notes"),
    };
    let note = store.add(note, now).unwrap();
    let mut reg = Registry {
        at_ms: now,
        ..Default::default()
    };
    let claim = json!({"schema":2,"host":"fixture","project":"org/project","pane":"hc:t7"});
    reg.entries
        .insert(vega_registry::uac_key("fixture", "org/project"), claim);
    let mut cache = Cache {
        machines: vec![json!({"name":"fixture","state":"connected"})],
        capacity: json!({"windows":[]}),
        ci: json!([]),
        sync: json!([{ "project":"org/project","state":"ok"}]),
        ..Default::default()
    };
    cache
        .sources
        .insert("capacity".into(), json!({"at_ms":now,"elapsed_ms":4}));
    cache.beads.insert("org/project".into(), json!({"open":2}));
    let first = cache.snapshot(&root, &reg);
    assert_eq!(first["attention"]["rows"].as_array().unwrap().len(), 2);
    assert_eq!(
        first["attention"]["rows"][1]["waiting_panes"][0]["pane"],
        "hc:peer/t8"
    );
    assert_eq!(
        first["machines"]["rows"][0]["keychain"]["state"],
        "unlocked"
    );
    assert_eq!(
        first["projects"]["org/project"]["asks"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(first["projects"]["org/project"]["beads"]["open"], 2);
    assert_eq!(first["projects"]["org/project"]["uac"][0]["pane"], "hc:t7");
    // Heartbeats do not invalidate material state, but errors do.
    let second = cache.snapshot(&root, &reg);
    assert_eq!(first["rev"], second["rev"]);
    let shared = Shared::default();
    shared.publish(second.clone());
    let result = shared
        .get(
            "attention.get",
            &json!({"host":"peer","project":"org/project"}),
        )
        .unwrap();
    assert_eq!(result["rows"].as_array().unwrap().len(), 1);
    assert!(result["age_ms"].is_number());
    assert!(result["rows"][0]["age_ms"].is_number());
    assert!(result["sources"]["capacity"]["age_ms"].is_number());
    assert!(shared.get("project.overview", &json!({})).is_err());
    assert!(shared.get("attention.get", &json!({"host":1})).is_err());
    assert!(shared
        .get("project.overview", &json!({"project":"missing"}))
        .is_err());
    assert_eq!(
        shared
            .get("project.overview", &json!({"project":"org/project"}))
            .unwrap()["sync"][0]["state"],
        "ok"
    );
    assert_eq!(
        shared.get("notes.list", &json!({})).unwrap()["rows"][0]["unread"],
        true
    );
    mark(
        &root,
        &shared,
        "notes.read",
        &json!({"upto":{"fixture":note.id}}),
    )
    .unwrap();
    assert!(!store.seen().is_unread(&note));
    assert!(!store.seen().is_cleared(&note)); // unresolved asks cannot be hidden
    assert!(mark(&root, &shared, "notes.clear", &json!({"upto":[]})).is_err());
    // A regular note can be hidden by this viewing host's watermark.
    let ordinary = store
        .add(
            Note {
                host: "fixture".into(),
                title: "Done".into(),
                ..Default::default()
            },
            now + 1,
        )
        .unwrap();
    shared.publish(cache.snapshot(&root, &reg));
    mark(&root, &shared, "notes.clear", &json!({})).unwrap();
    assert!(store.seen().is_cleared(&ordinary));
    shared.publish(cache.snapshot(&root, &reg));
    let socket = root.join("endpoint.sock");
    let inventory = vega_herdr::mux::inventory::Published::default();
    inventory.publish(vega_herdr::mux::inventory::snapshot(Vec::new()));
    let _server = crate::api::start_model_server(
        &socket,
        inventory.clone(),
        "fixture".into(),
        || ("local".into(), None, None),
        false,
        shared.clone(),
        root.clone(),
    )
    .unwrap();
    let mut client = vega_api::Client::connect(&socket).unwrap();
    let hello = client.call("hello", json!({})).unwrap();
    for method in [
        "attention.get",
        "attention.watch",
        "machines.get",
        "project.overview",
        "notes.list",
        "notes.read",
        "notes.clear",
        "notes.watch",
    ] {
        assert!(hello["methods"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m == method));
    }
    let attention = client
        .call("attention.watch", json!({"project":"org/project"}))
        .unwrap();
    assert_eq!(attention["sub"], 3);
    assert_eq!(attention["snapshot"]["schema"], 1);
    let notes = client.call("notes.watch", json!({})).unwrap();
    assert_eq!(notes["sub"], 4);
    client.call("inventory.watch", json!({})).unwrap();
    assert_eq!(
        client.call("machines.get", json!({})).unwrap()["rows"][0]["mux_backend"],
        "hc"
    );
    assert_eq!(
        client
            .call("notes.read", json!({"upto":{"fixture":ordinary.id}}))
            .unwrap()["cleared"],
        false
    );
    let mut changed = cache.snapshot(&root, &reg);
    changed["attention"]["rev"] = json!(100);
    changed["notes"]["rev"] = json!(100);
    shared.publish(changed.clone());
    changed["attention"]["rev"] = json!(101);
    changed["notes"]["rev"] = json!(101);
    shared.publish(changed);
    let mut next = vega_herdr::mux::inventory::snapshot(Vec::new());
    next.rev = "fixture-change".into();
    inventory.publish(next);
    let event = client.event().unwrap();
    assert_eq!(event.event, "attention.changed");
    assert_eq!(event.data["rev"], 101);
    let event = client.event().unwrap();
    assert_eq!(event.event, "inventory.changed");
    let event = client.event().unwrap();
    assert_eq!(event.event, "notes.changed");
    assert_eq!(event.data["rev"], 101);
    // Bad data reports its source and keeps good rows until their original expiry.
    fs::write(root.join("badges/v2/project.json"), "invalid").unwrap();
    let failed = cache.snapshot(&root, &reg);
    assert_eq!(failed["attention"]["rows"].as_array().unwrap().len(), 2);
    assert_eq!(failed["attention"]["errors"][0]["source"], "local");
    assert_ne!(failed["rev"], first["rev"]);
    for row in cache.attention.values_mut() {
        row["at"] = json!(now / 1000 - 61);
    }
    fs::remove_file(root.join("badges/remote/peer/project.json")).unwrap();
    let expired = cache.snapshot(&root, &reg);
    assert!(expired["attention"]["rows"].as_array().unwrap().is_empty());
    write_projection(&root.join("ui/state.json"), &expired).unwrap();
    assert_eq!(read(&root.join("ui/state.json")).unwrap(), expired);
    assert!(Shared::default().get("attention.get", &json!({})).is_err());
}
