use super::*;
use crate::model::{Model, View};
use std::{
    io::{BufRead, BufReader, Write},
    os::unix::net::{UnixListener, UnixStream},
};

type Peer = BufReader<UnixStream>;
fn request(peer: &mut Peer) -> Value {
    let mut line = String::new();
    peer.read_line(&mut line).unwrap();
    serde_json::from_str(&line).unwrap()
}
fn reply(peer: &mut Peer, request: &Value, value: Value) {
    writeln!(
        peer.get_mut(),
        "{}",
        json!({"id":request["id"],"result":value})
    )
    .unwrap();
}
fn emit(peer: &mut Peer, event: &str, sub: u64, data: Value) {
    writeln!(
        peer.get_mut(),
        "{}",
        json!({"event":event,"sub":sub,"data":data})
    )
    .unwrap();
}
fn snapshot() -> Value {
    json!({"schema":1,"rev":"first","terminals":[
        {"id":{"backend":"hc","machine":null,"id":"t7"},"name":"worker","state":"Live","agent":{"kind":"codex","status":"working"}},
        {"id":{"backend":"rex","machine":null,"id":"block:fixture"},"name":"rex worker","state":"Live","agent":null},
        {"id":{"backend":"hc","machine":"remote","id":"t8"},"name":"remote worker","state":"Live","agent":null}
    ]})
}
fn attention() -> Value {
    json!({"rev":"a","rows":[{"host":"fixture","machine":"","project":"org/project","decisions":1,"notes":2,"waiting_panes":[{"pane":"hc:t7","attention":"asking"}],"decision_texts":[{"question":"Review?"}]}]})
}
fn bootstrap(peer: &mut Peer, inventory_error: bool) {
    bootstrap_capabilities(peer, inventory_error, [false; 2], None, "fixture");
}
fn bootstrap_capabilities(
    peer: &mut Peer,
    inventory_error: bool,
    watches: [bool; 2],
    host: Option<&str>,
    registered_host: &str,
) {
    let mut methods = vec![
        "hello",
        "ui.register",
        "inventory.watch",
        "attention.watch",
        "notes.watch",
    ];
    if watches[0] {
        methods.push("health.watch");
    }
    if watches[1] {
        methods.push("machines.watch");
    }
    if !watches[0] {
        methods.push("health");
    }
    if !watches[1] {
        methods.push("machines.get");
    }
    for method in methods {
        let req = request(peer);
        assert_eq!(req["method"], method);
        let value = match method {
            "hello" => {
                let methods: Vec<_> = vega_api::METHODS
                    .iter()
                    .copied()
                    .filter(|m| {
                        (*m != "health.watch" || watches[0])
                            && (*m != "machines.watch" || watches[1])
                    })
                    .collect();
                let mut hello = json!({"schema":1,"version":"fixture","methods":methods});
                if let Some(host) = host {
                    hello["host"] = json!(host);
                }
                hello
            }
            "ui.register" => {
                assert_eq!(
                    req["params"],
                    json!({"kind":"tui","host":registered_host,"can":["toast"]})
                );
                json!({"ui":1,"sub":2})
            }
            "inventory.watch" if inventory_error => {
                writeln!(peer.get_mut(), "{}", json!({"id":req["id"],"error":{"code":"inventory_unavailable","message":"not yet","hint":"retry"}})).unwrap();
                continue;
            }
            "inventory.watch" => json!({"sub":1,"snapshot":snapshot()}),
            "attention.watch" => json!({"sub":3,"snapshot":attention()}),
            "notes.watch" => {
                json!({"sub":4,"snapshot":{"rev":"n","rows":[{"host":"fixture","id":1,"unread":true,"title":"Review result","project":"org/project"}]}})
            }
            "health" | "health.watch" => {
                let health = json!({"version":"fixture","mux":"connected","broker":"local","inventory_age_ms":0,"last_loop_ms":2});
                if watches[0] {
                    json!({"sub":6,"snapshot":health})
                } else {
                    health
                }
            }
            "machines.get" | "machines.watch" => {
                let machines = json!({"rows":[{"name":"fixture","label":"F","mux_backend":"hc","state":"connected","vegad":"running","paused":false,"keychain":{"state":"unknown"}}]});
                if watches[1] {
                    json!({"sub":5,"snapshot":machines})
                } else {
                    machines
                }
            }
            _ => unreachable!(),
        };
        reply(peer, &req, value);
    }
}
fn listener() -> (tempfile::TempDir, PathBuf, UnixListener) {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("vegad.sock");
    let listener = UnixListener::bind(&path).unwrap();
    (root, path, listener)
}
fn accept(listener: &UnixListener) -> Peer {
    let (stream, _) = listener.accept().unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    BufReader::new(stream)
}
fn apply(model: &mut Model, update: Update) {
    match update {
        Update::Connected(_) => model.connected = true,
        Update::Disconnected => {
            model.disconnected();
        }
        Update::Section(section, value) => {
            model.replace(section, value);
        }
        Update::Failed(section, error) => {
            model.failed(section, error);
        }
        Update::Status(s) => model.status = s,
        Update::Toast { message, .. } => model.status = message,
    }
}

#[test]
fn scratch_endpoint_snapshots_updates_focus_human_and_deferred_toast_receipt() {
    let (_root, path, listener) = listener();
    let peer = thread::spawn(move || {
        let mut peer = accept(&listener);
        bootstrap(&mut peer, false);
        let mut inventory = snapshot();
        inventory["terminals"][0]["name"] = json!("renamed");
        emit(&mut peer, "inventory.changed", 1, inventory);
        emit(&mut peer, "attention.changed", 3, attention());
        emit(&mut peer, "notes.changed", 4, json!({"rows":[]}));
        emit(&mut peer, "heartbeat", 0, json!({}));
        emit(
            &mut peer,
            "ui.toast",
            2,
            json!({"request":42,"title":"Ready","body":"Review"}),
        );
        // Human reply interleaves with events; Client must preserve them all.
        let req = request(&mut peer);
        assert_eq!(req["params"], json!({"event":"human","at":123}));
        reply(&mut peer, &req, json!({"ok":true}));
        let req = request(&mut peer);
        assert_eq!(req["method"], "ui.focus");
        assert_eq!(req["params"]["terminal"], "hc:t7");
        writeln!(peer.get_mut(), "{}", json!({"id":req["id"],"error":{"code":"ui_unavailable","message":"no focus UI","hint":"open a UI"}})).unwrap();
        let req = request(&mut peer);
        assert_eq!(req["method"], "ui.focus");
        reply(&mut peer, &req, json!({"ok":true}));
        let req = request(&mut peer);
        assert_eq!(req["params"]["error"]["code"], "ui_unavailable");
        reply(&mut peer, &req, json!({"ok":true}));
        // There is no automatic toast receipt from receiving an event.
        let req = request(&mut peer);
        assert_eq!(req["params"], json!({"event":"done","request":42}));
        reply(&mut peer, &req, json!({"ok":true}));
    });
    let (tx, rx) = mpsc::channel();
    let mut session = Session::open(&path, Some("fixture"), tx).unwrap();
    let mut model = Model::default();
    for update in rx.try_iter() {
        apply(&mut model, update);
    }
    assert!(model.connected);
    assert_eq!(model.rows().len(), 2, "remote terminals are excluded");
    assert_eq!(
        model.rows()[0].cells,
        ["hc:t7", "codex", "worker", "working", "asking"]
    );
    model.filter = "WORKER".into();
    assert_eq!(model.rows().len(), 2);
    model.filter = "codex".into();
    assert_eq!(model.rows().len(), 1);
    model.filter.clear();
    // A receipt/focus left in the UI queue by an earlier connection must
    // never apply to an identically numbered request on this connection.
    session
        .command(Command::ToastDone {
            epoch: 0,
            request: 42,
            shown: true,
        })
        .unwrap();
    session
        .command(Command::Focus {
            epoch: 0,
            terminal: "hc:t7".into(),
        })
        .unwrap();
    session.command(Command::Human(123)).unwrap();
    for _ in 0..5 {
        session.tick().unwrap();
    }
    let updates: Vec<_> = rx.try_iter().collect();
    assert_eq!(updates.len(), 4, "heartbeat does not redraw");
    assert!(matches!(
        updates.last(),
        Some(Update::Toast { request: 42, .. })
    ));
    for update in updates {
        apply(&mut model, update);
    }
    assert_eq!(model.rows()[0].cells[2], "renamed");
    assert_eq!(model.status, "Ready: Review");
    model.switch(View::Notes);
    assert!(model.rows().is_empty());
    session
        .command(Command::Focus {
            epoch: session.epoch,
            terminal: "hc:t7".into(),
        })
        .unwrap();
    assert!(matches!(rx.recv().unwrap(), Update::Status(s) if s.contains("ui_unavailable")));
    session
        .command(Command::Focus {
            epoch: session.epoch,
            terminal: "hc:t7".into(),
        })
        .unwrap();
    assert!(matches!(rx.recv().unwrap(), Update::Status(s) if s == "focus hc:t7: done"));
    session
        .command(Command::ToastDone {
            epoch: session.epoch,
            request: 43,
            shown: false,
        })
        .unwrap();
    session
        .command(Command::ToastDone {
            epoch: session.epoch,
            request: 42,
            shown: true,
        })
        .unwrap();
    peer.join().unwrap();
    assert!(session.tick().is_err());
    model.disconnected();
    assert!(model.sections.iter().all(Value::is_null));
    assert_eq!(model.health(), "vegad not reachable");
}

#[test]
fn retries_only_failed_watch_and_refreshes_unwatched_sections_on_schedule() {
    let (_root, path, listener) = listener();
    let peer = thread::spawn(move || {
        let mut peer = accept(&listener);
        bootstrap(&mut peer, true);
        for method in ["inventory.watch", "health", "health", "machines.get"] {
            let req = request(&mut peer);
            assert_eq!(req["method"], method);
            let value = if method == "inventory.watch" {
                json!({"sub":1,"snapshot":snapshot()})
            } else {
                json!({})
            };
            reply(&mut peer, &req, value);
        }
    });
    let (tx, rx) = mpsc::channel();
    let mut s = Session::open(&path, Some("fixture"), tx).unwrap();
    assert!(rx
        .try_iter()
        .any(|u| matches!(u, Update::Failed(Section::Inventory, _))));
    let now = Instant::now();
    s.refresh(now).unwrap(); // No reads or re-subscriptions before due.
    s.refresh(now + Duration::from_secs(6)).unwrap();
    s.refresh(now + Duration::from_secs(61)).unwrap();
    assert_eq!(s.watches, [true, true, true, false, false]);
    peer.join().unwrap();
}

#[test]
fn worker_reconnects_with_fresh_snapshots_and_unregisters_on_stop() {
    let (_root, path, listener) = listener();
    let peer = thread::spawn(move || {
        let mut first = accept(&listener);
        bootstrap(&mut first, false);
        drop(first);
        let mut second = accept(&listener);
        bootstrap(&mut second, false);
        let mut line = String::new();
        match second.read_line(&mut line) {
            Ok(0) => {}
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::ConnectionReset | io::ErrorKind::BrokenPipe
                ) => {}
            other => panic!("expected unregister by disconnect: {other:?} {line}"),
        }
    });
    let (commands, updates) = spawn(path, Some("fixture".into()));
    let mut connections = 0;
    let mut snapshots = 0;
    let mut disconnected = false;
    while snapshots < 2 {
        match updates.recv_timeout(Duration::from_secs(4)).unwrap() {
            Update::Connected(_) => connections += 1,
            Update::Disconnected => disconnected = true,
            Update::Section(Section::Machines, _) => snapshots += 1,
            _ => {}
        }
    }
    assert_eq!(connections, 2);
    assert!(disconnected);
    commands.send(Command::Stop).unwrap();
    peer.join().unwrap();
}

#[test]
fn capabilities_choose_watches_or_legacy_reads_and_hello_labels_registration() {
    for watches in [[true, true], [true, false], [false, true], [false, false]] {
        for explicit in [None, Some("manual")] {
            let (_root, path, listener) = listener();
            // Old hello has neither new watches nor identity.
            let identity = if watches == [false, false] {
                None
            } else {
                Some("api-host")
            };
            let expected = explicit.or(identity).unwrap_or("local");
            let peer = thread::spawn(move || {
                let mut peer = accept(&listener);
                bootstrap_capabilities(&mut peer, false, watches, identity, expected);
                if watches[0] {
                    emit(
                        &mut peer,
                        "health.changed",
                        6,
                        json!({"broker":"unavailable","mux":"connected"}),
                    );
                }
                if watches[1] {
                    emit(
                        &mut peer,
                        "machines.changed",
                        5,
                        json!({"rows":[{"name":"new-host"}]}),
                    );
                }
                for (watch, method) in watches.into_iter().zip(["health", "machines.get"]) {
                    if !watch {
                        let req = request(&mut peer);
                        assert_eq!(req["method"], method);
                        let value = if method == "health" {
                            json!({"broker":"unavailable","mux":"connected"})
                        } else {
                            json!({"rows":[{"name":"new-host"}]})
                        };
                        reply(&mut peer, &req, value);
                    }
                }
                let req = request(&mut peer);
                assert_eq!(
                    req["method"], "ui.event",
                    "no timed reads for advertised watches"
                );
                reply(&mut peer, &req, json!({"ok":true}));
            });
            let (tx, rx) = mpsc::channel();
            let mut s = Session::open(&path, explicit, tx).unwrap();
            let mut model = Model::default();
            for update in rx.try_iter() {
                apply(&mut model, update);
            }
            model.switch(View::Machines);
            assert_eq!(model.rows()[0].id, "fixture");
            assert!(model.health().contains("broker local"));
            s.refresh(Instant::now() + Duration::from_secs(61)).unwrap();
            // call queues interleaved change events, then a tick consumes each.
            s.command(Command::Human(123)).unwrap();
            for _ in 0..watches.into_iter().filter(|w| *w).count() {
                s.tick().unwrap();
            }
            for update in rx.try_iter() {
                apply(&mut model, update);
            }
            assert_eq!(model.rows()[0].id, "new-host");
            assert!(model.health().contains("broker unavailable"));
            peer.join().unwrap();
        }
    }
}
