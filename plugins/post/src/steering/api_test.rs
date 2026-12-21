//! Real socket + registered-binary path in an isolated child environment.
use super::*;
use std::{fs, process::Command};

#[test]
fn steering_round_trip_uses_owner_checkout_and_only_target_label_flags() {
    run_fixture(false);
}
#[test]
fn guarded_live_dispatch_round_trip_reserves_rechecks_and_stops_on_a_lost_hold() {
    run_fixture(true);
}
fn run_fixture(admission: bool) {
    let root = tempfile::tempdir().unwrap();
    let out = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "api::steering_tests::isolated_live_fixture",
            "--nocapture",
        ])
        .env_clear()
        .env("HOME", root.path())
        .env("XDG_CONFIG_HOME", root.path().join("config"))
        .env("XDG_STATE_HOME", root.path().join("state"))
        .env("TMPDIR", root.path())
        .env("PATH", "/usr/bin:/bin")
        .env("VEGA_POST_HOST", "fixture")
        .env("VEGA_STEER_LIVE_FIXTURE", "1")
        .env(
            "VEGA_STEER_ADMISSION_FIXTURE",
            if admission { "1" } else { "0" },
        )
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}
#[test]
fn isolated_live_fixture() {
    if std::env::var_os("VEGA_STEER_LIVE_FIXTURE").is_none() {
        return;
    }
    let root = PathBuf::from(std::env::var_os("HOME").unwrap());
    let repo = root.join("repo");
    fs::create_dir(&repo).unwrap();
    for args in [
        vec!["init", "-q"],
        vec![
            "remote",
            "add",
            "origin",
            "https://github.com/fixture/steering.git",
        ],
    ] {
        assert!(Command::new("git")
            .args(args)
            .current_dir(&repo)
            .status()
            .unwrap()
            .success());
    }
    let project = vega_herdr::project::resolve(&repo, "fixture").unwrap();
    let key = project.id.to_string();
    let bd = root.join("fake-bd");
    fs::write(&bd, include_str!("../../tests/fixtures/steering-bd.py")).unwrap();
    fs::set_permissions(&bd, fs::Permissions::from_mode(0o700)).unwrap();
    let registration = vega_bd_sync::store::Project {
        key: key.clone(),
        common: project.location.common_dir.clone(),
        dir: repo.clone(),
        database: "fixture".into(),
        remote: String::new(),
        bd,
        data: repo.join(".beads/dolt"),
        since: 0,
        resumed: 0,
    };
    assert!(vega_bd_sync::store::save_project(&registration));
    assert!(vega_bd_sync::store::save_state(
        &key,
        &registration.common,
        &vega_bd_sync::store::State {
            synced: 1,
            ..Default::default()
        }
    ));
    let claim = vega_herdr::state::project_file("uac", &key).unwrap();
    fs::create_dir_all(claim.parent().unwrap()).unwrap();
    fs::write(claim,json!({"schema":2,"project":key,"host":"fixture","pane":"t1","common_dir":registration.common,"checkout":repo}).to_string()).unwrap();
    let config = root.join("config/vega/steering.toml");
    fs::create_dir_all(config.parent().unwrap()).unwrap();
    fs::write(
        &config,
        format!("[projects.\"{key}\"]\nowner=\"fixture\"\nmode=\"off\"\n"),
    )
    .unwrap();
    let rows = vec![
        json!({"id":"tracker","issue_type":"epic","status":"open","labels":["uac-tracker"],"metadata":{"last_status":"cursor","vega_card":"{\"schema\":1,\"eli5\":\"Plain\",\"tldr\":\"Summary\",\"evidence\":\"Test\",\"next_decision\":\"None\",\"editor\":\"fixture\",\"edited_at\":\"2026-01-01T00:00:00Z\"}"}}),
        json!({"id":"epic","issue_type":"epic","status":"open","labels":["keep"]}),
        json!({"id":"a","issue_type":"task","status":"open","labels":["keep","steer:hold"],"parent":"epic"}),
        json!({"id":"b","issue_type":"task","status":"open","labels":["keep"],"parent":"epic"}),
    ];
    fs::write(root.join("rows.json"), serde_json::to_vec(&rows).unwrap()).unwrap();
    let signals = crate::steering::dispatch::test_channel();
    let (_dir, path, _, _server) = super::tests::fixture();
    let mut client = vega_api::Client::connect(&path).unwrap();
    for _ in 0..2 {
        let board = client.call("steering.get", json!({"project":key})).unwrap();
        assert_eq!(board["controls_available"], true);
        assert_eq!(board["card"]["eli5"], "Plain");
    }
    let preview = client
        .call(
            "steering.preview",
            json!({"project":key,"bead":"epic","action":"go"}),
        )
        .unwrap();
    assert!(!root.join("updates").exists());
    assert_eq!(preview["children"].as_array().unwrap().len(), 2);
    for _ in 0..2 {
        assert_eq!(
            client
                .call(
                    "steering.apply",
                    json!({"project":key,"preview":preview["id"]})
                )
                .unwrap()["status"],
            "applied"
        );
    }
    assert_eq!(
        fs::read_to_string(root.join("updates"))
            .unwrap()
            .lines()
            .count(),
        1
    );
    let hints = signals.try_iter().collect::<Vec<_>>();
    assert_eq!(hints.len(), 2);
    assert!(hints
        .iter()
        .all(|s| s.kind == vega_herdr::steering::Kind::SteeringChanged && s.reference == "epic"));
    let after: Vec<Value> =
        serde_json::from_slice(&fs::read(root.join("rows.json")).unwrap()).unwrap();
    assert_eq!(after[0], rows[0]);
    assert_eq!(after[2], rows[2]);
    assert_eq!(after[3], rows[3]);
    assert_eq!(after[1]["labels"], json!(["keep", "steer:go"]));
    let b = client
        .call("steering.get", json!({"project":key,"bead":"b"}))
        .unwrap();
    assert_eq!(b["effective_intent"], "go");
    let a = client
        .call("steering.get", json!({"project":key,"bead":"a"}))
        .unwrap();
    assert_eq!(a["effective_intent"], "hold");
    fs::write(
        &config,
        format!("[projects.\"{key}\"]\nowner=\"another-host\"\n"),
    )
    .unwrap();
    assert!(client
        .call(
            "steering.apply",
            json!({"project":key,"preview":preview["id"]})
        )
        .is_err());
    assert_eq!(
        fs::read_to_string(root.join("updates"))
            .unwrap()
            .lines()
            .count(),
        1
    );
    assert!(client.call("health", json!({})).unwrap().is_object());
    if std::env::var("VEGA_STEER_ADMISSION_FIXTURE").as_deref() == Ok("1") {
        admission::run(&mut client, &key, &root, &repo, &config);
    }
}

#[path = "admission_api_test.rs"]
mod admission;
