use super::*;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;
use std::time::Instant;
use vega_bd_sync::bd::{self, Outcome};

fn push(home: &Path, limit: Duration) -> Outcome {
    let mut cmd = Command::new(home.join("bd"));
    cmd.current_dir(home);
    bd::push(cmd, "DEMO", None, limit)
}

fn push_fixture(home: &Path) {
    let bd = home.join("bd");
    fs::write(&bd, include_str!("../tests/fixtures/bd-hold-push.sh")).unwrap();
    fs::set_permissions(&bd, fs::Permissions::from_mode(0o755)).unwrap();
    fs::copy(&bd, home.join("dolt")).unwrap();
    fs::write(home.join("record-pids"), "").unwrap();
}

fn push_pids(home: &Path) -> [i32; 2] {
    let pids = fs::read_to_string(home.join("pids")).unwrap();
    let ids: Vec<i32> = pids
        .split_whitespace()
        .map(|s| s.parse().unwrap())
        .collect();
    let [client, descendant] = <[i32; 2]>::try_from(ids).unwrap();
    assert!(client > 1 && descendant > 1);
    [client, descendant]
}

fn assert_push_gone(home: &Path) {
    let [client, descendant] = push_pids(home);
    // SAFETY: this fixture owns the client. A successful wait here would
    // mean our caller left a zombie, and zero means the client survived.
    let result = unsafe { libc::waitpid(client, std::ptr::null_mut(), libc::WNOHANG) };
    let error = std::io::Error::last_os_error();
    if result == 0 {
        // SAFETY: only the still-running test client's isolated group.
        unsafe {
            libc::kill(-client, libc::SIGKILL);
            libc::waitpid(client, std::ptr::null_mut(), 0);
        }
    }
    assert_eq!(
        result, -1,
        "push client {client} survived or was not reaped"
    );
    assert_eq!(error.raw_os_error(), Some(libc::ECHILD));
    // An orphaned grandchild is collected by its new parent.
    let until = Instant::now() + Duration::from_secs(3);
    for pid in [client, descendant] {
        // SAFETY: signal zero tests for existence without sending a signal.
        while unsafe { libc::kill(pid, 0) } == 0 {
            assert!(Instant::now() < until, "push process {pid} survived");
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            std::io::Error::last_os_error().raw_os_error(),
            Some(libc::ESRCH)
        );
    }
}

#[test]
fn self_exec_ends_owned_beads_transfers() {
    const PHASE: &str = "VEGA_BD_PUSH_EXEC_TEST";
    let exe = std::env::current_exe().unwrap();
    let Ok(phase) = std::env::var(PHASE) else {
        for case in ["success", "failed"] {
            let dir = tempfile::tempdir().unwrap();
            let output = Command::new(&exe)
                .args([
                    "--exact",
                    "bdsync::worker_tests::self_exec_ends_owned_beads_transfers",
                    "--nocapture",
                ])
                .env_clear()
                .env("PATH", "/usr/bin:/bin")
                .env("HOME", dir.path())
                .env("XDG_STATE_HOME", dir.path().join("state"))
                .env("VEGA_POST_HOST", "testhost")
                .env(PHASE, case)
                .output()
                .unwrap();
            assert!(output.status.success(), "{case}: {output:?}");
            assert!(dir.path().join("done").exists());
        }
        return;
    };
    let home = std::path::PathBuf::from(std::env::var_os("HOME").unwrap());
    let lock = crate::service::lock(false).unwrap();
    let dirs = [home.join("client"), home.join("pipes")];
    if phase == std::process::id().to_string() {
        // Check before the new image's inherited-child waiters can run.
        for dir in &dirs {
            assert_push_gone(dir);
        }
        assert!(crate::service::take_handoff().is_some());
        fs::write(home.join("done"), "").unwrap();
        return;
    }
    let target = home.join("replacement");
    let mut upgrade = crate::service::Upgrade::at(target.clone(), Duration::ZERO);
    if phase == "failed" {
        fs::write(target, "not executable").unwrap();
    } else {
        std::os::unix::fs::symlink(exe, target).unwrap();
    }
    assert!(!upgrade.due());
    std::env::set_var(PHASE, std::process::id().to_string());
    let try_upgrade = |upgrade: &mut crate::service::Upgrade| {
        crate::upgrade_if_due(
            upgrade,
            &lock,
            true,
            &crate::Delivery::default(),
            &crate::Supervisor::default(),
            &[],
        );
    };
    // A busy handoff retries at the next quiet tick. There is no gap
    // between draining the active clients and excluding a fresh one.
    {
        let _held = bd::pause_for_exec(Duration::ZERO).unwrap();
        assert!(
            matches!(push(&home, Duration::from_secs(2)), Outcome::Unreachable(ref m) if m.contains("upgrade"))
        );
        try_upgrade(&mut upgrade);
        assert!(upgrade.due());
        assert!(crate::service::take_handoff().is_none());
    }
    for dir in &dirs {
        fs::create_dir(dir).unwrap();
        push_fixture(dir);
    }
    fs::write(dirs[1].join("inherit-pipes"), "").unwrap();
    let workers = dirs
        .clone()
        .map(|dir| thread::spawn(move || push(&dir, Duration::from_secs(30))));
    let until = Instant::now() + Duration::from_secs(5);
    while !dirs.iter().all(|dir| dir.join("pids").is_file()) {
        assert!(Instant::now() < until, "both clients must start");
        thread::sleep(Duration::from_millis(10));
    }
    // The second client has exited, but its descendant still owns the
    // pipes. Wait for that state before requesting cancellation.
    let [client, descendant] = push_pids(&dirs[1]);
    loop {
        let state = Command::new("ps")
            .args(["-o", "stat=", "-p", &client.to_string()])
            .output()
            .unwrap();
        let state = String::from_utf8_lossy(&state.stdout);
        if state.trim().starts_with('Z') || state.trim().is_empty() {
            break;
        }
        assert!(Instant::now() < until, "pipe owner did not exit: {state}");
        thread::sleep(Duration::from_millis(10));
    }
    // SAFETY: signal zero checks that the fixture's descendant still exists.
    assert_eq!(unsafe { libc::kill(descendant, 0) }, 0);
    // A different relay child must survive cancellation. Check it on the
    // failed-exec path where this image still owns its Child handle.
    let mut unrelated =
        (phase == "failed").then(|| Command::new("sleep").arg("8").spawn().unwrap());
    try_upgrade(&mut upgrade);
    assert_eq!(phase, "failed", "the replacement should have run");
    let other = unrelated.as_mut().unwrap();
    assert!(other.try_wait().unwrap().is_none());
    other.kill().unwrap();
    other.wait().unwrap();
    for (worker, dir) in workers.into_iter().zip(&dirs) {
        let outcome = worker.join().unwrap();
        assert!(
            matches!(outcome, Outcome::Unreachable(ref m) if m.contains("upgrade")),
            "{outcome:?}"
        );
        assert_push_gone(dir);
    }
    // A failed exec keeps the old relay running. It must admit new transfers.
    fs::remove_file(dirs[0].join("record-pids")).unwrap();
    assert_eq!(push(&dirs[0], Duration::from_secs(5)), Outcome::Ok);
    fs::write(home.join("done"), "").unwrap();
}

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

#[test]
fn central_start_and_reexec_skip_replication_and_keep_git_locations() {
    const PHASE: &str = "VEGA_CENTRAL_EXEC_TEST";
    let exe = std::env::current_exe().unwrap();
    let Ok(phase) = std::env::var(PHASE) else {
        let home = tempfile::tempdir().unwrap();
        let home = home.path().canonicalize().unwrap();
        let output = Command::new(&exe)
            .args(["--exact","bdsync::worker_tests::central_start_and_reexec_skip_replication_and_keep_git_locations","--nocapture"])
            .env_clear().env("PATH", "/usr/bin:/bin").env("HOME",&home)
            .env("VEGA_POST_HOST","testhost").env(PHASE,"start").output().unwrap();
        assert!(output.status.success(), "{output:?}");
        assert!(home.join("done").exists());
        return;
    };
    let home = std::path::PathBuf::from(std::env::var_os("HOME").unwrap());
    let lock = crate::service::lock(false).unwrap();
    if phase == "start" {
        fs::create_dir_all(home.join(".config/vega")).unwrap();
        fs::write(home.join(".config/vega/bd-central.toml"), "[broken").unwrap();
        let bd = home.join("bd");
        fs::write(&bd, "#!/bin/sh\ntouch \"$HOME/transfer\"\nexit 1\n").unwrap();
        fs::set_permissions(&bd, fs::Permissions::from_mode(0o700)).unwrap();
        register(&home, "project", &bd);
    }
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    spawn(tx);
    assert!(matches!(rx.try_recv(),Ok(Event::Log(s)) if s.contains("replication off")));
    assert!(rx.is_closed(), "a scheduler kept the channel open");
    assert!(stopped("testhost", "demo", &home, "DEMO", "conflict").is_empty());
    assert_eq!(vega_bd_sync::git::repos([]).len(), 1);
    assert!(matches!(
        push(&home, Duration::from_secs(2)),
        Outcome::Unreachable(_)
    ));
    assert!(!home.join("transfer").exists());
    let ci = ("tool ci".into(), "t2".into(), "build".into());
    if phase != "start" {
        assert_eq!(phase, std::process::id().to_string());
        assert_eq!(crate::Carry::from_handoff().mail, [ci]);
        fs::write(home.join("done"), "").unwrap();
        return;
    }
    let target = home.join("replacement");
    let mut upgrade = crate::service::Upgrade::at(target.clone(), Duration::ZERO);
    std::os::unix::fs::symlink(exe, target).unwrap();
    assert!(!upgrade.due());
    std::env::set_var(PHASE, std::process::id().to_string());
    crate::upgrade_if_due(
        &mut upgrade,
        &lock,
        true,
        &crate::Delivery::default(),
        &crate::Supervisor::default(),
        &[(AGENT.into(), "t1".into(), "stale".into()), ci],
    );
    panic!("expected replacement image");
}
