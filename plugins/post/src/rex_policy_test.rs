//! All automatic routes must keep pending mail without issuing any terminal input.
#[path = "../../../crates/vega-herdr/tests/fixtures/rex/cli.rs"]
mod fixture;
use crate::{
    delivery::{Decision, Delivery, Sender},
    terminals,
};
use fixture::{Fixture, BLOCK};
use serde_json::json;

#[test]
fn snapshots_only_decide_about_the_selected_backend_and_local_owner() {
    use crate::{st, Jobs, Supervisor};
    const CHILD: &str = "VEGA_SNAPSHOT_AUTHORITY_TEST";
    if std::env::var_os(CHILD).is_none() {
        for backend in ["hc", "rex"] {
            let f = Fixture::new();
            if backend == "hc" {
                std::fs::remove_file(f.root().join("config/vega/mux.toml")).unwrap();
            }
            let out = f.command(std::env::current_exe().unwrap().to_str().unwrap())
                .args(["--exact", "rex_policy_test::snapshots_only_decide_about_the_selected_backend_and_local_owner", "--nocapture"])
                .env(CHILD, backend)
                .output().unwrap();
            assert!(out.status.success(), "{backend}: {}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
            assert!(f.requests().is_empty(), "snapshot policy needs no server calls");
            f.assert_no_input();
        }
        return;
    }
    let backend = std::env::var(CHILD).unwrap();
    let foreign_rex = BLOCK.replacen("rex:", "rex:peer/", 1);
    let panes = ["t2", "peer/t3", BLOCK, &foreign_rex];
    let mut jobs = Jobs::spawn(true);
    let mut d = Delivery::default();
    let mut sup = Supervisor::default();
    for pane in panes {
        st::save_parent_on(None, pane, "child", "t1");
        jobs.waiting.status(pane, "blocked", 1);
        jobs.live.lock().unwrap().panes.insert(pane.into());
        d.mail(pane, Sender::Other);
        sup.observe(pane, "idle", false);
    }
    // A separate machine namespace is also outside the local snapshot.
    st::save_parent_on(Some("peer"), "t9", "remote-child", "t1");
    assert_eq!(st::children().len(), 5);
    let selected = if backend == "hc" { "t2" } else { BLOCK };
    jobs.snapshot(Default::default(), &mut d, &mut sup);
    assert_eq!(sup.alive(selected), Some(false));
    assert!(!d.has_mail(selected));
    assert!(!jobs.waiting.panes.contains_key(selected));
    let children = st::children();
    assert_eq!(children.len(), 4);
    assert!(children.iter().any(|c| c.machine.as_deref() == Some("peer") && c.pane == "t9"));
    for pane in panes.into_iter().filter(|p| *p != selected) {
        assert_eq!(sup.alive(pane), None, "snapshot has no authority over {pane}");
        assert!(d.has_mail(pane), "mail retained for {pane}");
        assert!(jobs.waiting.panes.contains_key(pane), "wait retained for {pane}");
        assert!(jobs.live.lock().unwrap().panes.contains(pane), "CI liveness retained for {pane}");
        assert!(children.iter().any(|c| c.machine.is_none() && c.pane == pane), "parent record retained for {pane}");
    }
}
#[test]
fn no_guarded_idle_send_means_no_automatic_pointer_in_any_status() {
    const CHILD: &str = "VEGA_REX_POINTER_POLICY_TEST";
    if std::env::var_os(CHILD).is_some() {
        for status in ["idle", "done", "working", "blocked", "unknown"] {
            for sender in [Sender::Other, Sender::Parent, Sender::Urgent] {
                let mut d = Delivery::default();
                d.status(BLOCK, status);
                d.mail(BLOCK, sender);
                assert!(matches!(d.decide(BLOCK, 1, 0), Decision::Wait(_)));
                assert!(d.has_mail(BLOCK));
                assert_eq!(
                    crate::notify_with(BLOCK, "pointer", true, true)
                        .unwrap_err()
                        .code,
                    "pointer_unavailable"
                );
                assert!(d
                    .snapshot_backend([(BLOCK.into(), status.into())].into())
                    .is_empty());
                assert!(d.has_mail(BLOCK));
                assert_eq!(d.decide(BLOCK, 0, 1), Decision::Read);
            }
        }
        assert_eq!(
            terminals::mail_target(&BLOCK.replacen("rex:", "rex:rex-fixture/", 1), None, "here")
                .unwrap(),
            (BLOCK.into(), "rex-fixture".into())
        );
        let mut d = Delivery::default();
        d.mail(BLOCK, Sender::Urgent);
        assert_eq!(d.snapshot_backend(Default::default()), vec![BLOCK]);
        assert!(
            !std::path::Path::new(&std::env::var("FAKE_REX_ROOT").unwrap())
                .join("requests")
                .exists(),
            "pointer refusal precedes terminal reads"
        );
        assert!(vega_herdr::resume::record_own(BLOCK).is_none());
        assert!(vega_herdr::resume::lost(BLOCK).is_none());
        assert_eq!(
            vega_herdr::resume::BootRecovery::default()
                .poll(vega_herdr::resume::Mode::Auto)
                .unwrap(),
            vega_herdr::resume::BootPoll::AlreadyHandled
        );
        let terminal = vega_herdr::mux::current()
            .unwrap()
            .resolve(BLOCK, None)
            .unwrap();
        let record = vega_herdr::state::SpawnRecord {
            backend: "rex".into(),
            pane: BLOCK.into(),
            name: terminal.name.clone(),
            kind: "codex".into(),
            ..Default::default()
        };
        vega_herdr::state::save_spawn(&record).unwrap();
        let saved =
            vega_herdr::resume::record_terminal(&terminal, Some("fixture-session".into())).unwrap();
        assert_eq!(saved.session.as_deref(), Some("fixture-session"));
        return;
    }
    let f = Fixture::new();
    f.control(json!({}));
    let o = f
        .command(std::env::current_exe().unwrap().to_str().unwrap())
        .args([
            "--exact",
            "rex_policy_test::no_guarded_idle_send_means_no_automatic_pointer_in_any_status",
            "--nocapture",
        ])
        .env(CHILD, "1")
        .output()
        .unwrap();
    assert!(
        o.status.success(),
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    );
    f.assert_no_input();
}
