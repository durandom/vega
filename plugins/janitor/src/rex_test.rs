#[path = "../../../crates/vega-herdr/tests/fixtures/rex/cli.rs"]
mod fixture;
use fixture::Fixture;
use std::env;
#[test]
fn rex_without_injected_inventory_stays_unknown() {
    const CHILD: &str = "VEGA_REX_JANITOR_TEST";
    if env::var_os(CHILD).is_some() {
        assert!(
            crate::live::panes().is_err(),
            "no explicit input means unknown coverage"
        );
        return;
    }
    let f = Fixture::new();
    let o = f
        .command(env::current_exe().unwrap().to_str().unwrap())
        .args([
            "--exact",
            "rex_test::rex_without_injected_inventory_stays_unknown",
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
    assert!(f.requests().is_empty(), "standalone janitor queried Rex");
}
