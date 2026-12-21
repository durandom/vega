use super::super::live_store::tests::{pending, start};
use super::*;

fn sample(left: f64, observed_at: Option<i64>) -> capacity::Sample {
    capacity::Sample {
        readings: vec![capacity::Reading {
            provider: "codex".into(),
            account_id: "account".into(),
            credits: None,
            resets: None,
            window: "week".into(),
            scope: capacity::Scope::Account,
            left,
            reset_at: None,
            runs_out_at: None,
            observed_at,
        }],
    }
}
fn world() -> (Store, Vec<Value>, Vec<Event>) {
    let store = Store::memory();
    let mut rows = vec![
        json!({"id":"a","status":"open","issue_type":"task","priority":1,"created_at":"2026-01-01T00:00:00Z","labels":[]}),
    ];
    let event = store
        .preview(intent::prepare("host/project", "a", intent::Action::Go, &rows, &[]).unwrap())
        .unwrap();
    rows[0]["labels"] = json!(["steer:go"]);
    store.applied(&event).unwrap();
    let events = store.events("host/project").unwrap();
    (store, rows, events)
}
#[test]
fn unrounded_fresh_codex_capacity_and_explicit_flagship_label_are_required() {
    assert!(headroom(&sample(19.999999, Some(100)), 100).is_err());
    assert_eq!(headroom(&sample(20.0, Some(100)), 100).unwrap(), 20.0);
    for (left, at, now) in [
        (50.0, None, 100),
        (50.0, Some(101), 100),
        (50.0, Some(1), 2000),
        (f64::NAN, Some(100), 100),
        (f64::INFINITY, Some(100), 100),
    ] {
        assert!(headroom(&sample(left, at), now).is_err());
    }
    assert!(headroom(&capacity::Sample::default(), 100).is_err());
    assert!(tier(&json!({"issue_type":"task","labels":[]}), "flagship").is_err());
    assert!(tier(&json!({"labels":["tier:flagship"]}), "flagship").is_ok());
    assert!(tier(&json!({"issue_type":"task","labels":[]}), "balanced").is_ok());
    assert!(tier(&json!({"labels":["tier:flagship"]}), "unknown").is_err());
}
#[test]
fn launch_requires_the_uac_claim_and_rechecks_inherited_hold_and_blockers() {
    let (store, mut rows, events) = world();
    let cap = sample(20.0, Some(100));
    assert!(launch_inputs(&rows, &events, "a", "owner/uac", "balanced", &cap, 100).is_err());
    rows[0]["status"] = json!("in_progress");
    rows[0]["assignee"] = json!("owner/uac");
    assert!(launch_inputs(&rows, &events, "a", "owner/uac", "balanced", &cap, 100).is_ok());
    assert!(launch_inputs(&rows, &events, "a", "someone-else", "balanced", &cap, 100).is_err());
    rows[0]["dependencies"] = json!([{"type":"blocks","depends_on_id":"missing"}]);
    assert!(launch_inputs(&rows, &events, "a", "owner/uac", "balanced", &cap, 100).is_err());
    rows[0]["dependencies"] = json!([]);
    rows.push(json!({"id":"parent","status":"open","issue_type":"epic","labels":[]}));
    rows[0]["parent"] = json!("parent");
    let hold = store
        .preview(
            intent::prepare(
                "host/project",
                "parent",
                intent::Action::Hold,
                &rows,
                &events,
            )
            .unwrap(),
        )
        .unwrap();
    rows[1]["labels"] = json!(["steer:hold"]);
    store.applied(&hold).unwrap();
    let events = store.events("host/project").unwrap();
    assert!(held_or_unknown(&rows, &events, "a")
        .unwrap_err()
        .message
        .contains("Hold"));
    assert!(launch_inputs(&rows, &events, "a", "owner/uac", "balanced", &cap, 100).is_err());
    assert!(held_or_unknown(&rows, &events, "missing").is_err());
}
#[test]
fn review_coalesces_revisions_and_withdraws_without_another_wake() {
    let (store, mut rows, events) = world();
    let first = review(&store, "host/project", "t1", &rows, &events, vec![], 1)
        .unwrap()
        .unwrap();
    let same = review(&store, "host/project", "t1", &rows, &events, vec![], 2)
        .unwrap()
        .unwrap();
    assert_eq!(first.sequence, same.sequence);
    assert_eq!(first.revision, same.revision);
    let sent = mail(&store, "host/project", 2).unwrap().unwrap();
    delivered(
        &store,
        "host/project",
        sent.sequence,
        &sent.revision,
        sent.attempt,
        "accepted",
        2,
    )
    .unwrap();
    rows[0]["priority"] = json!(0);
    let changed = review(&store, "host/project", "t1", &rows, &events, vec![], 3)
        .unwrap()
        .unwrap();
    assert_eq!(first.sequence, changed.sequence);
    assert_ne!(first.revision, changed.revision);
    assert!(mail(&store, "host/project", 3).unwrap().is_none());
    assert!(store
        .acknowledge(
            "host/project",
            first.sequence,
            &first.revision,
            start("a"),
            3
        )
        .is_err());
    rows[0]["status"] = json!("closed");
    assert!(
        review(&store, "host/project", "t1", &rows, &events, vec![], 4)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        store
            .request("host/project", Some(first.sequence))
            .unwrap()
            .unwrap()
            .state,
        "withdrawn"
    );
    assert!(mail(&store, "host/project", 1000).unwrap().is_none());
}
#[test]
fn only_confirmed_delivery_failure_retries_after_five_ten_twenty_minutes() {
    let store = Store::memory();
    let request = pending(&store, &["a"], 0);
    let mut previous = 0;
    let mut message_id = None;
    for (attempt, at) in [0, 300, 900, 2100].into_iter().enumerate() {
        if at > 0 {
            assert!(mail(&store, "host/project", at - 1).unwrap().is_none());
        }
        let sent = mail(&store, "host/project", at).unwrap().unwrap();
        assert_eq!(sent.sequence, request.sequence);
        assert_eq!(sent.revision, request.revision);
        if let Some(id) = &message_id {
            assert_eq!(&sent.id, id);
        } else {
            message_id = Some(sent.id.clone());
        }
        assert_eq!(sent.attempt, attempt + 1);
        assert!(at >= previous);
        delivered(
            &store,
            "host/project",
            sent.sequence,
            &sent.revision,
            sent.attempt,
            "failed",
            at,
        )
        .unwrap();
        previous = at;
    }
    assert!(mail(&store, "host/project", 100000).unwrap().is_none());
    for evidence in ["unknown", "accepted"] {
        let store = Store::memory();
        pending(&store, &["a"], 0);
        let sent = mail(&store, "host/project", 0).unwrap().unwrap();
        delivered(
            &store,
            "host/project",
            sent.sequence,
            &sent.revision,
            sent.attempt,
            evidence,
            0,
        )
        .unwrap();
        assert!(mail(&store, "host/project", 300).unwrap().is_none());
        assert!(mail(&store, "host/project", 100000).unwrap().is_none());
    }
}
#[test]
fn acks_consume_canonical_events_and_reservations_match_work_selection() {
    let (store, rows, events) = world();
    let signal = Signal::now(
        "host/project",
        Kind::SentinelDone,
        "worker",
        "authoritative-done",
    );
    let request = review(
        &store,
        "host/project",
        "t1",
        &rows,
        &events,
        vec![signal.clone()],
        1,
    )
    .unwrap()
    .unwrap();
    assert!(
        mail(&store, "host/project", 1).unwrap().is_none(),
        "existing done mail already wakes the UAC"
    );
    assert!(!request.missing_ack);
    assert!(
        review(
            &store,
            "host/project",
            "t1",
            &rows,
            &events,
            vec![signal.clone()],
            601
        )
        .unwrap()
        .unwrap()
        .missing_ack
    );
    let ack = store
        .acknowledge(
            "host/project",
            request.sequence,
            &request.revision,
            start("a"),
            602,
        )
        .unwrap();
    assert!(store.seen_live_signal("host/project", &signal.id).unwrap());
    let selected = qualified(&store, "host/project", &rows, &events).unwrap();
    assert!(selected.qualified.is_empty());
    assert_eq!(selected.tickets["a"]["eligible"], false);
    assert!(review(
        &store,
        "host/project",
        "t1",
        &rows,
        &events,
        vec![signal],
        603
    )
    .unwrap()
    .is_none());
    let work=super::super::project_board("host/project",&[vec![json!({"id":"tracker","status":"open","issue_type":"epic","labels":["uac-tracker"]})],rows.clone()].concat(),Some("a"),603,&events,Some(selected)).unwrap();
    assert_eq!(work["qualified"], false);
    assert!(work["selection_reasons"]
        .as_array()
        .unwrap()
        .iter()
        .any(|r| r.as_str().unwrap_or("").contains("Unsettled dispatch")));
    assert_eq!(
        store
            .dispatch("host/project", ack.dispatch.as_deref().unwrap())
            .unwrap()
            .phase,
        "reserved"
    );
}

#[test]
fn acknowledged_refusal_stays_quiet_until_authoritative_work_changes() {
    let (store, mut rows, events) = world();
    let first = review(&store, "host/project", "t1", &rows, &events, vec![], 1)
        .unwrap()
        .unwrap();
    store
        .acknowledge(
            "host/project",
            first.sequence,
            &first.revision,
            Ack {
                action: "refuse".into(),
                bead: None,
                tier: None,
                reason: Some("reviewed".into()),
                dispatch: None,
            },
            2,
        )
        .unwrap();
    assert!(
        review(&store, "host/project", "t1", &rows, &events, vec![], 301)
            .unwrap()
            .is_none()
    );
    rows[0]["priority"] = json!(0);
    let next = review(&store, "host/project", "t1", &rows, &events, vec![], 601)
        .unwrap()
        .unwrap();
    assert!(next.sequence > first.sequence);
}
