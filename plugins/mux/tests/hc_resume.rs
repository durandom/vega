#![cfg(all(unix, not(feature = "target-only")))]
//! After a reboot hc restores kept terminals with a shell: reopen and the
//! vegad boot pass resume claude, codex and pi in place (vega-0h4c.72).
//! One test: the in-process boot pass sets process-wide env.
use serde_json::Value;
use std::{fs, os::unix::fs::PermissionsExt, path::Path, process::Command};

fn mux(root: &Path) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_vega-mux"));
    c.env_clear()
        .env(
            "PATH",
            format!("{}:/usr/bin:/bin", root.join("bin").display()),
        )
        .env("HOME", root)
        .env("XDG_STATE_HOME", root.join("state"))
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("HC_TERMINAL_ID", "t7")
        .env("TEST_PARENT_PID", std::process::id().to_string())
        .env("VEGA_TEST_NATIVE_HOST", "fixture")
        .env("VEGA_POST_HOST", "test")
        .env("VEGA_TOKEN_BURN", "/nonexistent/token-burn")
        .env("VEGA_NATS_URL", "nats://127.0.0.1:1")
        .current_dir(root);
    c
}

fn ok(c: &mut Command) -> String {
    let o = c.output().unwrap();
    assert!(
        o.status.success(),
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    );
    String::from_utf8(o.stdout).unwrap()
}

fn sends(root: &Path) -> Vec<(String, String)> {
    fs::read_to_string(root.join("calls"))
        .unwrap()
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter(|v| v[0] == "send")
        .map(|v| (v[1].as_str().unwrap().into(), v[2].as_str().unwrap().into()))
        .collect()
}

/// Model the core loss: hc's keep put a login shell into each terminal.
fn lose_agents(root: &Path, addresses: &[&str]) {
    let path = root.join("terminals.json");
    let mut ts: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    for a in addresses {
        let t = &mut ts[*a];
        t["keep"] = true.into();
        t["foreground"] =
            serde_json::json!({"argv":["-zsh"],"name":"zsh","pid":t["pid"],"cwd":"/"});
        t["status"] = serde_json::json!({"state":"idle"});
    }
    fs::write(path, ts.to_string()).unwrap();
}

fn pi_session(root: &Path, cwd: &str, id: &str) {
    let dir = root.join(".pi/agent/sessions").join(format!(
        "--{}--",
        cwd.trim_start_matches('/').replace('/', "-")
    ));
    fs::create_dir_all(&dir).unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let (d, s) = (now.div_euclid(86_400), now.rem_euclid(86_400));
    // Civil from days (Howard Hinnant).
    let z = d + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    let ts = format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.000Z",
        s / 3600,
        s % 3600 / 60,
        s % 60
    );
    fs::write(
        dir.join(format!("x_{id}.jsonl")),
        format!(
            "{}\n",
            serde_json::json!({"type":"session","version":3,"id":id,"timestamp":ts,"cwd":cwd})
        ),
    )
    .unwrap();
}

#[test]
fn lost_agents_resume_in_place_by_reopen_and_boot_pass() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path().canonicalize().unwrap();
    let bin = root.join("bin");
    fs::create_dir(&bin).unwrap();
    for (name, text) in [
        ("renice", "#!/bin/sh\n"),
        ("hc", include_str!("fixtures/hc.py")),
        ("herdr-app", include_str!("fixtures/app.py")),
    ] {
        fs::write(bin.join(name), text).unwrap();
        fs::set_permissions(bin.join(name), fs::Permissions::from_mode(0o755)).unwrap();
    }
    fs::create_dir_all(root.join("config/herdr-app")).unwrap();
    fs::write(root.join("config/herdr-app/herdr-app.sock"), "").unwrap();
    let cwd = root.display().to_string();

    // t8 claude, t9 codex, t10 pi.
    for (name, kind) in [("wc", "claude"), ("wx", "codex"), ("wp", "pi")] {
        ok(mux(&root).args([
            "spawn", name, "--kind", kind, "--prompt", "task", "--", "--model", "m1",
        ]));
    }
    for (t, key) in [("t8", "CLAUDE_CODE_SESSION_ID"), ("t9", "CODEX_THREAD_ID")] {
        ok(mux(&root)
            .env("HC_TERMINAL_ID", t)
            .env(key, format!("s-{t}"))
            .args(["show", t]));
    }
    pi_session(&root, &cwd, "s-t10");

    // A live agent is no lost agent: reopen refuses as before.
    let o = mux(&root).args(["reopen", "wc"]).output().unwrap();
    assert!(String::from_utf8_lossy(&o.stdout).contains("agent_running"));

    // Permission may have changed since spawn. Recheck when resuming,
    // leaving Claude's direct command unchanged.
    let direnv = bin.join("direnv");
    fs::write(
        &direnv,
        "#!/bin/sh\nprintf '%s\\n' '{\"state\":{\"foundRC\":{\"allowed\":0}}}'\n",
    )
    .unwrap();
    fs::set_permissions(&direnv, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(root.join(".envrc"), "").unwrap();
    lose_agents(&root, &["t8", "t9", "t10"]);
    let out = ok(mux(&root).args(["reopen", "wc", "wx", "t10"]));
    assert!(
        out.contains("resumed: t8 (claude, session s-t8) in place"),
        "{out}"
    );
    let typed = sends(&root);
    assert_eq!(typed.len(), 3, "{typed:?}");
    let expect = [
        (
            "t8",
            "claude --dangerously-skip-permissions --effort medium --model m1 --resume s-t8",
        ),
        ("t9", "resume s-t9"),
        (
            "t10",
            "pi --approve --thinking medium --model m1 --session s-t10",
        ),
    ];
    for ((t, line), (et, tail)) in typed.iter().zip(expect) {
        assert_eq!(t, et);
        assert!(line.starts_with(&format!("cd {cwd} && ")), "{line}");
        assert!(
            line.contains(" GIT_SSH_COMMAND='ssh -o BatchMode=yes' "),
            "recorded env: {line}"
        );
        assert!(line.ends_with(tail), "{line}");
        assert!(!line.contains("task"), "the brief is not resent: {line}");
    }
    assert!(!typed[0].1.contains("direnv"), "{}", typed[0].1);
    assert!(
        typed[1].1.contains("direnv exec . codex --no-daemon"),
        "{}",
        typed[1].1
    );
    assert!(typed[2].1.contains("direnv exec . pi"), "{}", typed[2].1);
    assert!(
        typed[1].1.contains("-c model_reasoning_effort=medium"),
        "{}",
        typed[1].1
    );

    // The vegad boot pass: offer leaves one note and types nothing.
    std::env::set_var("PATH", format!("{}:/usr/bin:/bin", bin.display()));
    std::env::set_var("HOME", &root);
    std::env::set_var("XDG_STATE_HOME", root.join("state"));
    std::env::set_var("XDG_CONFIG_HOME", root.join("config"));
    std::env::set_var("TEST_PARENT_PID", std::process::id().to_string());
    std::env::set_var("VEGA_TEST_NATIVE_HOST", "fixture");
    std::env::set_var("VEGA_POST_HOST", "test");
    std::env::remove_var("HC_TERMINAL_ID");
    std::env::set_var("VEGA_BOOT_EPOCH", "boot-1");
    use vega_herdr::resume::{mode, BootPoll, BootRecovery, Mode};
    let mut recovery = BootRecovery::default();
    assert_eq!(mode(), Mode::Auto, "missing resume.toml means auto");
    fs::create_dir_all(root.join("config/vega")).unwrap();
    fs::write(root.join("config/vega/resume.toml"), "mode = \"offer\"\n").unwrap();
    assert_eq!(mode(), Mode::Offer);
    let BootPoll::Finished(pass) = recovery.poll(mode()).unwrap() else {
        panic!("expected boot pass")
    };
    assert_eq!(pass.offered, ["t8", "t9", "t10"]);
    assert_eq!(sends(&root).len(), 3);
    let notes = vega_herdr::notes::Store::local().unwrap().list();
    let note = notes.iter().find(|n| n.kind == "resume").unwrap();
    assert_eq!(note.cmd.as_deref(), Some("vega mux reopen t8 t9 t10"));
    assert_eq!(
        recovery.poll(mode()).unwrap(),
        BootPoll::AlreadyHandled,
        "once per boot"
    );

    // auto on the next boot: vegad types the same lines itself.
    fs::write(root.join("config/vega/resume.toml"), "mode = \"auto\"\n").unwrap();
    std::env::set_var("VEGA_BOOT_EPOCH", "boot-2");
    // A successful list before restore, then only one of the recorded
    // shells. Neither sample consumes this boot or starts any agent.
    let path = root.join("terminals.json");
    std::env::set_var("TEST_LIVE_FAILURE", "unavailable");
    assert!(recovery.poll(mode()).is_err());
    std::env::remove_var("TEST_LIVE_FAILURE");
    let restored = fs::read(&path).unwrap();
    let all: Value = serde_json::from_slice(&restored).unwrap();
    for sample in [serde_json::json!({}), serde_json::json!({"t8":all["t8"]})] {
        fs::write(&path, sample.to_string()).unwrap();
        assert_eq!(recovery.poll(mode()).unwrap(), BootPoll::Restoring);
        assert_eq!(
            fs::read_to_string(root.join("state/vega/resume/epoch")).unwrap(),
            "boot-1"
        );
        assert_eq!(sends(&root).len(), 3);
    }
    fs::write(&path, restored).unwrap();
    let BootPoll::Finished(pass) = recovery.poll(mode()).unwrap() else {
        panic!("expected boot pass")
    };
    assert_eq!(pass.resumed, ["t8", "t9", "t10"], "{:?}", pass.failed);
    let typed = sends(&root);
    assert_eq!(typed[3..], typed[..3]);
    fs::remove_file(root.join(".envrc")).unwrap();

    // Hand-started keep agents: an ordinary vega-mux call records them,
    // without claim. A second call refreshes /clear or resumed session IDs.
    let mut ts: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    for (id, kind) in [("t11", "claude"), ("t12", "codex")] {
        ts[id] = serde_json::json!({"address":id,"name":kind,"state":"live","keep":true,
            "labels":{},"argv":[],"created_ms":0,"screen":"exact","cols":80,"rows":24,
            "pid":std::process::id(), "cwd":cwd,
            "foreground":{"name":kind,"argv":[kind,"--model","hand-model"],"cwd":cwd,"pid":std::process::id()},
            "status":{"app":kind,"state":"idle"}});
    }
    fs::write(&path, ts.to_string()).unwrap();
    for (id, kind, key) in [
        ("t11", "claude", "CLAUDE_CODE_SESSION_ID"),
        ("t12", "codex", "CODEX_THREAD_ID"),
    ] {
        for session in ["first", "current"] {
            ok(mux(&root)
                .env("HC_TERMINAL_ID", id)
                .env(key, session)
                .env("BEADS_ACTOR", "test/uac")
                .args(["show", id]));
        }
        let r = vega_herdr::state::spawn_of_on(None, id, kind, kind).unwrap();
        assert_eq!(r.session.as_deref(), Some("current"));
        assert_eq!(r.cwd, cwd);
        assert_eq!(r.env, ["BEADS_ACTOR=test/uac"]);
        assert!(r.argv.ends_with(&["--model".into(), "hand-model".into()]));
    }
    // Existing Claude SessionStart hook supplies a session even without session env.
    let mut hook = mux(&root)
        .env("HC_TERMINAL_ID", "t11")
        .args(["hook", "state"])
        .stdin(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    use std::io::Write;
    hook.stdin
        .take()
        .unwrap()
        .write_all(br#"{"hook_event_name":"SessionStart","session_id":"current","source":"clear"}"#)
        .unwrap();
    assert!(hook.wait().unwrap().success());

    // Scan adopts explicit resume argv and leaves existing spawned metadata alone.
    let spawned = vega_herdr::state::spawn_of_on(None, "t8", "wc", "claude").unwrap();
    let snapshot = serde_json::to_value(&spawned).unwrap();
    let explicit = serde_json::json!({"address":"t13","name":"manual","state":"live","keep":true,
        "pid":std::process::id(), "foreground":{"argv":["codex","resume","scan-session"],"cwd":cwd},
        "status":{"app":"codex"}});
    vega_herdr::resume::record_scan(&serde_json::json!({"terminals":[explicit,
        {"address":"t8","name":"wc","state":"live","keep":true,
         "foreground":{"argv":["claude","--resume","wrong"],"cwd":cwd}}]}));
    let scanned = vega_herdr::state::spawn_of_on(None, "t13", "manual", "codex").unwrap();
    assert_eq!(scanned.session.as_deref(), Some("scan-session"));
    assert_eq!(
        serde_json::to_value(vega_herdr::state::spawn_of_on(None, "t8", "wc", "claude").unwrap())
            .unwrap(),
        snapshot
    );

    lose_agents(&root, &["t11", "t12"]);
    std::env::set_var("VEGA_BOOT_EPOCH", "boot-3");
    // The scan-only t13 above represents a deliberately closed agent.
    let mut ts: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    ts["t13"] = ts["t11"].clone();
    ts["t13"]["address"] = "t13".into();
    ts["t13"]["name"] = "manual".into();
    ts["t13"]["state"] = "finished".into();
    fs::write(&path, ts.to_string()).unwrap();
    let BootPoll::Finished(pass) = recovery.poll(Mode::Auto).unwrap() else {
        panic!("expected hand-started recovery")
    };
    assert_eq!(recovery.poll(Mode::Auto).unwrap(), BootPoll::AlreadyHandled);
    assert!(pass.failed.is_empty(), "{:?}", pass.failed);
    assert!(pass.resumed.contains(&"t11".into()));
    assert!(pass.resumed.contains(&"t12".into()));
    let typed = sends(&root);
    for id in ["t11", "t12"] {
        let line = &typed.iter().find(|(t, _)| t == id).unwrap().1;
        assert!(line.contains("BEADS_ACTOR=test/uac"));
        assert!(line.contains("--model hand-model"));
        assert!(line.ends_with(if id == "t11" {
            "--resume current"
        } else {
            "resume current"
        }));
    }

    // Off acknowledges the new boot even if the core is unavailable.
    std::env::set_var("VEGA_BOOT_EPOCH", "boot-4");
    std::env::set_var("TEST_LIVE_FAILURE", "unavailable");
    assert_eq!(
        recovery.poll(Mode::Off).unwrap(),
        BootPoll::Finished(Default::default())
    );
    assert_eq!(recovery.poll(Mode::Auto).unwrap(), BootPoll::AlreadyHandled);
    assert_eq!(sends(&root), typed);

    // The existing boot marker predates server.status. Learn a baseline
    // on upgrade, including after a temporarily unusable status, without
    // replaying an already handled boot or guessing from shell inventory.
    let status = root.join("core-status.json");
    let core = |id: &str, pid: u32, uptime: u64| {
        fs::write(&status, serde_json::json!({
            "core":{"id":id,"name":"fixture"}, "version":"0.1.19", "pid":pid, "uptime_ms":uptime,
            "holders":[], "live":5, "finished":1
        }).to_string()).unwrap();
    };
    fs::write(&status, r#"{"pid":42}"#).unwrap();
    let mut recovery = BootRecovery::default();
    assert_eq!(recovery.poll(Mode::Auto).unwrap(), BootPoll::AlreadyHandled);
    core("kept", 42, 8000);
    assert_eq!(recovery.poll(Mode::Auto).unwrap(), BootPoll::AlreadyHandled);
    let stamp = root.join("state/vega/resume/core.json");
    let baseline = fs::read(&stamp).unwrap();
    assert_eq!(sends(&root), typed);

    // The first status call on reconnect can fail even if the event stream
    // stays healthy. Schedule a retry without requiring another snapshot.
    std::env::set_var("TEST_STATUS_FAILURE", "1");
    core("kept", 43, 200);
    assert!(recovery.poll(Mode::Auto).unwrap_err().is_unavailable());
    std::env::remove_var("TEST_STATUS_FAILURE");
    assert_eq!(fs::read(&stamp).unwrap(), baseline);
    // The core restarted but the OS did not. Neither list failure
    // nor a partial restore consumes this process change.
    assert!(recovery.poll(Mode::Auto).is_err());
    std::env::remove_var("TEST_LIVE_FAILURE");
    lose_agents(&root, &["t8", "t9", "t10", "t11", "t12"]);
    let restored = fs::read(&path).unwrap();
    fs::write(&path, "{}").unwrap();
    assert_eq!(recovery.poll(Mode::Auto).unwrap(), BootPoll::Restoring);
    assert_eq!(fs::read(&stamp).unwrap(), baseline);
    assert_eq!(sends(&root), typed);
    fs::write(&path, restored).unwrap();
    // A vegad re-exec during restore still sees the previous completed PID.
    let mut recovery = BootRecovery::default();
    let BootPoll::Finished(pass) = recovery.poll(Mode::Auto).unwrap() else {
        panic!("missed core restart")
    };
    assert!(pass.failed.is_empty(), "{:?}", pass.failed);
    assert_eq!(pass.resumed.len(), 5);
    let once = sends(&root);
    assert_eq!(once.len(), typed.len() + 5);
    assert_eq!(recovery.poll(Mode::Auto).unwrap(), BootPoll::AlreadyHandled);
    core("kept", 43, 9000);
    let mut recovery = BootRecovery::default();
    assert_eq!(recovery.poll(Mode::Auto).unwrap(), BootPoll::AlreadyHandled);
    assert_eq!(sends(&root), once);
    // Reused PID with lower uptime is also a new process. A different
    // permanent identity (state replacement) is not restart evidence.
    core("kept", 43, 100);
    assert!(matches!(
        recovery.poll(Mode::Offer).unwrap(),
        BootPoll::Finished(_)
    ));
    assert_eq!(recovery.poll(Mode::Auto).unwrap(), BootPoll::AlreadyHandled);
    // A replacement while a restart is pending invalidates the old
    // evidence. Do not send anything if identity becomes unavailable.
    lose_agents(&root, &["t8", "t9", "t10", "t11", "t12"]);
    let restored = fs::read(&path).unwrap();
    fs::write(&path, "{}").unwrap();
    core("kept", 44, 20);
    assert_eq!(recovery.poll(Mode::Auto).unwrap(), BootPoll::Restoring);
    fs::write(&path, restored).unwrap();
    fs::write(&status, "{}").unwrap();
    assert!(recovery.poll(Mode::Auto).is_err());
    core("replacement", 45, 10);
    assert_eq!(recovery.poll(Mode::Auto).unwrap(), BootPoll::AlreadyHandled);
    core("replacement", 0, 0);
    assert_eq!(recovery.poll(Mode::Auto).unwrap(), BootPoll::AlreadyHandled);
    assert_eq!(sends(&root), once);
    // While disabled, forget the last observation. Turning recovery on
    // must not replay restarts from that interval.
    core("replacement", 46, 15);
    assert_eq!(recovery.poll(Mode::Off).unwrap(), BootPoll::AlreadyHandled);
    assert!(!stamp.exists());
    let mut recovery = BootRecovery::default();
    assert_eq!(recovery.poll(Mode::Auto).unwrap(), BootPoll::AlreadyHandled);
    assert_eq!(sends(&root), once);
}
