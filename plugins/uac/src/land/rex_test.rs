//! Cleanup decisions use the real adapter with the fake Rex process protocol.
#[path = "../../../../crates/vega-herdr/tests/fixtures/rex/cli.rs"]
mod fixture;
use super::*;
use fixture::{Fixture, BLOCK};
fn control(value: Value) {
    let root = PathBuf::from(env::var_os("FAKE_REX_ROOT").unwrap());
    let mut value = value;
    value["cwd"] = json!(root);
    let tmp = root.join("control.tmp");
    fs::write(&tmp, value.to_string()).unwrap();
    fs::rename(tmp, root.join("control.json")).unwrap();
}
#[test]
fn rex_land_receipts_and_prune_keep_unknown_or_occupied_checkouts() {
    const CHILD: &str = "VEGA_REX_LAND_TEST";
    if env::var_os(CHILD).is_some() {
        let root = PathBuf::from(env::var_os("FAKE_REX_ROOT").unwrap())
            .canonicalize()
            .unwrap();
        let inventory = live::inventory().unwrap();
        let panes = inventory["result"]["panes"].as_array().unwrap();
        assert_eq!(panes.len(), 2, "shells participate in cleanup");
        assert!(prune::check_paneless(panes, &[], &root).is_err());
        let qualified = BLOCK.replacen("rex:", "rex:rex-fixture/", 1);
        assert_eq!(panes[0]["pane_id"], qualified);
        let mut row = panes[0].clone();
        row["agent_session"]["value"] = json!("fixture-session");
        let s = Sentinel {
            pane: qualified,
            name: "worker".into(),
            session: "fixture-session".into(),
            worktree: root.clone(),
            actor: "host/worker".into(),
            brief: 1,
        };
        assert!(live::identity_matches(&s, &row));
        assert!(serde_json::to_value(&s).unwrap()["pane"]
            .as_str()
            .unwrap()
            .starts_with("rex:rex-fixture/block:"));
        for (field, value) in [
            ("pane_id", json!(BLOCK.replacen("rex:", "rex:foreign/", 1))),
            ("agent_status", json!("unknown")),
            ("agent_session", json!({"value":null})),
        ] {
            let mut changed = row.clone();
            changed[field] = value;
            assert!(!live::identity_matches(&s, &changed));
        }
        control(json!({"unknown_cwd":true}));
        assert!(live::agents().is_err());
        let unknown = live::inventory().unwrap();
        assert!(
            prune::check_paneless(unknown["result"]["panes"].as_array().unwrap(), &[], &root)
                .is_err()
        );
        for cfg in [
            json!({"failed_session":true}),
            json!({"unclassified":true}),
            json!({"block_host":"foreign"}),
        ] {
            control(cfg);
            assert!(live::inventory().is_err());
        }
        control(json!({"finished":true}));
        let finished = live::inventory().unwrap();
        assert_eq!(finished["result"]["panes"].as_array().unwrap().len(), 1);
        assert!(finished["result"]["agents"].as_array().unwrap().is_empty());
        control(json!({"creator":"com.example.note"}));
        let empty = live::inventory().unwrap();
        assert!(
            prune::check_paneless(empty["result"]["panes"].as_array().unwrap(), &[], &root).is_ok()
        );
        return;
    }
    let f = Fixture::new();
    let o = f
        .command(env::current_exe().unwrap().to_str().unwrap())
        .args([
            "--exact",
            "land::rex_test::rex_land_receipts_and_prune_keep_unknown_or_occupied_checkouts",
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
