use super::*;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;
use std::time::Instant;

fn register(home: &Path, name: &str, bd: &Path) -> store::Project {
    let dir = home.join(name);
    fs::create_dir(&dir).unwrap();
    for args in [
        &["init", "-q"][..],
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/team/demo.git",
        ],
    ] {
        assert!(Command::new("git")
            .current_dir(&dir)
            .args(args)
            .status()
            .unwrap()
            .success());
    }
    let p = store::Project {
        key: "github.com/team/demo".into(),
        common: dir.join(".git"),
        data: dir.join(".beads/dolt"),
        dir,
        database: "DEMO".into(),
        remote: "http://127.0.0.1:1/DEMO".into(),
        bd: bd.into(),
        since: 1,
        resumed: 0,
    };
    fs::create_dir_all(p.noms()).unwrap();
    assert!(store::save_project(&p));
    p
}

#[test]
fn a_stalled_push_cannot_hold_up_another_clones_next_tick() {
    const FIXTURE: &str = "VEGA_BD_STALLED_PUSH_TEST";
    if std::env::var_os(FIXTURE).is_none() {
        let home = tempfile::tempdir().unwrap();
        let out = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "bdsync::worker_tests::a_stalled_push_cannot_hold_up_another_clones_next_tick",
                "--nocapture",
            ])
            .env(FIXTURE, "1")
            .env("HOME", home.path())
            .env("XDG_STATE_HOME", home.path().join("state"))
            .env("XDG_CONFIG_HOME", home.path().join("config"))
            .env_remove("DOLT_REMOTE_USER")
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        assert!(home.path().join("done").exists(), "{out:?}");
        return;
    }
    let home = std::env::var_os("HOME").unwrap();
    let home = Path::new(&home).canonicalize().unwrap();
    let bd = home.join("bd");
    fs::write(&bd, include_str!("../tests/fixtures/bd-hold-push.sh")).unwrap();
    fs::set_permissions(&bd, fs::Permissions::from_mode(0o755)).unwrap();
    fs::copy(&bd, home.join("dolt")).unwrap();
    // Same project ID, separate locations. The slow one sorts first.
    let slow = register(&home, "a", &bd);
    let fast = register(&home, "b", &bd);
    fs::write(slow.dir.join("slow"), "").unwrap();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let worker = thread::spawn(move || run(tx, Duration::from_millis(100)));
    let start = Instant::now();
    let mut pushes = 0;
    let mut wrote = false;
    while start.elapsed() < Duration::from_secs(10) {
        if let Ok(Event::Log(s)) = rx.try_recv() {
            if s.contains("pushed 1 commit") {
                pushes += 1;
                if pushes == 2 {
                    break;
                }
            }
        }
        if !wrote && pushes == 1 && slow.dir.join("pushes").exists() {
            // A fresh write requires a second tick while a's transfer is held.
            fs::write(fast.noms().join("journal"), "write").unwrap();
            wrote = true;
        }
        thread::sleep(Duration::from_millis(20));
    }
    let in_flight = store::state(&slow.key, &slow.common);
    let completed = store::state(&fast.key, &fast.common);
    let held = store::try_lock_project(&slow.key, &slow.common)
        .unwrap()
        .is_none();
    fs::write(slow.dir.join("release"), "").unwrap();
    drop(rx);
    worker.join().unwrap();
    assert_eq!(
        pushes, 2,
        "the healthy clone must publish two completions before release"
    );
    assert_eq!(in_flight.pushed, 0);
    assert!(wrote && held);
    assert!(store::state(&slow.key, &slow.common).pushed > 0);
    assert!(completed.pushed > 0 && completed.seen_write > 0);
    assert_eq!(
        fs::read_to_string(slow.dir.join("pushes")).unwrap(),
        "pushing\n"
    );
    assert_eq!(
        fs::read_to_string(fast.dir.join("pushes")).unwrap(),
        "pushing\npushing\n"
    );
    fs::write(home.join("done"), "").unwrap();
}
