use super::*;
use std::{
    path::{Path, PathBuf},
    time::Instant,
};
#[path = "../fixtures/rex/cli.rs"]
mod fixture;
const BLOCK: &str = "rex:block:12345678-1234-1234-1234-123456789abc";
// Each two-terminal reconciliation starts 22 fake CLI processes. Under CPU load,
// the old three-second budget expired even before the initial Snapshot, without
// any state change or event to lose. Lifecycle assertions allow scheduling time;
// the deadlines case separately checks that short caller deadlines are enforced.
const EVENT_TIMEOUT: Duration = Duration::from_secs(30);
fn id() -> TerminalId {
    TerminalId::parse(BLOCK).unwrap()
}
fn root() -> PathBuf {
    PathBuf::from(env::var_os("FAKE_REX_ROOT").unwrap())
}
fn control(value: Value) {
    let path = root();
    let tmp = path.join("control.tmp");
    fs::write(&tmp, serde_json::to_vec(&value).unwrap()).unwrap();
    fs::rename(tmp, path.join("control.json")).unwrap();
}
fn requests() -> Vec<Value> {
    fs::read_to_string(root().join("requests"))
        .unwrap_or_default()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}
fn spec() -> Spawn {
    Spawn {
        argv: vec!["codex".into(), "literal $text; no shell".into()],
        env: [("SPECIAL".into(), "a b".into())].into(),
        cwd: Some(root().to_string_lossy().into()),
        name: Some("worker".into()),
        meta: [
            ("vega.harness".into(), "codex".into()),
            ("vega.role".into(), "sentinel".into()),
        ]
        .into(),
        parent: TerminalId::parse("hc:proteus/t2"),
        outlive_parent: true,
        ..Default::default()
    }
}
fn fixture() -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    fixture::install(d.path(), &d.path().join("rex"));
    fs::create_dir_all(d.path().join("config/vega")).unwrap();
    fs::write(d.path().join("config/vega/mux.toml"), "backend = \"rex\"\n").unwrap();
    fs::write(d.path().join("control.json"), "{}").unwrap();
    d
}
fn command(path: &Path, case: &str) -> Command {
    let mut cmd = Command::new(env::current_exe().unwrap());
    cmd.args([
        "--exact",
        "rex_contract::rex_terminal_contract",
        "--nocapture",
    ])
    .env_clear()
    .env("HOME", path)
    .env("XDG_CONFIG_HOME", path.join("config"))
    .env("XDG_STATE_HOME", path.join("state"))
    .env("VEGA_TEST_NATIVE_HOST", "fixture")
    .env("VEGA_POST_HOST", "callisto")
    .env("FAKE_REX_ROOT", path)
    .env("REX_CONTRACT_CASE", case)
    .env("REX_AUTOSTART", "0")
    .env("REX_SERVER", "forbidden-inherited-server")
    .env("REX_BLOCK", BLOCK.strip_prefix("rex:").unwrap())
    .env("HC_TERMINAL_ID", "t7")
    .env("PATH", format!("{}:/usr/bin:/bin", path.display()));
    cmd
}
fn run_case(case: &str) {
    let mux = mux::current().unwrap();
    assert_eq!(mux.backend(), Backend::Rex);
    match case {
        "prepared-reads" => {
            // Model a loaded host's 300 ms interpreter startup. The former
            // 22 Python starts exceeded the production five-second scan budget.
            // Prepared reads keep that budget and the real CLI fan-out intact.
            let script = root().join("rex.py");
            let original = fs::read_to_string(&script).unwrap();
            fs::write(&script, format!("import os, time\nwith open(os.environ['FAKE_REX_ROOT'] + '/python-starts', 'a') as f: f.write('started\\n')\ntime.sleep(0.3)\n{original}")).unwrap();
            let starts = || {
                fs::read_to_string(root().join("python-starts"))
                    .unwrap()
                    .lines()
                    .count()
            };
            assert_eq!(mux.list().unwrap().len(), 2);
            assert_eq!(requests().len(), 22);
            assert_eq!(starts(), 1, "one interpreter prepares all pure reads");
            assert_eq!(mux.list().unwrap().len(), 2);
            assert_eq!(starts(), 1, "unchanged reads use only shell builtins");
            control(json!({"title":"worker's $HOME"}));
            assert_eq!(mux.get(&id()).unwrap().title, "worker's $HOME");
            assert_eq!(starts(), 2, "state changes invalidate prepared replies");
            // An unrecognized request must still reach strict schema validation.
            let input = root().join("invalid.json");
            fs::write(&input, r#"{"unexpected":true}"#).unwrap();
            let out = Command::new(root().join("rex"))
                .args([
                    "--autostart=false",
                    "--color=never",
                    "--timeout",
                    "5000ms",
                    "api",
                    "call",
                    "server.version",
                    "-",
                ])
                .env_clear()
                .env("FAKE_REX_ROOT", root())
                .env("REX_AUTOSTART", "0")
                .stdin(fs::File::open(input).unwrap())
                .output()
                .unwrap();
            assert!(!out.status.success());
            assert_eq!(starts(), 3);
        }
        "lifecycle" => {
            assert_eq!(
                mux.caps(),
                Caps {
                    native_meta: false,
                    native_parent: false,
                    child_bound_to_parent: false,
                    status: StatusCapability::Reported,
                    atomic_idle_send: false,
                    merged_inventory: false,
                    first_turn_wait: false,
                    shell_recovery: false
                }
            );
            assert!(mux.own().unwrap().is_none());
            assert_eq!(mux.machines().unwrap()[0].name, "callisto");
            let rows = mux.list().unwrap();
            assert_eq!(rows.len(), 2);
            assert!(rows[1].agent.is_none());
            assert!(rows[1].meta.is_empty());
            assert!(rows[1].parent.is_none());
            assert_lookup(mux, &id());
            assert_eq!(mux.resolve("worker", None).unwrap().id, id());
            assert!(mux
                .resolve("9abc", None)
                .unwrap_err()
                .message
                .contains("rex:block:"));
            assert_eq!(mux.resolve("hc:t7", None).unwrap_err().code, "mux_mismatch");
            assert_eq!(
                mux.resolve("worker", Some("proteus")).unwrap_err().code,
                "mux_unavailable"
            );
            assert_eq!(
                mux.get(&id().on_owner("proteus")).unwrap_err().code,
                "mux_unavailable"
            );
            assert_spawn(mux, &spec(), &id());
            let t = mux.get(&id()).unwrap();
            assert_eq!(t.parent, spec().parent);
            assert_eq!(t.meta["vega.role"], "sentinel");
            assert_eq!(t.argv, spec().argv);
            assert_eq!(
                t.launch_cwd,
                root().canonicalize().unwrap().to_string_lossy()
            );
            let before = requests().len();
            assert_eq!(
                mux.send(&id(), "unsafe", Guard::IfIdle).unwrap_err().code,
                "rex_unsupported"
            );
            assert_eq!(requests().len(), before);
            control(json!({"screen":"screen\n"}));
            assert_input(mux, &id(), "screen\n");
            let events = requests()
                .into_iter()
                .filter(|r| r["method"] == "block.event")
                .collect::<Vec<_>>();
            assert_eq!(events.len(), 6);
            assert_eq!(events[0]["params"]["event"]["type"], "paste");
            assert_eq!(events[1]["params"]["event"]["type"], "key");
            assert_eq!(
                events[0]["params"]["event"]["payload"]["text"],
                "literal\n--text"
            );
            assert_eq!(mux.remove(&id()).unwrap_err().code, "rex_live");
            assert_close(mux, &id());
            assert!(matches!(
                mux.get(&id()).unwrap_err().code.as_str(),
                "pane_not_found"
            ));
            mux.remove(&id()).unwrap();
            let spawn = requests()
                .into_iter()
                .find(|r| r["method"] == "session.new_block")
                .unwrap();
            assert_eq!(spawn["params"]["options"]["command"], json!(spec().argv));
            assert_eq!(spawn["params"]["options"]["env"], json!(spec().env));
            let state =
                fs::read_to_string(root().join("state/vega/mux-meta/session.json")).unwrap();
            assert!(!state.contains("SPECIAL"));
        }
        "unsupported" => {
            let mut s = spec();
            for which in 0..3 {
                s.wait = which == 0;
                s.keep = which == 1;
                s.outlive_parent = which != 2;
                assert_eq!(mux.spawn(&s).unwrap_err().code, "rex_unsupported");
            }
            assert!(requests().is_empty());
            let mut s = spec();
            s.cwd = Some(root().join("missing").to_string_lossy().into());
            assert_eq!(mux.spawn(&s).unwrap_err().code, "usage");
            assert!(requests().is_empty());
            assert!(mux.keys(&id(), &["enter", "bad-key"]).is_err());
            assert!(requests().is_empty());
            control(json!({"revision":30}));
            assert_eq!(mux.get(&id()).unwrap_err().code, "rex_unsupported");
        }
        "partial" => {
            control(json!({"partial":true}));
            assert_eq!(
                mux.send(&id(), "once", Guard::None).unwrap_err().code,
                "rex_partial_send"
            );
            let events = requests()
                .into_iter()
                .filter(|r| r["method"] == "block.event")
                .collect::<Vec<_>>();
            assert_eq!(events.len(), 2);
            assert_eq!(events[0]["params"]["event"]["type"], "paste");
        }
        "keys" => {
            mux.keys(&id(), &["a", "shift+a", "space", "ctrl+c"])
                .unwrap();
            let events = requests()
                .into_iter()
                .filter(|r| r["method"] == "block.event")
                .collect::<Vec<_>>();
            let texts = events
                .iter()
                .map(|r| r["params"]["event"]["payload"]["text"].as_str().unwrap())
                .collect::<Vec<_>>();
            assert_eq!(texts, ["a", "A", " ", ""]);
        }
        "status" => {
            for field in ["no_report", "stale_owner", "child_report"] {
                control(json!({field:true}));
                let t = mux.get(&id()).unwrap();
                assert_eq!(t.agent.unwrap().status, Status::Unknown);
                assert!(t.status_ms.is_none());
            }
            control(json!({"status":"future-state"}));
            assert_eq!(
                mux.get(&id()).unwrap().agent.unwrap().status,
                Status::Unknown
            );
            control(json!({"status":"working"}));
            assert_eq!(
                mux.wait(
                    &id(),
                    Until::Status(Status::Working),
                    Duration::from_secs(3)
                )
                .unwrap()
                .agent
                .unwrap()
                .status,
                Status::Working
            );
            let start = Instant::now();
            assert!(mux
                .wait(
                    &id(),
                    Until::Status(Status::Done),
                    Duration::from_millis(650)
                )
                .unwrap_err()
                .is_timeout());
            assert!(start.elapsed() < Duration::from_secs(2));
            let shell =
                TerminalId::parse("rex:block:22345678-1234-1234-1234-123456789abc").unwrap();
            assert_eq!(
                mux.wait(&shell, Until::Status(Status::Idle), Duration::from_secs(3))
                    .unwrap_err()
                    .code,
                "rex_unsupported"
            );
        }
        "retained" => {
            control(json!({"spawn_exit":true}));
            assert_spawn(mux, &spec(), &id());
            let t = mux
                .wait(&id(), Until::Exit, Duration::from_secs(3))
                .unwrap();
            assert_eq!(t.state, State::Finished { exit_code: Some(3) });
            assert!(t.meta.is_empty());
            assert!(t.parent.is_none());
            mux.kill(&id()).unwrap();
            assert_eq!(mux.get(&id()).unwrap().state, t.state);
            assert!(mux
                .list()
                .unwrap()
                .iter()
                .any(|r| r.id == id() && r.state == t.state));
            mux.remove(&id()).unwrap();
            mux.remove(&id()).unwrap();
        }
        "unknown_exit" => {
            assert_spawn(mux, &spec(), &id());
            mux.kill(&id()).unwrap();
            assert_eq!(
                mux.wait(&id(), Until::Exit, Duration::from_secs(3))
                    .unwrap()
                    .state,
                State::Finished { exit_code: None }
            );
        }
        "deadlines" => {
            // Individual slow methods are covered directly in transport's
            // rex_calls_enforce_their_deadlines, without preceding CLI calls.
            // This case checks that a sequence shares one caller deadline.
            control(json!({"delay":0.055}));
            let start = Instant::now();
            assert!(mux
                .get_within(&id(), Duration::from_millis(220))
                .unwrap_err()
                .is_timeout());
            assert!(start.elapsed() < Duration::from_secs(1));
            control(json!({}));
            let mut events = mux.events().unwrap();
            // Subscription startup is a separate operation. Only the next()
            // scan is deliberately slow; its deadline assertion does not
            // require unrelated identity reads to beat a short caller budget.
            control(json!({"slow_method":"server.version"}));
            let start = Instant::now();
            assert!(events
                .next(Duration::from_millis(200))
                .unwrap_err()
                .is_timeout());
            assert!(start.elapsed() < Duration::from_secs(1));
            control(json!({"offline":true}));
            assert!(mux.get(&id()).unwrap_err().is_unavailable());
        }
        "restart" => {
            assert_spawn(mux, &spec(), &id());
            let file = fs::read_dir(root().join("state/vega/mux-meta"))
                .unwrap()
                .filter_map(Result::ok)
                .find(|f| f.file_name().to_string_lossy().starts_with("rex-"))
                .unwrap()
                .path();
            let stored: Value = serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
            assert_eq!(stored["terminal"]["id"]["machine"], "callisto");
            control(json!({"offline":true}));
            assert!(mux.get(&id()).unwrap_err().is_unavailable());
            assert!(file.exists());
            control(json!({"instance":"incarnation-two"}));
            let t = mux.get(&id()).unwrap();
            assert!(t.meta.is_empty());
            assert!(t.parent.is_none());
            assert!(t.launch_cwd.is_empty());
            assert!(!file.exists());
            assert_eq!(
                fs::read_dir(root().join("state/vega/mux-meta/quarantine"))
                    .unwrap()
                    .count(),
                1
            );
        }
        "concurrent" => {
            assert_spawn(mux, &spec(), &id());
            let mut children = vec![];
            for n in 0..8 {
                children.push(
                    command(&root(), "metadata-child")
                        .env("METADATA_INDEX", n.to_string())
                        .spawn()
                        .unwrap(),
                );
            }
            for mut child in children {
                assert!(child.wait().unwrap().success());
            }
            let t = mux.get(&id()).unwrap();
            for n in 0..8 {
                assert_eq!(t.meta[&format!("vega.concurrent.{n}")], n.to_string());
            }
            mux.set_meta(&id(), &[("vega.role", None)]).unwrap();
            assert!(!mux.get(&id()).unwrap().meta.contains_key("vega.role"));
        }
        "metadata-child" => {
            let n = env::var("METADATA_INDEX").unwrap();
            mux.set_meta(&id(), &[(&format!("vega.concurrent.{n}"), Some(&n))])
                .unwrap();
        }
        "uncertain" => {
            control(json!({"uncertain_spawn":true}));
            assert_eq!(mux.spawn(&spec()).unwrap_err().code, "rex_spawn_unresolved");
            assert_eq!(mux.spawn(&spec()).unwrap_err().code, "rex_spawn_unresolved");
            assert_eq!(
                requests()
                    .iter()
                    .filter(|r| r["method"] == "session.new_block")
                    .count(),
                1
            );
            let intent =
                fs::read_to_string(root().join("state/vega/mux-meta/spawn-intent.json")).unwrap();
            assert!(!intent.contains("SPECIAL"));
            assert!(!intent.contains("a b"));
        }
        "metadata-failure" => {
            control(json!({"metadata_failure": true}));
            let error = mux.spawn(&spec()).unwrap_err();
            assert_eq!(error.code, "rex_spawn_unresolved");
            assert!(error.message.contains(BLOCK));
            let intent: Value = serde_json::from_slice(
                &fs::read(root().join("state/vega/mux-meta/spawn-intent.json")).unwrap(),
            )
            .unwrap();
            assert_eq!(intent["created"]["id"], id().id);
        }
        "external-close" => {
            assert_spawn(mux, &spec(), &id());
            control(json!({"alive": false}));
            let terminal = mux.get(&id()).unwrap();
            assert_eq!(terminal.state, State::Finished { exit_code: None });
            assert!(terminal.meta.is_empty());
            assert!(terminal.parent.is_none());
        }
        "mutation-restart" => {
            assert_spawn(mux, &spec(), &id());
            control(json!({"swap_at_action": true}));
            assert!(mux.kill(&id()).unwrap_err().is_unavailable());
            assert!(!requests().iter().any(|r| r["method"] == "block.close"));
            control(json!({"swap_at_action": true}));
            assert_eq!(
                mux.send(&id(), "never paste", Guard::None)
                    .unwrap_err()
                    .code,
                "rex_partial_send"
            );
            assert!(!requests().iter().any(|r| r["method"] == "block.event"));
        }
        "resource-not-found" => {
            assert_spawn(mux, &spec(), &id());
            control(json!({"fail_method": "com.superlogical.terminal.process", "fail_code": 3}));
            assert_eq!(mux.get(&id()).unwrap_err().code, "rex_resource_not_found");
            control(json!({}));
            assert_eq!(mux.get(&id()).unwrap().state, State::Live);
            assert_eq!(mux.get(&id()).unwrap().meta["vega.role"], "sentinel");
        }
        "event-lifecycle" => {
            let mut stream = mux.events().unwrap();
            assert!(matches!(
                stream.next(EVENT_TIMEOUT).unwrap(),
                Some(Event::Snapshot(_))
            ));
            control(json!({"finished": true}));
            fs::write(
                root().join("events"),
                "{\"type\":\"block_changed\",\"seq\":1}\n",
            )
            .unwrap();
            assert!(
                matches!(stream.next(EVENT_TIMEOUT).unwrap(), Some(Event::Finished(t)) if t.state == State::Finished { exit_code: Some(3) })
            );
            control(json!({"alive": false}));
            fs::write(
                root().join("events"),
                "{\"type\":\"block_changed\",\"seq\":1}\n{\"type\":\"block_closed\",\"seq\":2}\n",
            )
            .unwrap();
            assert_eq!(
                stream.next(EVENT_TIMEOUT).unwrap(),
                Some(Event::Removed(id()))
            );
        }
        "screen" => {
            assert_eq!(mux.read(&id(), Lines::Visible).unwrap(), "wrap \nnext \n\n");
            assert_eq!(mux.read(&id(), Lines::Last(2)).unwrap(), "next \n\n");
            assert_eq!(mux.read(&id(), Lines::Last(0)).unwrap(), "");
            control(json!({"rows":2,"screen":"alt  \n\n"}));
            assert_eq!(mux.read(&id(), Lines::Visible).unwrap(), "alt  \n\n");
            control(json!({"rows": 2, "screen": "é漢字   \nend \n"}));
            assert_eq!(mux.read(&id(), Lines::Visible).unwrap(), "é漢字   \nend \n");
        }
        "move" => {
            control(json!({"move_once":true}));
            assert_eq!(mux.get(&id()).unwrap().id, id());
            assert_eq!(
                requests()
                    .iter()
                    .filter(|r| r["method"] == "session.describe_block")
                    .count(),
                2
            );
        }
        "inventory" => {
            for value in [
                json!({"failed_session":true}),
                json!({"block_host":"foreign"}),
                json!({"unclassified":true}),
            ] {
                control(value);
                assert!(mux.list_for_cleanup().is_err());
            }
            control(json!({"unknown_cwd":true}));
            let t = mux.list_for_cleanup().unwrap();
            assert!(t
                .iter()
                .all(|t| t.cwd.is_empty() && t.launch_cwd.is_empty()));
            control(json!({"creator":"com.superlogical.editor"}));
            assert!(mux.list_for_cleanup().unwrap().is_empty());
        }
        "events" => {
            assert_spawn(mux, &spec(), &id());
            let mut stream = mux.events().unwrap();
            assert!(
                matches!(stream.next(EVENT_TIMEOUT).unwrap(),Some(Event::Snapshot(ts)) if ts.len()==2)
            );
            mux.set_meta(&id(), &[("vega.group", Some("events"))])
                .unwrap();
            assert!(
                matches!(stream.next(EVENT_TIMEOUT).unwrap(),Some(Event::Changed(t)) if t.meta.get("vega.group").is_some_and(|v|v=="events"))
            );
            control(json!({"title":"changed"}));
            fs::write(
                root().join("events"),
                "{\"type\":\"block_event\",\"seq\":10}\n",
            )
            .unwrap();
            assert!(
                matches!(stream.next(EVENT_TIMEOUT).unwrap(),Some(Event::Changed(t)) if t.title=="changed")
            );
            fs::write(
                root().join("events"),
                "{\"type\":\"block_event\",\"seq\":10}\n{\"type\":\"block_event\",\"seq\":12}\n",
            )
            .unwrap();
            assert_eq!(stream.next(EVENT_TIMEOUT).unwrap(), Some(Event::Missed));
            assert!(matches!(
                stream.next(EVENT_TIMEOUT).unwrap(),
                Some(Event::Snapshot(_))
            ));
            control(json!({"disconnect":true}));
            assert!(stream
                .next(Duration::from_secs(2))
                .unwrap_err()
                .is_unavailable());
            drop(stream);
            control(json!({}));
            let mut stream = mux.events().unwrap();
            assert!(matches!(
                stream.next(EVENT_TIMEOUT).unwrap(),
                Some(Event::Snapshot(_))
            ));
        }
        "own" => {
            let parent = env::var("REX_PARENT_PID").unwrap().parse::<u32>().unwrap();
            control(json!({"pid":parent}));
            assert_eq!(mux.own().unwrap(), Some(id()));
            control(json!({"pid":4294967295u32}));
            assert!(mux.own().unwrap().is_none());
            control(json!({"pid":parent,"finished":true}));
            assert!(mux.own().unwrap().is_none());
        }
        "exec" => {
            let out=mux.exec(None,&Exec {argv:vec!["/usr/bin/python3".into(),"-c".into(),"import sys;sys.stdout.buffer.write(sys.stdin.buffer.read());sys.stderr.write('warning\\n');sys.exit(7)".into()],stdin:Some(vec![0,255,10]),timeout:Duration::from_secs(2)}).unwrap();
            assert_eq!(out.stdout, [0, 255, 10]);
            assert_eq!(out.stderr, b"warning\n");
            assert_eq!(out.code, Some(7));
            assert!(!out.timed_out);
            let out = mux
                .exec(
                    None,
                    &Exec {
                        argv: vec!["/bin/sleep".into(), "2".into()],
                        timeout: Duration::from_millis(100),
                        ..Default::default()
                    },
                )
                .unwrap();
            assert!(out.timed_out);
        }
        _ => panic!("unknown case {case}"),
    }
}
#[test]
fn rex_terminal_contract() {
    if let Ok(case) = env::var("REX_CONTRACT_CASE") {
        run_case(&case);
        return;
    }
    for case in [
        "prepared-reads",
        "lifecycle",
        "unsupported",
        "partial",
        "keys",
        "status",
        "retained",
        "unknown_exit",
        "deadlines",
        "restart",
        "concurrent",
        "uncertain",
        "metadata-failure",
        "external-close",
        "mutation-restart",
        "resource-not-found",
        "event-lifecycle",
        "screen",
        "move",
        "inventory",
        "events",
        "own",
        "exec",
    ] {
        let d = fixture();
        let out = command(d.path(), case)
            .env("REX_PARENT_PID", std::process::id().to_string())
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{case}: {}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }
}
