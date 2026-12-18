use super::*;

#[test]
fn quiet_attention_uses_durable_evidence_and_item_identity() {
    const CHILD: &str = "VEGA_QUIET_ATTENTION_TEST";
    if env::var_os(CHILD).is_none() {
        let dir = tempfile::tempdir().unwrap();
        let out = std::process::Command::new(env::current_exe().unwrap())
            .args([
                "--exact",
                "quiet_attention_test::quiet_attention_uses_durable_evidence_and_item_identity",
                "--nocapture",
            ])
            .env_clear()
            .env("HOME", dir.path())
            .env("XDG_STATE_HOME", dir.path())
            .env("PATH", "/usr/bin:/bin")
            .env("VEGA_POST_HOST", "fixture")
            .env(CHILD, "1")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        return;
    }
    let mut sup = Supervisor::default();
    let mut d = Delivery::default();
    for pane in ["t2", "t3"] {
        st::save_parent_on(None, pane, "child", "t1");
        st::save_mode(None, pane, "child", st::Mode::Headless);
        st::save_silence(None, pane, &st::Silence::default());
        d.status(pane, "idle");
        sup.observe(pane, "idle", false);
    }
    d.status("t1", "idle");
    sup.snapshot_backend([&"t2".to_string(), &"t3".to_string(), &"t1".to_string()]);
    let initial = due_wakes(&mut sup, &d, None).remove("t1").unwrap().1;
    assert_eq!(initial.len(), 2);
    sup.woke("t1", &initial);
    assert!(due_wakes(&mut sup, &d, None).is_empty());
    for pane in ["t2", "t3"] {
        for outcome in [st::Outcome::Succeeded, st::Outcome::Failed] {
            st::save_done(
                None,
                pane,
                &st::Done {
                    outcome,
                    summary: "reported".into(),
                },
            );
            let set = attentions(&sup, &d, None).remove("t1").unwrap().visible;
            assert!(!set.iter().any(|(p, _)| p == pane), "reported {pane}");
        }
        st::settle(None, pane);
        st::save_silence(None, pane, &st::Silence::default());
        let target = vega_ci_watch::Target::pr("github.com", "team/repo", 1);
        assert!(vega_ci_watch::store::add_watch(
            &vega_ci_watch::store::Watch {
                target: target.clone(),
                pane: pane.into(),
                since: 1
            }
        ));
        assert!(!attentions(&sup, &d, None)["t1"]
            .visible
            .iter()
            .any(|(p, _)| p == pane));
        vega_ci_watch::store::remove_watch(&target, pane);
        let review = vega_gate::state::Review::from_json(&serde_json::json!({
            "backend":"hc", "pane":"t99", "author_pane":pane, "repo":"/r", "clone":"/c", "started_at":vega_ci_watch::unix_now(), "timeout_secs":60
        })).unwrap();
        review.save().unwrap();
        assert!(!attentions(&sup, &d, None)["t1"]
            .visible
            .iter()
            .any(|(p, _)| p == pane));
        let mut expired = review.clone();
        expired.started_at -= 120;
        expired.save().unwrap();
        assert!(attentions(&sup, &d, None)["t1"]
            .visible
            .iter()
            .any(|(p, _)| p == pane));
        vega_gate::state::remove("t99");
        st::save_park(
            None,
            pane,
            &st::Park {
                held: false,
                bead: "decision".into(),
                title: "hold".into(),
                dir: "/r".into(),
                bd: "bd".into(),
                closed: false,
            },
        );
        assert!(!attentions(&sup, &d, None)["t1"]
            .visible
            .iter()
            .any(|(p, _)| p == pane));
        let mut hold = st::park_of(None, pane).unwrap();
        hold.held = true;
        hold.bead.clear();
        hold.bd = "must-not-run".into();
        st::save_park(None, pane, &hold);
        let mut failing = HashSet::new();
        check_parks(&mut failing);
        assert!(failing.is_empty(), "a hold never polls bd");
        d.status(pane, "blocked");
        assert!(!attentions(&sup, &d, None)["t1"]
            .visible
            .iter()
            .any(|(p, _)| p == pane));
        d.status(pane, "idle");
        assert!(st::unpark(None, pane));
        assert!(attentions(&sup, &d, None)["t1"]
            .visible
            .iter()
            .any(|(p, _)| p == pane));
        st::save_park(None, pane, &hold);
        st::settle(None, pane); // New parent work resumes held children too.
        assert!(st::park_of(None, pane).is_none());
        st::save_silence(None, pane, &st::Silence::default());
    }
    // kill/rm is proven absence in hc; native notes own those exits.
    sup.gone("t2");
    let set = attentions(&sup, &d, None).remove("t1").unwrap().visible;
    assert_eq!(set.len(), 1);
    assert_eq!(set.iter().next().unwrap().0, "t3");
    // An equally-sized set with a different item is a new actionable wake.
    sup.woke("t1", &set);
    st::save_done(
        None,
        "t3",
        &st::Done {
            outcome: st::Outcome::Succeeded,
            summary: "done".into(),
        },
    );
    sup.observe("t2", "idle", false);
    let changed = due_wakes(&mut sup, &d, None).remove("t1").unwrap().1;
    assert_eq!(changed.len(), 1);
    assert_eq!(receipt_pane(&changed.iter().next().unwrap().0), "t2");
    sup.woke("t1", &changed);
    assert!(due_wakes(&mut sup, &d, None).is_empty());
    assert!(wake_line("1 sentinel needs you", 0).contains("≤10 words"));
    assert!(wake_line("1 sentinel needs you", 2).contains("≤10 words"));
}

#[test]
fn silent_reports_are_handled_per_parent_even_across_incomplete_snapshots() {
    const CHILD: &str = "VEGA_HANDLED_REPORT_TEST";
    let Ok(group) = env::var(CHILD) else {
        for inbox_only in [false, true] {
            for group in [false, true] {
                let dir = tempfile::tempdir().unwrap();
                let out = std::process::Command::new(env::current_exe().unwrap())
                    .args([
                        "--exact",
                        "quiet_attention_test::silent_reports_are_handled_per_parent_even_across_incomplete_snapshots",
                        "--nocapture",
                    ])
                    .env_clear()
                    .env("HOME", dir.path())
                    .env("XDG_STATE_HOME", dir.path())
                    .env("PATH", "/usr/bin:/bin")
                    .env("VEGA_POST_HOST", "fixture")
                    .env("VEGA_POST_INBOX_ONLY", if inbox_only { "fixture" } else { "" })
                    .env(CHILD, group.to_string())
                    .output()
                    .unwrap();
                assert!(
                    out.status.success(),
                    "inbox_only={inbox_only} group={group}\n{}\n{}",
                    String::from_utf8_lossy(&out.stdout),
                    String::from_utf8_lossy(&out.stderr)
                );
            }
        }
        return;
    };
    let group = group == "true";
    let claim = |project: &str, owner: Option<&str>| {
        let file = st::project_file("uac", project).unwrap();
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let data = serde_json::json!({"schema":2, "project":project, "pane":"t1",
            "host":"fixture", "at":1, "group":owner});
        std::fs::write(file, data.to_string()).unwrap();
    };
    let primary = "github.com/team/coord";
    claim(primary, None);
    if group {
        claim("github.com/team/member", Some(primary));
    }
    assert_eq!(st::project_uac_records().len(), if group { 2 } else { 1 });
    let registry = (!st::is_inbox_only("fixture")).then(vega_registry::View::default);
    let view = registry.as_ref();
    let mut sup = Supervisor::default();
    let mut d = Delivery::default();
    d.status("t1", "idle");
    let silent = |pane, last: &str| {
        st::save_silence(
            None,
            pane,
            &st::Silence {
                last: last.to_string(),
                ..Default::default()
            },
        );
    };
    for pane in ["t2", "t3"] {
        st::save_parent_on(None, pane, "child", "t1");
        st::save_mode(None, pane, "child", st::Mode::Headless);
        d.status(pane, "idle");
        sup.observe(pane, "idle", false);
    }
    silent("t2", "ready");
    let due = |sup: &mut Supervisor, d: &Delivery| due_wakes(sup, d, view).remove("t1");
    let delivered = |sup: &mut Supervisor, d: &Delivery| {
        let (summary, seen) = due(sup, d).expect("a new report");
        sup.woke("t1", &seen);
        save_woke("t1", &seen);
        assert!(due(sup, d).is_none());
        summary
    };
    // A held or failed notification must still be due next time.
    assert!(due(&mut sup, &d).is_some());
    delivered(&mut sup, &d);
    let file = st::state_file_on("woke", None, "t1").unwrap();
    assert!(!std::fs::read_to_string(&file).unwrap().contains("ready"));
    // Upgrading from a pane-only receipt should not repeat an old report.
    std::fs::write(&file, "t2 silent\n").unwrap();
    sup = Supervisor::default();
    assert!(due(&mut sup, &d).is_none());
    d.status("t2", "working");
    assert!(due(&mut sup, &d).is_none());
    d.status("t2", "idle");
    assert!(
        due(&mut sup, &d).is_none(),
        "unchanged silent report woke again"
    );

    // Another wake while t2 is missing must not erase its receipt on disk.
    sup.snapshot_backend([&"t1".to_string(), &"t3".to_string()]);
    silent("t3", "also ready");
    assert!(delivered(&mut sup, &d).starts_with("1 sentinel"));
    sup = Supervisor::default();
    sup.snapshot_backend([&"t1".to_string(), &"t2".to_string(), &"t3".to_string()]);
    assert!(due(&mut sup, &d).is_none());
    silent("t2", "new result");
    delivered(&mut sup, &d);
    // A new brief with the same final output is a different task.
    let brief = st::state_file_on("briefs", None, "t2").unwrap();
    std::fs::write(brief, "42").unwrap();
    delivered(&mut sup, &d);
    for outcome in [st::Outcome::Succeeded, st::Outcome::Failed] {
        st::save_done(
            None,
            "t2",
            &st::Done {
                outcome,
                summary: "finished".into(),
            },
        );
        assert!(due(&mut sup, &d).is_none(), "done has its own mail");
    }
    d.mail("t1", delivery::Sender::Other);
    assert_eq!(d.candidates(false), ["t1"]);
}
