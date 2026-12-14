use super::*;

#[test]
fn queue_bound_expiry_and_material_writes() {
    let mut queue = Queue::default();
    let mut writes = 0;
    queue
        .publish(|_| {
            writes += 1;
            Ok(())
        })
        .unwrap();
    assert_eq!(writes, 0);
    let mut receivers = Vec::new();
    for _ in 0..LIMIT {
        receivers.push(
            queue
                .insert(
                    &json!({"title":"fixture","body":"hello","class":"warning"}),
                    10,
                    100,
                )
                .unwrap()
                .1,
        );
    }
    assert_eq!(queue.pending.len(), LIMIT);
    assert_eq!(
        queue.insert(&json!({}), 10, 100).unwrap_err().code,
        "ui_unavailable"
    );
    let row = &queue.pending.values().next().unwrap().row;
    assert_eq!(row["text"], "hello");
    assert_eq!(row["class"], "warning");
    assert_eq!(row["expires_at_ms"], 100 + TTL_MS);
    for _ in 0..5 {
        queue
            .publish(|_| {
                writes += 1;
                Ok(())
            })
            .unwrap();
    }
    assert_eq!(writes, 1);
    queue.prune(10 + TTL_MS - 1);
    assert_eq!(queue.pending.len(), LIMIT);
    queue.prune(10 + TTL_MS);
    assert!(queue.pending.is_empty());
    for _ in 0..5 {
        queue
            .publish(|_| {
                writes += 1;
                Ok(())
            })
            .unwrap();
    }
    assert_eq!(writes, 2);
    assert!(receivers.iter_mut().all(|r| r.try_recv().is_err()));
    assert!(queue
        .insert(&json!({"class":"unknown"}), 5000, 5000)
        .is_err());
    assert!(queue
        .insert(&json!({"text":"x".repeat(4097)}), 5000, 5000)
        .is_err());
}

#[tokio::test]
async fn acknowledgement_removes_and_completes_only_live_ids() {
    let root = tempfile::tempdir().unwrap();
    let projection = Projection::new(root.path().into(), Default::default());
    let (id, reply) = projection
        .queue
        .lock()
        .unwrap()
        .insert(&json!({"title":"fixture"}), 0, 100)
        .unwrap();
    projection
        .write(&mut projection.queue.lock().unwrap())
        .unwrap();
    assert_eq!(
        projection.ack(&json!({"ids":[id]})).unwrap()["acknowledged"],
        1
    );
    assert_eq!(reply.await.unwrap().unwrap()["id"], id);
    let file = root.path().join("ui/toasts.json");
    let before = std::fs::metadata(&file).unwrap().modified().unwrap();
    assert_eq!(
        projection.ack(&json!({"ids":[id,"unknown"]})).unwrap()["acknowledged"],
        0
    );
    assert_eq!(
        std::fs::metadata(&file).unwrap().modified().unwrap(),
        before
    );
    let value: Value = serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
    assert!(value["toasts"].as_array().unwrap().is_empty());
    let (expired, reply) = projection
        .queue
        .lock()
        .unwrap()
        .insert(&json!({}), 0, 0)
        .unwrap();
    projection
        .queue
        .lock()
        .unwrap()
        .pending
        .get_mut(&expired)
        .unwrap()
        .until = 0;
    assert_eq!(
        projection.ack(&json!({"ids":[expired]})).unwrap()["acknowledged"],
        0
    );
    assert!(reply.await.is_err());
    assert!(projection.ack(&json!({"ids":vec!["x"; LIMIT+1]})).is_err());
    assert!(projection.ack(&json!({"ids":[5]})).is_err());
}

#[tokio::test]
async fn adapter_needs_switch_and_fresh_toast_reader() {
    let root = tempfile::tempdir().unwrap();
    let model = read_model::Shared::default();
    let registry = ui_registry::Registry::new(true, model.clone(), root.path().into());
    let call = || registry.route("ui.toast".into(), json!({"title":"fixture"}));
    assert_eq!(call().await.unwrap_err().code, "ui_unavailable");
    // Data reads and ordinary leases cannot turn on a toast consumer.
    let _ = model.request("attention.get", &json!({}));
    model.want(&json!({"client":"data","ttl_s":120})).unwrap();
    assert_eq!(call().await.unwrap_err().code, "ui_unavailable");
    model
        .want(&json!({"client":"status","ttl_s":120,"toast":true}))
        .unwrap();
    let disabled = ui_registry::Registry::new(false, model.clone(), root.path().into());
    assert_eq!(
        disabled
            .route("ui.toast".into(), json!({}))
            .await
            .unwrap_err()
            .code,
        "ui_unavailable"
    );
    model
        .want(&json!({"client":"status","ttl_s":0,"toast":true}))
        .unwrap();
    assert_eq!(call().await.unwrap_err().code, "ui_unavailable");
    assert!(!root.path().join("ui").exists());
}

#[tokio::test]
async fn fresh_reader_delivers_after_ack_and_missing_ack_expires() {
    let root = tempfile::tempdir().unwrap();
    let model = read_model::Shared::default();
    model.want(&json!({"ttl_s":120,"toast":true})).unwrap();
    let projection = Arc::new(Projection::new(root.path().into(), model));
    let request = tokio::spawn(projection.clone().deliver(json!({"title":"fixture"})));
    let id = loop {
        if let Some(id) = projection
            .queue
            .lock()
            .unwrap()
            .pending
            .keys()
            .next()
            .cloned()
        {
            break id;
        }
        tokio::task::yield_now().await;
    };
    assert!(
        !request.is_finished(),
        "writing alone must not count as delivery"
    );
    assert!(root.path().join("ui/toasts.json").exists());
    projection.ack(&json!({"ids":[id]})).unwrap();
    assert!(request.await.unwrap().is_ok());
    let result = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        projection.clone().deliver(json!({})),
    )
    .await
    .unwrap();
    assert_eq!(result.unwrap_err().code, "ui_unavailable");
    // The timer's blocking cleanup can complete just after the request deadline.
    tokio::time::timeout(std::time::Duration::from_secs(1), async {
        loop {
            if projection.queue.lock().unwrap().pending.is_empty() {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let value: Value =
        serde_json::from_slice(&std::fs::read(root.path().join("ui/toasts.json")).unwrap())
            .unwrap();
    assert!(value["toasts"].as_array().unwrap().is_empty());
}
