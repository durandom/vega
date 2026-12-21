//! Exercise the real CLI against a disposable bd, including read-back failure.
#[cfg(unix)]
#[test]
fn card_round_trip_preserves_tracker_and_status_cursor() {
    use serde_json::{json, Value};
    use std::{
        fs,
        io::Write,
        os::unix::fs::PermissionsExt,
        process::{Command, Stdio},
    };
    let root = tempfile::tempdir().unwrap();
    let bin = root.path().join("bin");
    fs::create_dir(&bin).unwrap();
    let bd = bin.join("bd");
    fs::write(
        &bd,
        r#"#!/usr/bin/python3
import json,sys,os
from pathlib import Path
p=Path(os.environ['CARD_FIXTURE'])
a=sys.argv[1:]
v=json.loads(p.read_text())
if a[0]=='list': print(json.dumps([v]*int(os.environ.get('TRACKER_COUNT','1'))))
elif a[0]=='show': print(json.dumps([v]))
elif a[0]=='update':
 assert a[2]=='--set-metadata' and a[3].startswith('vega_card=')
 if not os.environ.get('DROP_CARD_WRITE'):
  # Real bd keeps metadata values as JSON strings.
  v['metadata']['vega_card']=a[3].split('=',1)[1]
  p.write_text(json.dumps(v))
else: sys.exit(2)
"#,
    )
    .unwrap();
    fs::set_permissions(&bd, fs::Permissions::from_mode(0o755)).unwrap();
    let fixture = root.path().join("tracker.json");
    let before = json!({"id":"tracker","issue_type":"epic","status":"open","labels":["uac-tracker"],"description":"intact","notes":"intact","metadata":{"last_status":"2026-01-01T00:00:00Z","other":42}});
    fs::write(&fixture, before.to_string()).unwrap();
    let input = json!({"eli5":"Two fixes ready","tldr":"Preview","evidence":"vega-bead:example","next_decision":"None"}).to_string();
    let run = |drop_write: bool, payload: &str, count: usize| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_vega-uac"));
        cmd.args(["card", "set"])
            .current_dir(root.path())
            .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
            .env("HOME", root.path())
            .env("XDG_CONFIG_HOME", root.path().join("config"))
            .env("CARD_FIXTURE", &fixture)
            .env("TRACKER_COUNT", count.to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
        if drop_write {
            cmd.env("DROP_CARD_WRITE", "1");
        }
        let mut child = cmd.spawn().unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(payload.as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    };
    let out = run(false, &input, 1);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    let mut stored: Value = serde_json::from_slice(&fs::read(&fixture).unwrap()).unwrap();
    let card = stored["metadata"]
        .as_object_mut()
        .unwrap()
        .remove("vega_card")
        .unwrap();
    let card: Value =
        serde_json::from_str(card.as_str().expect("bd stores a JSON string")).unwrap();
    assert_eq!(stored, before);
    assert_eq!(card["eli5"], "Two fixes ready");
    assert!(card["edited_at"].as_str().unwrap().ends_with('Z'));
    assert!(card["editor"].as_str().is_some());
    fs::write(&fixture, before.to_string()).unwrap();
    assert!(
        !run(true, &input, 1).status.success(),
        "read-back must detect an ignored write"
    );
    let mut empty: Value = serde_json::from_str(&input).unwrap();
    empty["eli5"] = json!(" ");
    let mut unknown: Value = serde_json::from_str(&input).unwrap();
    unknown["extra"] = json!(true);
    for (payload, count, code) in [
        ("x".repeat(65537), 1, 2),
        (empty.to_string(), 1, 2),
        (unknown.to_string(), 1, 2),
        (input.clone(), 0, 1),
        (input.clone(), 2, 1),
    ] {
        let output = run(false, &payload, count);
        assert_eq!(
            output.status.code(),
            Some(code),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
        if payload.len() > 65536 {
            assert!(String::from_utf8_lossy(&output.stdout).contains("maximum input 64 KiB"));
        }
        let unchanged: Value = serde_json::from_slice(&fs::read(&fixture).unwrap()).unwrap();
        assert_eq!(unchanged, before, "rejected input must not write");
    }
}
