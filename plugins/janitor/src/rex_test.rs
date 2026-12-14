#[path = "../../../crates/vega-herdr/tests/fixtures/rex/cli.rs"]
mod fixture;
use fixture::Fixture;
use serde_json::json;
use std::{env, fs, path::PathBuf};
#[test]
fn rex_janitor_retains_incomplete_and_unknown_locations() {
    const CHILD: &str = "VEGA_REX_JANITOR_TEST";
    if env::var_os(CHILD).is_some() {
        let root = PathBuf::from(env::var_os("FAKE_REX_ROOT").unwrap());
        assert_eq!(crate::live::panes().unwrap().len(), 2);
        for value in [
            json!({"unknown_cwd":true}),
            json!({"failed_session":true}),
            json!({"unclassified":true}),
        ] {
            fs::write(root.join("control.json"), value.to_string()).unwrap();
            assert!(crate::live::panes().is_err());
        }
        fs::write(
            root.join("control.json"),
            json!({"creator":"com.example.note"}).to_string(),
        )
        .unwrap();
        assert!(crate::live::panes().unwrap().is_empty());
        return;
    }
    let f = Fixture::new();
    let o = f
        .command(env::current_exe().unwrap().to_str().unwrap())
        .args([
            "--exact",
            "rex_test::rex_janitor_retains_incomplete_and_unknown_locations",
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
