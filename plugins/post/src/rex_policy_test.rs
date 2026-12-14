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
        assert!(
            vega_herdr::resume::boot_pass(vega_herdr::resume::Mode::Auto)
                .unwrap()
                .is_none()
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
