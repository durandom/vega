use super::*;

const NOW: u64 = 100_000;
fn data(machine: &str, attention: &str) -> Value {
    let pane = if machine.is_empty() {
        "hc:t2".into()
    } else {
        format!("hc:{machine}/t2")
    };
    json!({"attention":{"rows":[{"project":"org/project","machine":machine,"at":NOW/1000,
        "waiting":1,"waiting_panes":[{"pane":pane,"attention":attention}]}]}})
}
fn terminal(address: &str, turn: u64, seen: Option<&str>) -> Terminal {
    let mut t = vega_herdr::mux::hc::terminal(&json!({"address":address,"state":"live",
        "status":{"app":"codex","state":"idle"},"turn":turn,"labels":{}}))
    .unwrap();
    if let Some(seen) = seen {
        t.meta.insert("herdr.seen".into(), seen.into());
    }
    t
}
fn focus(waiting: &mut Waiting, terminal: &str) {
    waiting
        .viewed(&json!({"terminal":terminal,"at":NOW}), NOW)
        .unwrap();
}
fn tick(waiting: &mut Waiting, data: &mut Value, terminal: Terminal) {
    waiting.tick(data, &[terminal], NOW);
}

#[test]
fn owner_qualified_hc_focus_dismisses_the_bare_local_waiter() {
    let owner = vega_herdr::state::post_host();
    for address in ["t2".to_string(), format!("{owner}/t2")] {
        for focused in [false, true] {
            let mut w = Waiting::default();
            let mut d = data("", "asking");
            tick(&mut w, &mut d, terminal(&address, 4, Some("4")));
            if focused {
                focus(&mut w, &format!("hc:{owner}/t2"));
            } else {
                focus(&mut w, &format!("hc:{owner}-other/t2"));
            }
            tick(&mut w, &mut d, terminal(&address, 4, Some("4")));
            tick(&mut w, &mut d, terminal(&address, 5, Some("4")));
            assert_eq!(w.next().is_some(), focused, "{address}");
        }
    }
}

#[test]
fn unseen_turns_focus_and_seen_between_samples_follow_the_legacy_rule() {
    for (machine, address) in [("", "t2"), ("peer", "peer/t2")] {
        for focused in [false, true] {
            let mut w = Waiting::default();
            let mut d = data(machine, "silent");
            tick(&mut w, &mut d, terminal(address, 4, Some("3")));
            tick(&mut w, &mut d, terminal(address, 5, Some("3")));
            assert!(w.next().is_none(), "unseen output leaves the hand");
            if focused {
                focus(&mut w, address);
            }
            tick(&mut w, &mut d, terminal(address, 5, Some("5")));
            assert!(w.next().is_none(), "viewing alone leaves the hand");
            // A missing seen label after viewing does not undo that observation.
            tick(&mut w, &mut d, terminal(address, 6, None));
            let action = w
                .next()
                .expect("seen increased even if focus was between samples");
            assert_eq!(action.key.1, machine);
            tick(&mut w, &mut d, terminal(address, 7, Some("5")));
            assert!(w.next().is_none(), "one pending action per episode");
            w.complete(&action, true);
            tick(&mut w, &mut d, terminal(address, 7, Some("5")));
            assert_eq!(d["attention"]["rows"][0]["waiting"], 0);
            assert!(d["attention"]["rows"][0]["waiting_panes"]
                .as_array()
                .unwrap()
                .is_empty());
            // Raw badges still containing the old waiter stay cleared.
            d = data(machine, "silent");
            tick(&mut w, &mut d, terminal(address, 8, Some("5")));
            assert!(w.next().is_none());
            assert_eq!(d["attention"]["rows"][0]["waiting"], 0);
            d["attention"]["rows"][0]["waiting_panes"] = json!([]);
            tick(&mut w, &mut d, terminal(address, 8, Some("5")));
            d = data(machine, "asking");
            focus(&mut w, address);
            tick(&mut w, &mut d, terminal(address, 9, Some("9")));
            tick(&mut w, &mut d, terminal(address, 10, Some("9")));
            assert!(w.next().is_some(), "a new source episode can wait again");
        }
    }
}

#[test]
fn already_seen_waiter_requires_the_ui_focus_fact() {
    for focused in [false, true] {
        let mut w = Waiting::default();
        let mut d = data("", "asking");
        if focused {
            focus(&mut w, "hc:t2");
        }
        tick(&mut w, &mut d, terminal("t2", 4, Some("4")));
        assert!(w.next().is_none());
        tick(&mut w, &mut d, terminal("t2", 5, Some("4")));
        assert_eq!(w.next().is_some(), focused);
    }
}

#[test]
fn missing_old_invalid_and_profile_inputs_never_clear_a_waiter() {
    for seen in [None, Some("3"), Some("NaN"), Some("inf")] {
        let mut w = Waiting::default();
        let mut d = data("", "asking");
        w.tick(&mut d, &[], NOW);
        focus(&mut w, "t2");
        tick(&mut w, &mut d, terminal("t2", 6, seen));
        tick(&mut w, &mut d, terminal("t2", 7, Some("4")));
        assert!(w.next().is_none(), "seen predates initial waiting turn");
    }
    let mut w = Waiting::default();
    let mut d = data("", "silent");
    let mut t = terminal("t2", 4, Some("4"));
    t.meta.insert("vega.window".into(), "profile".into());
    focus(&mut w, "t2");
    tick(&mut w, &mut d, t.clone());
    t.agent.as_mut().unwrap().turn = 5;
    tick(&mut w, &mut d, t);
    assert!(w.next().is_none());
}

#[test]
fn stale_rows_dialogs_failures_and_new_episodes() {
    let mut w = Waiting::default();
    let mut d = data("", "asking");
    focus(&mut w, "t2");
    tick(&mut w, &mut d, terminal("t2", 6, Some("6")));
    d["attention"]["rows"][0]["waiting_panes"][0]["attention"] = json!("input");
    tick(&mut w, &mut d, terminal("t2", 7, Some("6")));
    assert!(w.next().is_none(), "live input dialog stays");
    d["attention"]["rows"][0]["at"] = json!(NOW / 1000 - 61);
    tick(&mut w, &mut d, terminal("t2", 7, Some("6")));
    assert!(w.next().is_none(), "stale source stays");
    d = data("", "silent");
    focus(&mut w, "t2");
    tick(&mut w, &mut d, terminal("t2", 7, Some("7")));
    tick(&mut w, &mut d, terminal("t2", 8, Some("7")));
    let old = w.next().unwrap();
    w.complete(&old, false);
    tick(&mut w, &mut d, terminal("t2", 9, Some("7")));
    assert!(w.next().is_none(), "failure requires explicit retry");
    assert_eq!(d["attention"]["rows"][0]["waiting"], 1);
    w.reset();
    focus(&mut w, "t2");
    tick(&mut w, &mut d, terminal("t2", 9, Some("9")));
    w.complete(&old, true); // A late completion cannot clear a new episode.
    tick(&mut w, &mut d, terminal("t2", 10, Some("9")));
    assert!(w.next().is_some());
}

#[test]
fn viewed_is_bounded_validated_and_requires_existing_read_model_demand() {
    let shared = super::super::Shared::default();
    let valid = json!({"terminal":"t2","at":super::super::now_ms()});
    assert!(shared.viewed(&valid).is_err());
    shared.want(&json!({"client":"test","ttl_s":120})).unwrap();
    assert!(shared.viewed(&valid).is_ok());
    shared.want(&json!({"client":"test","ttl_s":0})).unwrap();
    assert!(shared.viewed(&valid).is_err());
    let mut w = Waiting::default();
    for params in [
        json!({"terminal":"bad","at":NOW}),
        json!({"terminal":"t2"}),
        json!({"terminal":"t2","at":NOW+30_001}),
    ] {
        assert!(w.viewed(&params, NOW).is_err());
    }
    w.viewed(&json!({"terminal":"t2","at":NOW-15_001}), NOW)
        .unwrap();
    assert!(w.focused.is_empty());
    for n in 0..200 {
        focus(&mut w, &format!("t{n}"));
    }
    assert_eq!(w.focused.len(), 128);
    // The existing writer never calls reconcile (inside build) without demand.
    let mut writer = super::super::ProjectionWriter::default();
    struct Output;
    impl super::super::worker::ProjectionOutput for Output {
        fn write(
            &mut self,
            _: super::super::worker::ProjectionFile,
            _: &Value,
        ) -> std::io::Result<()> {
            panic!("idle write")
        }
    }
    writer
        .tick(None, 0, NOW, || panic!("idle reconcile"), &mut Output)
        .unwrap();
}

#[test]
fn demand_revocation_discards_queued_dismissals_before_dispatch() {
    let shared = super::super::Shared::default();
    let queue = || {
        let mut waiting = shared.waiting.lock().unwrap();
        let mut d = data("", "silent");
        focus(&mut waiting, "t2");
        tick(&mut waiting, &mut d, terminal("t2", 4, Some("4")));
        tick(&mut waiting, &mut d, terminal("t2", 5, Some("4")));
        assert_eq!(waiting.pending.len(), 1);
    };
    queue();
    assert!(
        shared.next_dismissal().is_none(),
        "setting-off/idle path cannot dispatch"
    );
    shared.want(&json!({"client":"test","ttl_s":120})).unwrap();
    queue();
    shared.want(&json!({"client":"test","ttl_s":0})).unwrap();
    assert!(
        shared.next_dismissal().is_none(),
        "revocation cancels pending work"
    );
    shared.want(&json!({"client":"test","ttl_s":120})).unwrap();
    assert!(
        shared.next_dismissal().is_none(),
        "new demand cannot replay old work"
    );
    queue();
    assert!(
        shared.next_dismissal().is_some(),
        "active demand can dispatch"
    );
}

#[test]
fn viewed_api_accepts_registered_and_one_shot_clients_without_acknowledging_commands() {
    let root = tempfile::tempdir().unwrap();
    let socket = root.path().join("viewed.sock");
    let shared = super::super::Shared::default();
    let _server = crate::api::start_model_server(
        &socket,
        Published::default(),
        "fixture".into(),
        || ("local".into(), None, None),
        false,
        shared.clone(),
        root.path().into(),
    )
    .unwrap();
    let params = json!({"event":"viewed","terminal":"hc:t2","at":super::super::now_ms()});
    let mut client = vega_api::Client::connect(&socket).unwrap();
    assert!(client.call("ui.event", params.clone()).is_err());
    client.call("ui.want", json!({"ttl_s":120})).unwrap();
    assert!(client.call("ui.event", params.clone()).is_ok());
    client
        .call(
            "ui.register",
            json!({"kind":"test","host":"fixture","can":[]}),
        )
        .unwrap();
    assert!(client.call("ui.event", params.clone()).is_ok());
    let mut ack = params.clone();
    ack["request"] = json!(1);
    assert!(client.call("ui.event", ack).is_err());
    assert_eq!(shared.waiting.lock().unwrap().focused.len(), 1);
    client.call("ui.want", json!({"ttl_s":0})).unwrap();
    assert!(client.call("ui.event", params).is_err());
}

#[test]
fn legacy_dismiss_and_daemon_dismiss_are_idempotent_in_scratch() {
    use std::{fs, os::unix::fs::PermissionsExt, process::Command};
    let root = tempfile::tempdir().unwrap();
    let bin = root.path().join("bin");
    fs::create_dir(&bin).unwrap();
    // Remote transport is also a fake; it records the exact parent-host action.
    fs::write(bin.join("hc"), "#!/usr/bin/python3\nimport json,sys,os\nr=json.loads(sys.stdin.readline())\nopen(os.path.join(os.environ['HOME'],'remote.json'),'w').write(json.dumps(r))\nprint(json.dumps({'jsonrpc':'2.0','id':r['id'],'result':{'code':0,'signal':None,'stdout':'','stderr':'','ms':0,'truncated':False,'timed_out':False}}))\n").unwrap();
    fs::set_permissions(bin.join("hc"), fs::Permissions::from_mode(0o755)).unwrap();
    let out = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "read_model::waiting::tests::scratch_dismiss_fixture",
            "--nocapture",
        ])
        .env_clear()
        .env("HOME", root.path())
        .env("XDG_STATE_HOME", root.path().join("state"))
        .env("XDG_CONFIG_HOME", root.path().join("config"))
        .env("HC_SESSION", "waiting-test")
        .env("VEGA_WAITING_FIXTURE", "1")
        .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let request: Value =
        serde_json::from_slice(&fs::read(root.path().join("remote.json")).unwrap()).unwrap();
    assert_eq!(request["method"], "machine.exec");
    assert_eq!(request["params"]["on"], "peer");
    assert_eq!(
        request["params"]["argv"],
        json!(["vega", "mux", "dismiss", "hc:t2"])
    );
}

#[test]
fn scratch_dismiss_fixture() {
    if std::env::var_os("VEGA_WAITING_FIXTURE").is_none() {
        return;
    }
    use vega_herdr::state;
    for legacy_first in [false, true] {
        let pane = if legacy_first { "hc:t2" } else { "hc:t3" };
        state::save_parent_on(None, pane, "worker", "hc:t1");
        state::set_silent(None, pane, true);
        let done = state::Done {
            outcome: state::Outcome::Succeeded,
            summary: "ready".into(),
        };
        state::save_done(None, pane, &done);
        let parked = state::state_file_on("parked", None, pane).unwrap();
        std::fs::create_dir_all(parked.parent().unwrap()).unwrap();
        std::fs::write(&parked, "preserve park").unwrap();
        // owes() compares the brief's wall-clock stamp with the mtime of the
        // reply record. Linux stamps files from a coarse clock that can lag the
        // wall clock by some ms, so a reply in the same instant looks older.
        std::thread::sleep(std::time::Duration::from_millis(50));
        let action = Dismissal {
            key: ("org/project".into(), "".into(), pane.into()),
            generation: 1,
        };
        if legacy_first {
            state::dismiss(None, pane);
        }
        action.run().unwrap();
        if !legacy_first {
            state::dismiss(None, pane);
        }
        action.run().unwrap();
        assert!(!state::is_silent(None, pane));
        assert!(!state::owes(None, pane));
        assert_eq!(state::done_of(None, pane), Some(done));
        assert_eq!(std::fs::read_to_string(&parked).unwrap(), "preserve park");
    }
    Dismissal {
        key: ("org/project".into(), "peer".into(), "hc:peer/t2".into()),
        generation: 1,
    }
    .run()
    .unwrap();
}

#[test]
fn a_uac_question_is_never_a_child_dismissal() {
    for label_only in [true, false] {
        let mut w = Waiting::default();
        let mut d = data("", "asking");
        if !label_only {
            d["attention"]["rows"][0]["waiting_panes"][0]["uac"] = true.into();
        }
        for turn in 4..=6 {
            let mut t = terminal("t2", turn, Some("4"));
            if label_only {
                t.meta.insert("vega.role".into(), "uac".into());
            }
            focus(&mut w, "t2");
            tick(&mut w, &mut d, t);
        }
        assert!(w.next().is_none());
        assert_eq!(d["attention"]["rows"][0]["waiting"], 1);
    }
}
