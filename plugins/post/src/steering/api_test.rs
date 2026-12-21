//! Real socket + registered-binary path in an isolated child environment.
use super::*;
use std::{fs, process::Command};

#[test]
fn steering_round_trip_uses_owner_checkout_and_only_target_label_flags() {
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
    fs::write(
        &bd,
        r#"#!/usr/bin/python3
import os,json,sys
from pathlib import Path
root=Path(os.environ['HOME'])
p=root/'rows.json'
a=sys.argv[1:]
rows=json.loads(p.read_text())
if a[0]=='list':
 assert '--readonly' in a
 print(json.dumps(rows))
elif a[0]=='update':
 assert '--set-labels' not in a
 row=next(r for r in rows if r['id']==a[1])
 for i in range(2,len(a),2):
  flag,label=a[i:i+2]
  assert label.startswith('steer:')
  if flag=='--remove-label': row['labels']=[l for l in row['labels'] if l!=label]
  elif flag=='--add-label': row['labels'].append(label)
  else: raise Exception('unexpected mutation')
 p.write_text(json.dumps(rows))
 with (root/'updates').open('a') as f: f.write(json.dumps(a)+'\n')
 print('{}')
else: raise Exception('unexpected command')
"#,
    )
    .unwrap();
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
        json!({"id":"tracker","issue_type":"epic","status":"open","labels":["uac-tracker"],"metadata":{"last_status":"cursor"}}),
        json!({"id":"epic","issue_type":"epic","status":"open","labels":["keep"]}),
        json!({"id":"a","issue_type":"task","status":"open","labels":["keep","steer:hold"],"parent":"epic"}),
        json!({"id":"b","issue_type":"task","status":"open","labels":["keep"],"parent":"epic"}),
    ];
    fs::write(root.join("rows.json"), serde_json::to_vec(&rows).unwrap()).unwrap();
    let (_dir, path, _, _server) = super::tests::fixture();
    let mut client = vega_api::Client::connect(&path).unwrap();
    for _ in 0..2 {
        assert_eq!(
            client.call("steering.get", json!({"project":key})).unwrap()["controls_available"],
            true
        );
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
        config,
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
}
