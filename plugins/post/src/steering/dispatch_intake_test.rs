//! Exercise real intake filters against isolated on-disk claims/configuration.
use super::*;
use serde_json::json;
use std::process::Command;
use std::sync::{mpsc, Arc, Mutex};
use vega_herdr::state;

#[test]
fn intake_filters_and_queue_modes_use_only_the_configured_local_owner() {
    const CHILD: &str = "VEGA_STEERING_INTAKE_FIXTURE";
    if std::env::var_os(CHILD).is_none() {
        let root = tempfile::tempdir().unwrap();
        let out = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "steering::dispatch::intake_tests::intake_filters_and_queue_modes_use_only_the_configured_local_owner"])
            .env_clear().env(CHILD, "1").env("HOME", root.path())
            .env("XDG_CONFIG_HOME", root.path().join("config"))
            .env("XDG_STATE_HOME", root.path().join("state"))
            .env("VEGA_POST_HOST", "fixture")
            .output().unwrap();
        assert!(
            out.status.success(),
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(String::from_utf8_lossy(&out.stdout).contains("1 passed"));
        return;
    }
    let project = "github.com/team/project";
    let claim = state::project_file("uac", project).unwrap();
    fs::create_dir_all(claim.parent().unwrap()).unwrap();
    let write_claim = |owner: &str| {
        fs::write(&claim, json!({"schema":2,"project":project,"host":owner,"pane":"t1","checkout":"/fixture/repo","common_dir":"/fixture/repo/.git"}).to_string()).unwrap();
    };
    write_claim("fixture");
    let config =
        PathBuf::from(std::env::var_os("XDG_CONFIG_HOME").unwrap()).join("vega/steering.toml");
    fs::create_dir_all(config.parent().unwrap()).unwrap();
    let configure = |owner: &str, mode: &str| {
        fs::write(
            &config,
            format!("[projects.\"{project}\"]\nowner='{owner}'\nmode='{mode}'\n"),
        )
        .unwrap();
    };
    let event = Signal::now(project, Kind::DecisionAnswered, "decision", "answer");
    let (tx, rx) = mpsc::channel();
    assert!(SIGNALS.set(tx).is_ok());
    let empty = || assert!(matches!(rx.try_recv(), Err(mpsc::TryRecvError::Empty)));
    let header = serde_json::to_string(&event).unwrap();
    received_answer("t2", &header);
    received_answer("t1", "ordinary child mail");
    let mut wrong_kind = event.clone();
    wrong_kind.kind = Kind::SentinelDone;
    received_answer("t1", &serde_json::to_string(&wrong_kind).unwrap());
    let mut invalid = event.clone();
    invalid.id.clear();
    received_answer("t1", &serde_json::to_string(&invalid).unwrap());
    empty();
    write_claim("elsewhere");
    received_answer("t1", &header);
    empty();
    write_claim("fixture");
    received_answer("t1", &header);
    assert_eq!(rx.try_recv().unwrap(), event);
    empty();

    done_report("t2", "t9", "remote", "10", "failed", "result");
    empty();
    for outcome in ["succeeded", "failed", "cancelled"] {
        done_report("t1", "t9", "remote", "10", outcome, "result");
        assert_eq!(rx.try_recv().unwrap().kind, Kind::SentinelDone);
    }
    empty();
    local_blocked("t9", 10);
    empty();
    state::save_parent_on(None, "t9", "worker", "t1");
    local_blocked("t8", 10);
    empty();
    local_blocked("t9", 10);
    let blocked = rx.try_recv().unwrap();
    assert_eq!(blocked.kind, Kind::SentinelBlocked);
    local_blocked("t9", 10);
    assert_eq!(rx.try_recv().unwrap().id, blocked.id);
    // A remote child is not a local status source.
    state::save_parent_on(Some("remote"), "t8", "remote worker", "t1");
    local_blocked("t8", 10);
    empty();

    let mut view = vega_registry::View::default();
    view.entries.insert(
        vega_registry::beat_key("remote"),
        json!({"at":vega_ci_watch::unix_now()}),
    );
    let entry = json!({"project":project,"pane":"t8","status":"blocked","waiting":{"status":"blocked","since":10},"lineage":{"host":"fixture","pane":"t1"}});
    let key = vega_registry::agent_key("remote", "t8");
    for (field, value) in [
        ("status", json!("idle")),
        ("waiting", json!({"status":"done","since":10})),
        ("waiting", json!({"status":"blocked"})),
        ("lineage", json!({"host":"wrong","pane":"t1"})),
        ("lineage", json!({"host":"fixture","pane":"t2"})),
        ("project", json!("github.com/team/other")),
    ] {
        let mut bad = entry.clone();
        bad[field] = value;
        view.entries.insert(key.clone(), bad);
        blocked_view(&view);
        empty();
    }
    view.entries.insert(key.clone(), entry);
    blocked_view(&view);
    assert_eq!(rx.try_recv().unwrap().kind, Kind::SentinelBlocked);
    view.entries.insert(
        vega_registry::beat_key("remote"),
        json!({"at":vega_ci_watch::unix_now()-600}),
    );
    blocked_view(&view);
    empty();

    use vega_ci_watch::{checks::Verdict, poll::Change, target::Target};
    let mut change = Change {
        target: Target::branch("github.com", "team/project", "feature"),
        head: Some("head".into()),
        verdict: Verdict::Red,
        at: 10,
    };
    ci_change(&change);
    empty();
    change.target.branch = Some("main".into());
    change.verdict = Verdict::Green;
    ci_change(&change);
    empty();
    change.verdict = Verdict::Red;
    ci_change(&change);
    let red = rx.try_recv().unwrap();
    assert_eq!(red.kind, Kind::MainRed);
    ci_change(&change);
    assert_eq!(rx.try_recv().unwrap().id, red.id);
    empty();

    let live = Arc::new(Mutex::new(crate::ci::LiveState::default()));
    let watch = format!("steering:{project}");
    for (owner, mode) in [("fixture", "off"), ("elsewhere", "preview")] {
        configure(owner, mode);
        assert!(!steering::enqueue(&event).unwrap());
        assert!(!steering::queue_dir().unwrap().exists());
        assert!(!enabled(project));
        assert!(!crate::ci::keep_watch(
            &live,
            &watch,
            &Default::default(),
            || panic!("silent observer must not list terminals")
        ));
    }
    configure("fixture", "preview");
    assert!(enabled(project));
    assert!(crate::ci::keep_watch(
        &live,
        &watch,
        &Default::default(),
        || panic!("silent observer must not list terminals")
    ));
    assert!(steering::enqueue(&event).unwrap());
    assert!(!steering::enqueue(&event).unwrap());
    assert_eq!(
        fs::read_dir(steering::queue_dir().unwrap())
            .unwrap()
            .count(),
        1
    );
    steering::acknowledge(&event).unwrap();
    assert_eq!(
        fs::read_dir(steering::queue_dir().unwrap())
            .unwrap()
            .count(),
        0
    );
    configure("fixture", "live");
    assert!(enabled(project));
    let mut live_event = event.clone();
    live_event.id = "live".into();
    assert!(steering::enqueue(&live_event).unwrap());
    steering::acknowledge(&live_event).unwrap();
    write_claim("elsewhere");
    assert!(!enabled(project));
    assert!(!crate::ci::keep_watch(
        &live,
        &watch,
        &Default::default(),
        || panic!("wrong claim must not list terminals")
    ));
}
