#![cfg(all(unix, not(feature = "target-only")))]
use serde_json::Value;
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::Path,
    process::{Command, Output},
};
struct Fixture(tempfile::TempDir, std::os::unix::net::UnixListener);
impl Fixture {
    fn new() -> Self {
        let d = tempfile::tempdir().unwrap();
        let bin = d.path().join("bin");
        fs::create_dir(&bin).unwrap();
        // set_machine treats the output of hostname -s as local. Our
        // controller must be distinct from all simulated targets, including
        // triton when the suite runs on triton itself.
        for (name, text) in [
            ("hostname", "#!/bin/sh\necho fixture\n"),
            ("renice","#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"$HOME/renice-calls\"\n"),
            ("hc",include_str!("fixtures/hc.py")),
            ("herdr-app",include_str!("fixtures/app.py")),
            ("lanista","#!/bin/sh\necho '{\"overlay\":{\"loaded\":false,\"route_count\":0},\"routes\":{}}'\n"),
        ] {
            fs::write(bin.join(name), text).unwrap();
            fs::set_permissions(bin.join(name), fs::Permissions::from_mode(0o755)).unwrap();
        }
        fs::create_dir_all(d.path().join("config/herdr-app")).unwrap();
        let socket = std::os::unix::net::UnixListener::bind(
            d.path().join("config/herdr-app/herdr-app.sock"),
        )
        .unwrap();
        socket.set_nonblocking(true).unwrap();
        Self(d, socket)
    }
    fn root(&self) -> &Path {
        self.0.path()
    }
    fn cmd(&self) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_vega-mux"));
        // Detection probes connectivity; accept them before the next subprocess.
        while self.1.accept().is_ok() {}
        c.env_clear()
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", self.root().join("bin").display()),
            )
            .env("HOME", self.root())
            .env("XDG_STATE_HOME", self.root().join("state"))
            .env("XDG_CONFIG_HOME", self.root().join("config"))
            .env("HC_TERMINAL_ID", "t7")
            .env("TEST_PARENT_PID", std::process::id().to_string())
            .env("VEGA_TEST_NATIVE_HOST", "fixture")
            .env("VEGA_POST_HOST", "test")
            .env("VEGA_TOKEN_BURN", "/nonexistent/token-burn")
            .env("VEGA_LANISTA_BIN", self.root().join("bin/lanista"))
            .env("VEGA_NATS_URL", "nats://127.0.0.1:1")
            .current_dir(self.root());
        c
    }
    fn run(&self, args: &[&str]) -> String {
        let o = self.cmd().args(args).output().unwrap();
        success(o)
    }
    fn calls(&self) -> Vec<Value> {
        fs::read_to_string(self.root().join("calls"))
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }
    fn spawn(&self) {
        self.run(&[
            "spawn",
            "worker",
            "--kind",
            "codex",
            "--prompt",
            "do the task",
            "--env",
            "SPECIAL=a b $literal",
            "--",
            "-m",
            "chosen",
        ]);
    }
}
fn success(o: Output) -> String {
    assert!(
        o.status.success(),
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    );
    String::from_utf8(o.stdout).unwrap()
}

fn api_switch(f: &Fixture, enabled: bool) {
    fs::create_dir_all(f.root().join("config/vega")).unwrap();
    fs::write(
        f.root().join("config/vega/api.toml"),
        format!("ui = {enabled}\n"),
    )
    .unwrap();
}

fn fake_ui_api(f: &Fixture, unavailable: bool) -> std::thread::JoinHandle<Value> {
    use std::io::{BufRead, BufReader, Write};
    fs::create_dir_all(f.root().join("state/vega")).unwrap();
    let listener =
        std::os::unix::net::UnixListener::bind(f.root().join("state/vega/vegad.sock")).unwrap();
    let root = f.root().to_path_buf();
    std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(std::time::Duration::from_secs(8)))
            .unwrap();
        let mut io = BufReader::new(stream);
        let mut line = String::new();
        io.read_line(&mut line).unwrap();
        let hello: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(hello["method"], "hello");
        writeln!(io.get_mut(), "{}", serde_json::json!({"id":hello["id"],"result":{"version":"fixture","schema":1,"methods":[]}})).unwrap();
        line.clear();
        io.read_line(&mut line).unwrap();
        let request: Value = serde_json::from_str(&line).unwrap();
        // Both placement and focus refer to an existing mux terminal.
        let terminals: Value =
            serde_json::from_slice(&fs::read(root.join("terminals.json")).unwrap()).unwrap();
        assert!(terminals
            .get(request["params"]["terminal"].as_str().unwrap())
            .is_some());
        let reply = if unavailable && request["method"] == "ui.owner_tab" {
            serde_json::json!({"id":request["id"],"error":{"code":"unknown_method","message":"unknown API method","hint":"call hello for the method list"}})
        } else if unavailable {
            serde_json::json!({"id":request["id"],"error":{"code":"ui_unavailable","message":"no screen","hint":"connect a UI"}})
        } else {
            serde_json::json!({"id":request["id"],"result":{"ok":true}})
        };
        writeln!(io.get_mut(), "{reply}").unwrap();
        request
    })
}

#[test]
fn api_ui_off_makes_no_api_connection() {
    let f = Fixture::new();
    api_switch(&f, false);
    fs::create_dir_all(f.root().join("state/vega")).unwrap();
    let listener =
        std::os::unix::net::UnixListener::bind(f.root().join("state/vega/vegad.sock")).unwrap();
    listener.set_nonblocking(true).unwrap();
    f.spawn();
    assert!(matches!(listener.accept(), Err(e) if e.kind() == std::io::ErrorKind::WouldBlock));
    assert_eq!(
        f.calls().iter().find(|c| c[0] == "run").unwrap()[1]["labels"]["herdr.space"],
        "s1"
    );
}

#[test]
fn api_ui_on_places_after_spawn_and_focuses_through_vegad() {
    let f = Fixture::new();
    api_switch(&f, true);
    let server = fake_ui_api(&f, false);
    f.spawn();
    let request = server.join().unwrap();
    assert_eq!(request["method"], "ui.place");
    assert_eq!(request["params"]["hint"]["parent"], "t7");
    assert!(!f.root().join("app-calls").exists());
    let state = f.root().join("state/vega");
    fs::write(
        state.join("waiting.json"),
        serde_json::json!({"panes":{"t8":{"status":"done","since":1}}}).to_string(),
    )
    .unwrap();
    fs::remove_file(state.join("vegad.sock")).unwrap();
    let server = fake_ui_api(&f, false);
    f.run(&["next"]);
    assert_eq!(server.join().unwrap()["method"], "ui.focus");
    assert!(!f.root().join("app-calls").exists());
}

#[test]
fn api_ui_no_screen_still_spawns_and_down_vegad_falls_back() {
    let f = Fixture::new();
    api_switch(&f, true);
    let server = fake_ui_api(&f, true);
    let output = f
        .cmd()
        .args(["spawn", "worker", "--kind", "codex", "--", "-m", "chosen"])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    assert!(success(output).contains("pane: t8"));
    assert!(stderr.contains("ui_unavailable"), "{stderr}");
    assert_eq!(server.join().unwrap()["method"], "ui.place");
    assert!(!f.root().join("app-calls").exists());
    let state = f.root().join("state/vega");
    fs::write(
        state.join("waiting.json"),
        serde_json::json!({"panes":{"t8":{"status":"done","since":1}}}).to_string(),
    )
    .unwrap();
    fs::remove_file(state.join("vegad.sock")).unwrap();
    let server = fake_ui_api(&f, true);
    let output = f.cmd().args(["next"]).output().unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stdout).contains("ui_unavailable"));
    assert_eq!(server.join().unwrap()["method"], "ui.focus");
    assert!(!f.root().join("app-calls").exists());

    let f = Fixture::new();
    api_switch(&f, true);
    let output = f
        .cmd()
        .args(["spawn", "worker", "--kind", "codex", "--", "-m", "chosen"])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    assert!(success(output).contains("pane: t8"));
    assert!(stderr.contains("using in-process UI"));
    assert_eq!(
        f.calls().iter().find(|c| c[0] == "run").unwrap()[1]["labels"]["herdr.space"],
        "s1"
    );
    let state = f.root().join("state/vega");
    fs::write(
        state.join("waiting.json"),
        serde_json::json!({"panes":{"t8":{"status":"done","since":1}}}).to_string(),
    )
    .unwrap();
    let output = f.cmd().args(["next"]).output().unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    success(output);
    assert!(stderr.contains("using in-process UI"));
    assert!(fs::read_to_string(f.root().join("app-calls"))
        .unwrap()
        .contains("agent.focus --terminal t8"));
}

#[test]
fn api_ui_remote_spawn_keeps_the_terminal_before_placement() {
    let f = Fixture::new();
    api_switch(&f, true);
    let server = fake_ui_api(&f, false);
    success(
        f.cmd()
            .env("TEST_MACHINES", REMOTE_MACHINES)
            .args([
                "spawn",
                "worker",
                "--kind",
                "codex",
                "--machine",
                "remote",
                "--cwd",
                "/repo",
                "--",
                "-m",
                "chosen",
            ])
            .output()
            .unwrap(),
    );
    let request = server.join().unwrap();
    assert_eq!(request["params"]["terminal"], "remote/t8");
    assert_eq!(
        f.calls().iter().find(|c| c[0] == "run").unwrap()[1]["keep"],
        true
    );
}

#[test]
fn live_inventory_is_complete_single_host_and_preserves_unknown_cwd() {
    let f = Fixture::new();
    let link = f.root().join("linked");
    std::os::unix::fs::symlink(f.root(), &link).unwrap();
    let mut rows = serde_json::json!({
        "t8": {"address":"t8","state":"live","name":"shell","cwd":link},
        "t9": {"address":"t9","state":"live","name":"unknown","cwd":"/no/such/live-cwd"},
        "t10": {"address":"t10","state":"finished","name":"old"},
        "retired": {"address":"w1:p2","state":"live","name":"retired"},
        "retired-prefixed": {"address":"herdr:w1:p3","state":"live","name":"retired"},
        "retired-remote": {"address":"herdr:io/w1:p4","state":"live","name":"retired"},
        "io/t11": {"address":"io/t11","state":"live","name":"remote","cwd":"/remote"}
    });
    for row in rows.as_object_mut().unwrap().values_mut() {
        for (key, value) in serde_json::json!({"labels":{},"argv":[],"cwd":"", "created_ms":0,"screen":"","cols":80,"rows":24}).as_object().unwrap() {
            if row.get(key).is_none() {
                row[key] = value.clone();
            }
        }
    }
    fs::write(f.root().join("terminals.json"), rows.to_string()).unwrap();
    let v: Value = serde_json::from_str(&f.run(&["live", "--json"])).unwrap();
    assert_eq!(v["schema"], 1);
    assert_eq!(v["host"], "test");
    assert!(v["at"].as_u64().unwrap() > 0);
    let rows = v["terminals"].as_array().unwrap();
    assert_eq!(rows.len(), 3);
    let shell = rows.iter().find(|r| r["id"] == "t8").unwrap();
    assert_eq!(
        shell["cwd"],
        f.root().canonicalize().unwrap().to_str().unwrap()
    );
    assert!(shell.get("agent").is_none());
    assert!(shell.get("session").is_none());
    let unknown = rows.iter().find(|r| r["id"] == "t9").unwrap();
    assert!(unknown["cwd"].is_null());
    assert!(unknown["launch_cwd"].is_null());
    fs::write(f.root().join("terminals.json"), "{}").unwrap();
    let o = f
        .cmd()
        .env("TEST_HIDE_PARENT", "1")
        .args(["live", "--json"])
        .output()
        .unwrap();
    let v: Value = serde_json::from_str(&success(o)).unwrap();
    assert_eq!(v["terminals"], serde_json::json!([]));
}

#[test]
fn live_inventory_errors_never_print_an_empty_or_partial_list() {
    let f = Fixture::new();
    for failure in ["unavailable", "timeout", "hang", "json", "shape", "row"] {
        let output = f
            .cmd()
            .env("TEST_LIVE_FAILURE", failure)
            .args(["live", "--json"])
            .output()
            .unwrap();
        assert!(!output.status.success(), "{failure}");
        assert!(output.stdout.is_empty(), "{failure}: {:?}", output.stdout);
        assert!(!output.stderr.is_empty(), "{failure}");
    }
    let output = f.cmd().args(["live", "--typo"]).output().unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
}

#[test]
fn shared_ui_inventory_still_ignores_unparseable_backend_rows() {
    let f = Fixture::new();
    let out = f
        .cmd()
        .env("TEST_LIVE_FAILURE", "row")
        .args(["ls", "--json"])
        .output()
        .unwrap();
    let value: Value = serde_json::from_str(&success(out)).unwrap();
    assert_eq!(value["terminals"].as_array().unwrap().len(), 1);
    assert_eq!(value["terminals"][0]["id"]["id"], "t7");
}

#[test]
fn live_inventory_remote_realpath_is_batched_and_fails_closed() {
    let f = Fixture::new();
    let link = f.root().join("remote-link");
    std::os::unix::fs::symlink(f.root(), &link).unwrap();
    fs::write(
        f.root().join("terminals.json"),
        serde_json::json!({
            "io/t8": {"address":"io/t8","state":"live","name":"shell","cwd":link,
                "labels":{},"argv":[],"created_ms":0,"screen":"","cols":80,"rows":24}
        })
        .to_string(),
    )
    .unwrap();
    let v: Value = serde_json::from_str(&f.run(&["live", "--json", "--machine", "io"])).unwrap();
    assert_eq!(v["host"], "io");
    assert_eq!(v["terminals"].as_array().unwrap().len(), 1);
    assert_eq!(v["terminals"][0]["id"], "io/t8");
    assert_eq!(
        v["terminals"][0]["cwd"],
        f.root().canonicalize().unwrap().to_str().unwrap()
    );
    assert_eq!(f.calls().iter().filter(|c| c[0] == "exec").count(), 1);
    for failure in ["exit", "timeout", "truncated", "json", "short"] {
        let output = f
            .cmd()
            .env("TEST_LIVE_EXEC_FAILURE", failure)
            .args(["live", "--json", "--machine", "io"])
            .output()
            .unwrap();
        assert!(!output.status.success(), "{failure}");
        assert!(output.stdout.is_empty(), "{failure}: {:?}", output.stdout);
    }
}

const RUN_TAB: &[&str] = &[
    "run",
    "--tab",
    "--json",
    "--name",
    "dashboard",
    "--cwd",
    "/tmp",
    "--",
    "top",
];

#[test]
fn run_tab_uses_only_the_owners_app_and_no_parent() {
    for remote in [false, true] {
        let f = Fixture::new();
        // A remote space can show the same path. Even when it is
        // selected, only a space local to the program may receive the tab.
        let mut spaces = vec![
            serde_json::json!({"id":"peer/s1","machine":"peer","folder":"/tmp","active":true,"tabs":[]}),
        ];
        if remote {
            spaces.push(serde_json::json!({"id":"local","machine":null,"folder":"/tmp","tabs":[]}));
        }
        fs::write(
            f.root().join("app-ls.json"),
            serde_json::json!({"spaces":spaces}).to_string(),
        )
        .unwrap();
        let mut cmd = f.cmd();
        if remote {
            cmd.args(["--machine", "remote"])
                .env("TEST_APP_HOST", "remote");
        }
        let out = cmd.args(RUN_TAB).output().unwrap();
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            out.status.success() && !stderr.contains("warning:"),
            "{stderr}"
        );
        let t: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(t["id"]["id"], "t8");
        let calls = f.calls();
        let runs: Vec<_> = calls.iter().filter(|c| c[0] == "run").collect();
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0][1]["no_parent"], true);
        assert_eq!(runs[0][1]["argv"], serde_json::json!(["top"]));
        let exec: Vec<_> = calls.iter().filter(|c| c[0] == "exec").collect();
        if remote {
            assert_eq!(t["id"]["machine"], "remote");
            assert_eq!(exec.len(), 2);
            assert!(exec.iter().all(|e| e[2] == "remote"));
        } else {
            assert!(exec.is_empty());
        }
        let labels: Vec<_> = calls.iter().filter(|c| c[0] == "label").collect();
        assert_eq!(labels.len(), 1);
        assert_eq!(labels[0][1], if remote { "remote/t8" } else { "t8" });
        assert_eq!(
            labels[0][2],
            if remote {
                "herdr.space=local"
            } else {
                "herdr.space=vega:sp:t8"
            }
        );
        assert_eq!(
            fs::read_to_string(f.root().join("app-calls")).unwrap(),
            "ls\nls\n"
        );
        assert!(!calls.iter().any(|c| c[0] == "kill" || c[0] == "rm"));
    }
}

#[test]
fn run_tab_skips_parented_programs_and_refuses_reserved_slots() {
    let f = Fixture::new();
    for label in [
        "vega.window=console",
        "herdr.space=s1",
        "vega.mode=headless",
        "vega.kind=codex",
    ] {
        let out = f
            .cmd()
            .args(["run", "--tab", "--json", "--meta", label, "--", "top"])
            .output()
            .unwrap();
        assert!(!out.status.success());
        assert!(String::from_utf8_lossy(&out.stdout).contains("usage"));
    }
    assert!(!f.root().join("calls").exists() || !f.calls().iter().any(|c| c[0] == "run"));
    let out = f
        .cmd()
        .env("TEST_RUN_PARENT", "t7")
        .args(RUN_TAB)
        .output()
        .unwrap();
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("not_standalone"),
        "{out:?}"
    );
    let _: Value = serde_json::from_str(&success(out)).unwrap();
    assert!(!f.root().join("app-calls").exists());
}

#[test]
fn run_tab_preserves_unlabelled_panes_and_existing_space_ids() {
    for placed in [true, false] {
        let f = Fixture::new();
        let address = if placed { "t8" } else { "t3" };
        let view = serde_json::json!({"spaces":[{"id":"vega:sp:t8","folder":"/another","tabs":[{"id":"older","terminals":[{"terminal":address}]}]}]});
        fs::write(f.root().join("app-ls.json"), view.to_string()).unwrap();
        let out = f.cmd().args(RUN_TAB).output().unwrap();
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success());
        let calls = f.calls();
        let labels: Vec<_> = calls.iter().filter(|c| c[0] == "label").collect();
        if placed {
            assert!(stderr.contains("already_placed"), "{stderr}");
            assert!(labels.is_empty());
        } else {
            assert!(!stderr.contains("warning:"), "{stderr}");
            assert_eq!(labels.len(), 1);
            assert_eq!(labels[0][2], "herdr.space=vega:sp:t8:1");
        }
    }
}

#[test]
fn run_tab_leaves_a_concurrent_placement_intact() {
    let f = Fixture::new();
    fs::write(f.root().join("app-ls.json"), r#"{"spaces":[]}"#).unwrap();
    let out = f
        .cmd()
        .env("TEST_RACING_TAB", "1")
        .args(RUN_TAB)
        .output()
        .unwrap();
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("not_standalone"),
        "{out:?}"
    );
    let _: Value = serde_json::from_str(&success(out)).unwrap();
    assert!(!f.calls().iter().any(|c| c[0] == "label"));
    let ts: Value =
        serde_json::from_slice(&fs::read(f.root().join("terminals.json")).unwrap()).unwrap();
    assert_eq!(ts["t8"]["labels"]["herdr.space"], "elsewhere");
}

#[test]
fn run_tab_unavailable_keeps_the_program_and_does_not_retry_elsewhere() {
    let f = Fixture::new();
    let out = f
        .cmd()
        .args(["--machine", "remote"])
        .args(RUN_TAB)
        .output()
        .unwrap();
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("tab was not confirmed"),
        "{out:?}"
    );
    let _: Value = serde_json::from_str(&success(out)).unwrap();
    assert_eq!(f.calls().iter().filter(|c| c[0] == "run").count(), 1);
    assert_eq!(f.calls().iter().filter(|c| c[0] == "exec").count(), 1);
    assert!(!f.root().join("app-calls").exists());
}

#[test]
fn run_tab_warns_if_the_owner_never_lists_the_new_pane() {
    let f = Fixture::new();
    fs::write(f.root().join("app-ls.json"), r#"{"spaces":[]}"#).unwrap();
    let out = f
        .cmd()
        .env("TEST_NO_ADOPTION", "1")
        .args(RUN_TAB)
        .output()
        .unwrap();
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("tab was not confirmed"),
        "{out:?}"
    );
    let _: Value = serde_json::from_str(&success(out)).unwrap();
    assert_eq!(f.calls().iter().filter(|c| c[0] == "run").count(), 1);
    assert_eq!(f.calls().iter().filter(|c| c[0] == "label").count(), 1);
    assert!(!f
        .calls()
        .iter()
        .any(|c| c[0] == "kill" || c[0] == "rm" || c[0] == "exec"));
}

#[test]
fn run_tab_routes_to_vegad_only_when_requested() {
    let f = Fixture::new();
    api_switch(&f, true);
    let server = fake_ui_api(&f, false);
    f.run(&["run", "--name", "plain", "--cwd", "/tmp", "--", "sh"]);
    f.run(RUN_TAB);
    let request = server.join().unwrap();
    assert_eq!(request["method"], "ui.owner_tab");
    assert_eq!(request["params"]["terminal"], "t9");
    assert!(!f.root().join("app-calls").exists());
}

#[test]
fn run_tab_on_an_older_vegad_never_retries_as_generic_placement() {
    let f = Fixture::new();
    api_switch(&f, true);
    let server = fake_ui_api(&f, true);
    let out = f.cmd().args(RUN_TAB).output().unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("unknown_method"), "{stderr}");
    let _: Value = serde_json::from_str(&success(out)).unwrap();
    assert_eq!(server.join().unwrap()["method"], "ui.owner_tab");
    assert_eq!(f.calls().iter().filter(|c| c[0] == "run").count(), 1);
    assert!(!f.calls().iter().any(|c| c[0] == "label"));
    assert!(!f.root().join("app-calls").exists());
}

#[test]
fn run_tab_refuses_a_disallowed_target_before_starting_a_program() {
    let f = Fixture::new();
    let out = f
        .cmd()
        .env("VEGA_POST_HOST", "puck")
        .env("VEGA_POST_INBOX_ONLY", "puck")
        .args(["--machine", "remote"])
        .args(RUN_TAB)
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("machine_direction"),
        "{out:?}"
    );
    // The global caller probe can look up the caller on the local core.
    // No program or machine operation may have reached the remote host.
    let calls = f.calls();
    assert!(
        calls
            .iter()
            .all(|c| { c[0] == "connect" || (c[0] == "get" && c[1] == "t7") }),
        "{calls:?}"
    );
    assert!(!f.root().join("app-calls").exists());
}

#[test]
fn ui_inventory_and_background_programs_use_the_typed_mux_contract() {
    let f = Fixture::new();
    let created: Value = serde_json::from_str(&f.run(&[
        "run",
        "--json",
        "--keep",
        "--name",
        "console",
        "--cwd",
        "/tmp",
        "--meta",
        "vega.window=console",
        "--",
        "sh",
        "-c",
        "literal $argument",
    ]))
    .unwrap();
    assert_eq!(created["id"]["id"], "t8");
    assert_eq!(created["state"], "Live");
    assert_eq!(created["meta"]["vega.window"], "console");
    let calls = f.calls();
    let spec = &calls.iter().find(|c| c[0] == "run").unwrap()[1];
    assert_eq!(
        spec["argv"],
        serde_json::json!(["sh", "-c", "literal $argument"])
    );
    assert_eq!(spec["no_parent"], true);
    assert_eq!(spec["keep"], true);
    assert_eq!(spec["wait"], false);

    // Fixture storage is backend JSON; the command must normalize this at Mux.
    let remote = serde_json::json!({"address":"io/t9", "state":"finished", "name":"remote",
        "argv":[],"cwd":"/remote","created_ms":0,"screen":"","cols":80,"rows":24,
        "parent":"io/t2","labels":{"vega.project-id":"org/repo"},"status_ms":1234,"template":"shell"});
    let path = f.root().join("terminals.json");
    let mut stored: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    stored["io/t9"] = remote;
    fs::write(&path, serde_json::to_vec(&stored).unwrap()).unwrap();
    let view: Value = serde_json::from_str(&f.run(&["ls", "--json"])).unwrap();
    assert_eq!(view["schema"], 1);
    assert!(view["at"].as_u64().unwrap() > 0);
    assert_eq!(view["terminals"].as_array().unwrap().len(), 3);
    let remote = view["terminals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"]["machine"] == "io")
        .unwrap();
    assert_eq!(remote["parent"]["machine"], "io");
    assert_eq!(remote["meta"]["vega.project-id"], "org/repo");
    assert_eq!(remote["status_ms"], 1234);
    assert_eq!(remote["template"], "shell");
    assert!(remote.get("labels").is_none());
    assert_eq!(
        view["stream"],
        f.root()
            .join("state/vega/mux/inventory.json")
            .to_str()
            .unwrap()
    );
    f.run(&["kill", "t8"]);
    let view: Value = serde_json::from_str(&f.run(&["ls", "--json"])).unwrap();
    let killed = view["terminals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"]["id"] == "t8")
        .unwrap();
    assert!(
        killed["state"]["Finished"].is_object(),
        "kill retains the finished terminal"
    );
}

#[test]
fn invalid_ui_metadata_is_usage_without_backend_calls() {
    let f = Fixture::new();
    let output = f
        .cmd()
        .args(["run", "--json", "--meta", "missing-value"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(!f.root().join("calls").exists());
}
#[test]
fn broken_python_fake_results_fail_the_wire_contract() {
    for case in ["missing", "wrapped"] {
        let f = Fixture::new();
        let out = f
            .cmd()
            .env_remove("HC_TERMINAL_ID")
            .env("TEST_BROKEN", case)
            .args(["show", "hc:t7"])
            .output()
            .unwrap();
        assert!(!out.status.success(), "broken {case} fake was accepted");
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(
            text.contains("hc_bad_output") && text.contains("required field missing"),
            "{text}"
        );
    }
}
#[test]
fn hc_spawn_without_first_message_sent_does_not_claim_a_retained_brief() {
    let f = Fixture::new();
    let output = f.run(&[
        "spawn",
        "worker",
        "--kind",
        "codex",
        "--no-parent",
        "--prompt",
        "task",
        "--",
        "-m",
        "chosen",
    ]);
    assert!(output.contains("spawned: worker"), "{output}");
    assert!(!output.contains("delivery:"), "{output}");
    assert!(!f
        .root()
        .join("state/vega/undelivered/local_hc-7438")
        .exists());
    assert!(!f.root().join("config/vega/mux.toml").exists());
}

#[test]
fn transcript_owner_qualified_local_target_reads_local_session() {
    let f = Fixture::new();
    f.spawn();
    let log = f.root().join("session.jsonl");
    fs::write(&log, "{\"type\":\"response_item\",\"payload\":{\"type\":\"message\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"local transcript\"}]}}\n").unwrap();
    assert!(f
        .run(&[
            "transcript",
            "hc:test/t8",
            "--session",
            log.to_str().unwrap(),
            "--last"
        ])
        .contains("local transcript"));
    assert!(f
        .calls()
        .iter()
        .any(|c| c == &serde_json::json!(["get", "t8"])));
    for args in [
        vec!["transcript", "io/t8.", "--last"],
        vec!["transcript", "`io/t8`", "--last"],
        vec!["transcript", "hc:test/t8", "--machine", "test", "--last"],
    ] {
        let target_reads = || {
            f.calls()
                .iter()
                .filter(|c| *c == &serde_json::json!(["get", "t8"]))
                .count()
        };
        let before = target_reads();
        let out = f.cmd().args(&args).output().unwrap();
        assert_eq!(out.status.code(), Some(1));
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(text.contains("unsupported"), "{args:?}: {text}");
        assert_eq!(
            target_reads(),
            before,
            "remote refusal precedes terminal access"
        );
    }
}

// Only the spawned command loads the environment. The status probe and
// remote preparation must stay independent of project exports.
fn fake_direnv(home: &Path) {
    let binary = home.join("bin/direnv");
    fs::write(
        &binary,
        r#"#!/bin/sh
set -eu
case "$1" in
  status)
    test "$2" = "--json"
    echo "$PWD" >> "$HOME/direnv-probes"
    if test -f .approved; then allowed=0; else allowed=1; fi
    printf '{"state":{"foundRC":{"allowed":%s},"loadedRC":{"allowed":0}}}\n' "$allowed"
    ;;
  exec)
    test "$2" = . && test -f .approved || exit 1
    shift 2
    . ./.envrc
    exec "$@"
    ;;
  *) exit 2 ;;
esac
"#,
    )
    .unwrap();
    fs::set_permissions(binary, fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn direnv_in_the_built_codex_command_loads_project_vars_and_path_only_at_launch() {
    let f = Fixture::new();
    fake_direnv(f.root());
    let cwd = f.root().join("project with spaces");
    fs::create_dir_all(cwd.join("bin")).unwrap();
    fs::write(cwd.join(".approved"), "").unwrap();
    fs::write(
        cwd.join(".envrc"),
        "export PROJECT_FLAG=from-project\nexport PATH=\"$PWD/bin:$PATH\"\n",
    )
    .unwrap();
    let codex = cwd.join("bin/codex");
    fs::write(
        &codex,
        "#!/bin/sh\nprintf '%s %s' \"$PROJECT_FLAG\" \"$1\"\n",
    )
    .unwrap();
    fs::set_permissions(codex, fs::Permissions::from_mode(0o755)).unwrap();
    f.run(&[
        "spawn",
        "worker",
        "--kind",
        "codex",
        "--cwd",
        cwd.to_str().unwrap(),
        "--",
        "-m",
        "chosen",
    ]);
    let calls = f.calls();
    let p = &calls.iter().find(|v| v[0] == "run").unwrap()[1];
    let argv = p["argv"].as_array().unwrap();
    assert_eq!(p["labels"]["vega.harness"], "codex");
    assert!(!p.to_string().contains("from-project"));
    let record: Value = serde_json::from_slice(
        &fs::read(f.root().join("state/vega/spawns/local_hc-7438")).unwrap(),
    )
    .unwrap();
    assert_eq!(record["argv"][0], "codex");
    assert!(!record.to_string().contains("from-project"));
    let result = Command::new(argv[0].as_str().unwrap())
        .args(argv[1..].iter().map(|arg| arg.as_str().unwrap()))
        .current_dir(p["cwd"].as_str().unwrap())
        .env_clear()
        .env("HOME", f.root())
        .env(
            "PATH",
            format!("{}:/usr/bin:/bin", f.root().join("bin").display()),
        )
        .output()
        .unwrap();
    assert_eq!(success(result), "from-project --no-daemon");
}

#[test]
fn toolbox_probes_and_wraps_direnv_for_spawn_and_in_place_resume() {
    let f = Fixture::new();
    fake_direnv(f.root());
    fs::write(f.root().join(".envrc"), "").unwrap();
    let approval = f.root().join(".approved");
    fs::write(&approval, "").unwrap();
    let bin = f.root().join(".local/bin");
    fs::create_dir_all(&bin).unwrap();
    let launcher = bin.join("hc-toolbox-shell");
    fs::write(
        &launcher,
        r#"#!/bin/sh
test "$*" = "direnv status --json" || exit 1
echo probe >> "$HOME/toolbox-probes"
test ! -f "$HOME/no-toolbox-direnv" || exit 127
exec "$@"
"#,
    )
    .unwrap();
    fs::set_permissions(&launcher, fs::Permissions::from_mode(0o755)).unwrap();
    f.spawn();
    let calls = f.calls();
    let args = calls.iter().find(|v| v[0] == "run").unwrap()[1]["argv"]
        .as_array()
        .unwrap();
    assert_eq!(args[0], launcher.to_str().unwrap());
    assert_eq!(args[1], "env");
    assert!(args
        .windows(4)
        .any(|w| w == ["direnv", "exec", ".", "codex"]));
    success(
        f.cmd()
            .env("HC_TERMINAL_ID", "t8")
            .env("CODEX_THREAD_ID", "session-8")
            .args(["show", "t8"])
            .output()
            .unwrap(),
    );
    let path = f.root().join("terminals.json");
    let mut list: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    list["t8"]["keep"] = true.into();
    list["t8"]["foreground"] =
        serde_json::json!({"argv":["-zsh"],"name":"zsh","pid":list["t8"]["pid"],"cwd":"/"});
    list["t8"]["status"] = serde_json::json!({"state":"idle"});
    fs::write(path, list.to_string()).unwrap();
    let resume = |allowed: bool| {
        let out = f.cmd().args(["reopen", "worker"]).output().unwrap();
        assert_eq!(
            String::from_utf8_lossy(&out.stderr).contains("skipped .envrc"),
            !allowed
        );
        success(out);
        let calls = f.calls();
        let line = calls.iter().rev().find(|v| v[0] == "send").unwrap()[2]
            .as_str()
            .unwrap();
        let tail = line.split_once("hc-toolbox-shell env ").unwrap().1;
        assert!(
            tail.contains("codex --no-daemon") && tail.ends_with("resume session-8"),
            "{tail}"
        );
        assert_eq!(tail.contains("direnv exec . codex"), allowed, "{tail}");
    };
    resume(true);
    fs::remove_file(&approval).unwrap();
    resume(false);
    // Host approval is insufficient when the container lacks direnv.
    fs::write(approval, "").unwrap();
    fs::write(f.root().join("no-toolbox-direnv"), "").unwrap();
    resume(false);
    assert_eq!(
        fs::read_to_string(f.root().join("toolbox-probes"))
            .unwrap()
            .lines()
            .count(),
        4
    );
}

#[test]
fn direnv_skips_unapproved_files_and_does_not_change_claude() {
    let f = Fixture::new();
    fake_direnv(f.root());
    fs::write(f.root().join(".envrc"), "exit 1\n").unwrap();
    let denied = f
        .cmd()
        .args(["spawn", "worker", "--kind", "codex", "--", "-m", "chosen"])
        .output()
        .unwrap();
    let hint = String::from_utf8_lossy(&denied.stderr);
    assert!(hint.contains("direnv allow"), "{hint}");
    success(denied);
    fs::write(f.root().join(".approved"), "").unwrap();
    f.run(&[
        "spawn", "reviewer", "--kind", "claude", "--", "--model", "chosen",
    ]);
    let calls = f.calls();
    let mut runs = calls.iter().filter(|v| v[0] == "run");
    assert_eq!(runs.next().unwrap()[1]["argv"][0], "codex");
    assert_eq!(runs.next().unwrap()[1]["argv"][0], "claude");
    assert_eq!(
        fs::read_to_string(f.root().join("direnv-probes"))
            .unwrap()
            .lines()
            .count(),
        1
    );
    for kind in ["pi", "agy"] {
        f.run(&["spawn", kind, "--kind", kind, "--", "--model", "chosen"]);
        let calls = f.calls();
        let launch = &calls.iter().rev().find(|v| v[0] == "run").unwrap()[1];
        assert_eq!(launch["argv"][0], "direnv");
        assert_eq!(launch["argv"][3], kind);
    }
}

#[test]
fn hc_spawn_show_send_capture_close_reopen_and_transcript() {
    let f = Fixture::new();
    f.spawn();
    assert_eq!(
        fs::read_to_string(f.root().join("renice-calls")).unwrap(),
        format!("10 -p {}\n", std::process::id())
    );
    let calls = f.calls();
    let run = calls.iter().find(|v| v[0] == "run").unwrap();
    let p = &run[1];
    assert_eq!(p["argv"][0], "codex");
    assert_eq!(p["outlive_parent"], true);
    assert_eq!(p["wait"], false);
    assert_eq!(p["caller"], "t7");
    assert_eq!(p["labels"]["herdr.space"], "s1");
    assert_eq!(p["labels"]["vega.mode"], "headless");
    assert_eq!(p["env"]["SPECIAL"], "a b $literal");
    let a = p["argv"].as_array().unwrap();
    assert!(a.iter().any(|v| v == "--no-daemon"));
    assert!(!a.iter().any(|v| v == "env" || v == "nice"));
    assert!(a
        .last()
        .unwrap()
        .as_str()
        .unwrap()
        .contains("vega post done"));
    assert!(f.run(&["show", "worker"]).contains("recent output"));
    f.run(&["send", "hc:t8", "hello", "--now"]);
    success(
        f.cmd()
            .env("HC_TERMINAL_ID", "t8")
            .env("CODEX_THREAD_ID", "session-8")
            .args(["show", "t8"])
            .output()
            .unwrap(),
    );
    let log = f.root().join("session.jsonl");
    fs::write(&log,"{\"type\":\"response_item\",\"payload\":{\"type\":\"message\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"finished task\"}]}}\n").unwrap();
    assert!(f
        .run(&[
            "transcript",
            "t8",
            "--session",
            log.to_str().unwrap(),
            "--last"
        ])
        .contains("finished task"));
    f.run(&["close", "worker"]);
    f.run(&["close", "hc:t8"]);
    f.run(&["reopen", "worker"]);
    let calls = f.calls();
    let run = calls.iter().rev().find(|v| v[0] == "run").unwrap();
    assert!(run[1]["argv"]
        .as_array()
        .unwrap()
        .windows(2)
        .any(|w| w[0] == "resume" && w[1] == "session-8"));
}
#[test]
fn closing_a_plain_directory_prints_claude_fallback_without_recreating_it() {
    let f = Fixture::new();
    let dir = f.root().join("plain");
    fs::create_dir(&dir).unwrap();
    f.run(&[
        "spawn",
        "worker",
        "--kind",
        "claude",
        "--cwd",
        dir.to_str().unwrap(),
        "--",
        "--model",
        "chosen",
    ]);
    success(
        f.cmd()
            .env("HC_TERMINAL_ID", "t8")
            .env("CLAUDE_CODE_SESSION_ID", "session-8")
            .args(["show", "t8"])
            .output()
            .unwrap(),
    );
    assert!(f
        .run(&["close", "t8"])
        .contains("fallback: claude --resume session-8"));
    fs::remove_dir(&dir).unwrap();
    let out = f.cmd().args(["reopen", "worker"]).output().unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("cwd_gone"));
    assert!(!dir.exists());
}

#[test]
fn close_receipt_lists_and_restores_the_original_linked_worktree() {
    let f = Fixture::new();
    let repo = f.root().join("repo");
    // macOS tempdirs can use /var while Git reports /private/var.
    let parent = f.root().join("trees");
    fs::create_dir(&parent).unwrap();
    let alias = f.root().join("alias");
    std::os::unix::fs::symlink(&parent, &alias).unwrap();
    let tree = parent.join("original path");
    let cwd = alias.join("original path");
    fs::create_dir(&repo).unwrap();
    let git = |args: &[&str]| {
        success(
            Command::new("git")
                .current_dir(&repo)
                .env_clear()
                .env("HOME", f.root())
                .env("PATH", "/usr/bin:/bin")
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .args(args)
                .output()
                .unwrap(),
        )
    };
    git(&["init", "-b", "main"]);
    git(&[
        "-c",
        "user.name=Test",
        "-c",
        "user.email=test@example.test",
        "commit",
        "--allow-empty",
        "-m",
        "fixture",
        "--trailer",
        "Assisted-by: codex:gpt-6.3-astra",
    ]);
    let path = tree.to_str().unwrap();
    git(&["worktree", "add", "-b", "fix/order", path]);
    let root = tree.canonicalize().unwrap();
    f.run(&[
        "spawn",
        "worker",
        "--kind",
        "codex",
        "--cwd",
        cwd.to_str().unwrap(),
        "--",
        "-m",
        "chosen",
    ]);
    success(
        f.cmd()
            .env("HC_TERMINAL_ID", "t8")
            .env("CODEX_THREAD_ID", "session-8")
            .args(["show", "t8"])
            .output()
            .unwrap(),
    );
    assert!(f.run(&["closed"]).contains("closed[0]"));
    let receipt = f.run(&["close", "worker"]);
    for part in [
        "worker",
        "codex",
        "t7",
        "fix/order",
        root.to_str().unwrap(),
        "session-8",
        "vega mux reopen t8",
        "codex resume session-8",
    ] {
        assert!(receipt.contains(part), "{part}: {receipt}");
    }
    // The path can still exist while somebody else uses a different branch.
    // Never switch it back or send the previous agent into that checkout.
    git(&["-C", path, "switch", "-c", "another"]);
    for branch in ["another", ""] {
        if branch.is_empty() {
            git(&["-C", path, "switch", "--detach"]);
        }
        let changed = f.cmd().args(["reopen", "t8"]).output().unwrap();
        assert!(!changed.status.success(), "{changed:?}");
        assert!(String::from_utf8_lossy(&changed.stdout).contains("worktree_mismatch"));
        assert_eq!(
            git(&["-C", path, "branch", "--show-current"]).trim(),
            branch
        );
        assert_eq!(f.calls().iter().filter(|v| v[0] == "run").count(), 1);
    }
    git(&["-C", path, "switch", "fix/order"]);
    git(&["worktree", "remove", path]);
    let repeated = f.run(&["close", "t8"]);
    assert!(
        repeated.contains("fix/order") && repeated.contains("already absent"),
        "{repeated}"
    );
    let other_host = f
        .cmd()
        .args(["--machine", "remote", "closed"])
        .output()
        .unwrap();
    assert!(!other_host.status.success());
    let list = f.run(&["closed"]);
    for part in [
        "closed[1]",
        "t8",
        "worker",
        "codex",
        "fix/order",
        root.to_str().unwrap(),
        "session-8",
        "vega mux reopen",
    ] {
        assert!(list.contains(part), "{part}: {list}");
    }
    assert!(!tree.exists(), "listing must not recreate anything");

    // A changed alias must not silently restore into the old physical path.
    fs::remove_file(&alias).unwrap();
    std::os::unix::fs::symlink(&repo, &alias).unwrap();
    let moved = f.cmd().args(["reopen", "t8"]).output().unwrap();
    assert!(!moved.status.success(), "{moved:?}");
    assert!(String::from_utf8_lossy(&moved.stdout).contains("worktree_mismatch"));
    assert!(!tree.exists() && !cwd.exists());
    fs::remove_file(&alias).unwrap();
    std::os::unix::fs::symlink(&parent, &alias).unwrap();

    // Refuse to use a new occupant of the old path.
    fs::create_dir(&tree).unwrap();
    fs::write(tree.join("marker"), "unrelated").unwrap();
    let clash = f.cmd().args(["reopen", "t8"]).output().unwrap();
    assert!(!clash.status.success(), "{clash:?}");
    assert!(String::from_utf8_lossy(&clash.stdout).contains("worktree_mismatch"));
    assert_eq!(
        fs::read_to_string(tree.join("marker")).unwrap(),
        "unrelated"
    );
    fs::remove_file(tree.join("marker")).unwrap();
    fs::remove_dir(&tree).unwrap();

    // A branch checked out somewhere else must stay there.
    let other = f.root().join("busy");
    git(&["worktree", "add", other.to_str().unwrap(), "fix/order"]);
    let busy = f.cmd().args(["reopen", "t8"]).output().unwrap();
    assert!(!busy.status.success(), "{busy:?}");
    assert!(String::from_utf8_lossy(&busy.stdout).contains("worktree_restore_failed"));
    assert!(!tree.exists());
    assert_eq!(
        git(&["-C", other.to_str().unwrap(), "branch", "--show-current"]).trim(),
        "fix/order"
    );
    git(&["worktree", "remove", other.to_str().unwrap()]);

    f.run(&["reopen", "t8"]);
    assert_eq!(
        git(&["-C", path, "branch", "--show-current"]).trim(),
        "fix/order"
    );
    let calls = f.calls();
    let runs: Vec<_> = calls.iter().filter(|v| v[0] == "run").collect();
    assert_eq!(runs.len(), 2);
    assert_eq!(runs[1][1]["cwd"], cwd.to_str().unwrap());
    let args = runs[1][1]["argv"].as_array().unwrap();
    assert!(args
        .windows(2)
        .any(|p| p[0] == "resume" && p[1] == "session-8"));
    assert!(f.run(&["closed"]).contains("closed[0]"));

    f.run(&["close", "worker"]);
    git(&["worktree", "remove", path]);
    git(&["branch", "-d", "fix/order"]);
    let gone = f.cmd().args(["reopen", "worker"]).output().unwrap();
    assert!(!gone.status.success());
    let message = String::from_utf8_lossy(&gone.stdout);
    assert!(
        message.contains("branch_gone") && message.contains("fix/order"),
        "{message}"
    );
    assert!(!tree.exists());
    assert_eq!(f.calls().iter().filter(|v| v[0] == "run").count(), 2);
}

fn unrecorded_terminal(f: &Fixture, kind: &str, cwd: &Path) -> Value {
    serde_json::json!({"t8":{
        "address":"t8","state":"live","name":"worker","keep":true,"cwd":cwd,
        "argv":[kind,"--model","chosen","--","old brief","--model","in-prompt"],"labels":{"vega.kind":kind,"vega.mode":"headless"},
        "screen":"exact","created_ms":0,"cols":80,"rows":24,"pid":std::process::id(),
        "foreground":{"argv":["-zsh"],"name":"zsh","pid":std::process::id(),"cwd":f.root()},
        "status":{"state":"idle"},"turn":0
    }})
}

#[test]
fn import_validates_the_original_launch_and_session_before_an_explicit_reopen() {
    for kind in ["codex", "claude", "pi"] {
        let f = Fixture::new();
        let dir = f.root().join("project");
        fs::create_dir(&dir).unwrap();
        let cwd = dir.to_str().unwrap();
        let mut launch = unrecorded_terminal(&f, kind, &dir);
        if kind == "pi" {
            launch["t8"]["labels"] = serde_json::json!({});
            let parents = f.root().join("state/vega/parents");
            fs::create_dir_all(&parents).unwrap();
            fs::write(
                parents.join("local_hc-7438"),
                r#"{"name":"worker","parent":"t7","host":"test"}"#,
            )
            .unwrap();
        }
        fs::write(f.root().join("terminals.json"), launch.to_string()).unwrap();
        let (log, header, flag) = match kind {
            "codex" => (
                f.root()
                    .join(".codex/sessions/2026/12/14/rollout-2026-12-14-session-8.jsonl"),
                serde_json::json!({"type":"session_meta","payload":{"id":"session-8","cwd":cwd}}),
                "resume",
            ),
            "claude" => (
                f.root()
                    .join(".claude/projects")
                    .join(vega_transcript::claude_slug(cwd))
                    .join("session-8.jsonl"),
                serde_json::json!({"type":"user","sessionId":"session-8","cwd":cwd}),
                "--resume",
            ),
            _ => (
                f.root()
                    .join(".pi/agent/sessions")
                    .join(format!(
                        "--{}--",
                        cwd.trim_start_matches('/').replace('/', "-")
                    ))
                    .join("x_session-8.jsonl"),
                serde_json::json!({"type":"session","id":"session-8","cwd":cwd}),
                "--session",
            ),
        };
        fs::create_dir_all(log.parent().unwrap()).unwrap();
        let contents = if kind == "claude" {
            format!("{{\"type\":\"file-history-snapshot\"}}\n{header}\n")
        } else {
            header.to_string()
        };
        fs::write(log, contents).unwrap();
        let args = [
            "import",
            "t8",
            "--kind",
            kind,
            "--cwd",
            cwd,
            "--session",
            "session-8",
        ];
        let out = f.run(&args);
        assert!(out.contains("vega mux reopen t8"), "{out}");
        assert!(!f.calls().iter().any(|c| c[0] == "send" || c[0] == "run"));
        let path = f.root().join("state/vega/spawns/local_hc-7438");
        let text = fs::read_to_string(&path).unwrap();
        let r: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(r["session"], "session-8");
        assert_eq!(r["kind"], kind);
        assert_eq!(r["name"], "worker");
        assert_eq!(r["cwd"], cwd);
        assert!(!text.contains("old brief") && !text.contains("in-prompt"));
        assert_eq!(r["mode"], "headless");
        assert!(
            !f.cmd()
                .env("HC_TERMINAL_ID", "t8")
                .env("CODEX_THREAD_ID", "wrong-current-session")
                .args(args)
                .output()
                .unwrap()
                .status
                .success(),
            "must not overwrite"
        );
        assert_eq!(fs::read_to_string(path).unwrap(), text);
        f.run(&["reopen", "t8"]);
        let calls = f.calls();
        let line = calls.iter().find(|c| c[0] == "send").unwrap()[2]
            .as_str()
            .unwrap();
        assert!(
            line.contains("--model chosen") && line.ends_with(&format!("{flag} session-8")),
            "{line}"
        );
        assert!(!line.contains("old brief"));
    }
}

#[test]
fn import_of_a_finished_launch_resumes_only_the_exact_session_in_a_new_tab() {
    let f = Fixture::new();
    let alias = f.root().join("linked path");
    let dir = f.root().join("project");
    fs::create_dir(&dir).unwrap();
    std::os::unix::fs::symlink(&dir, &alias).unwrap();
    let mut launch = unrecorded_terminal(&f, "codex", &dir);
    let t = &mut launch["t8"];
    t["state"] = "finished".into();
    t["labels"] = serde_json::json!({});
    t["argv"] = serde_json::json!([
        "/usr/bin/codex",
        "--model",
        "chosen",
        "resume",
        "the-session"
    ]);
    for key in ["foreground", "pid", "status"] {
        t.as_object_mut().unwrap().remove(key);
    }
    fs::write(f.root().join("terminals.json"), launch.to_string()).unwrap();
    fs::write(f.root().join("counter"), "8").unwrap();
    let logs = f.root().join(".codex/sessions/2026/12/14");
    fs::create_dir_all(&logs).unwrap();
    for id in ["the-session", "unrelated"] {
        let header = serde_json::json!({"type":"session_meta","payload":{"id":id,"cwd":dir}});
        fs::write(
            logs.join(format!("rollout-2026-12-14-{id}.jsonl")),
            header.to_string(),
        )
        .unwrap();
    }
    let args = [
        "import",
        "hc:t8",
        "--kind",
        "codex",
        "--cwd",
        alias.to_str().unwrap(),
        "--session",
        "the-session",
    ];
    let mut wrong = args;
    wrong[7] = "unrelated";
    let refused = f.cmd().args(wrong).output().unwrap();
    assert!(!refused.status.success());
    assert!(String::from_utf8_lossy(&refused.stdout).contains("import_mismatch"));
    f.run(&args);
    assert!(!f.calls().iter().any(|c| c[0] == "send" || c[0] == "run"));
    f.run(&["reopen", "t8"]);
    let calls = f.calls();
    let runs = calls.iter().filter(|c| c[0] == "run").collect::<Vec<_>>();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0][1]["cwd"], alias.to_str().unwrap());
    assert_eq!(runs[0][1]["labels"]["vega.mode"], "headed");
    let saved: Value =
        serde_json::from_slice(&fs::read(f.root().join("terminals.json")).unwrap()).unwrap();
    assert_eq!(saved["t9"]["name"], "worker");
    assert_eq!(saved["t9"]["state"], "live");
    let argv = runs[0][1]["argv"].as_array().unwrap();
    assert!(argv.ends_with(&["resume".into(), "the-session".into()]));
    assert_eq!(argv.iter().filter(|v| *v == "resume").count(), 1);
}

#[test]
fn import_refuses_missing_or_conflicting_evidence_without_launching() {
    let f = Fixture::new();
    let dir = f.root().join("project");
    fs::create_dir(&dir).unwrap();
    let cwd = dir.to_str().unwrap();
    let terminal = unrecorded_terminal(&f, "codex", &dir);
    let path = f.root().join("terminals.json");
    fs::write(&path, terminal.to_string()).unwrap();
    let log = f
        .root()
        .join(".codex/sessions/2026/12/14/rollout-2026-12-14-session-8.jsonl");
    fs::create_dir_all(log.parent().unwrap()).unwrap();
    let refuse = |pane: &str, id: &str| {
        let out = f
            .cmd()
            .args([
                "import",
                pane,
                "--kind",
                "codex",
                "--cwd",
                cwd,
                "--session",
                id,
            ])
            .output()
            .unwrap();
        assert!(!out.status.success(), "{out:?}");
        assert!(!f.root().join("state/vega/spawns/local_hc-7438").exists());
    };
    refuse("t8", "session-8");
    fs::write(&log, "{not a log}").unwrap();
    refuse("t8", "session-8");
    for (id, folder) in [
        ("other", cwd),
        ("session-8", f.root().to_str().unwrap()),
        ("session-8", cwd),
    ] {
        fs::write(
            &log,
            serde_json::json!({"type":"session_meta","payload":{"id":id,"cwd":folder}}).to_string(),
        )
        .unwrap();
        if id == "other" || folder != cwd {
            refuse("t8", "session-8");
        }
    }
    refuse("t8", "");
    refuse("t8", log.to_str().unwrap());
    refuse("t8", "another-session");
    refuse("other/t8", "session-8");
    for (key, value) in [
        ("argv", serde_json::json!([])),
        ("argv", serde_json::json!(["claude"])),
        ("argv", serde_json::json!(["codex", "resume", "other"])),
        ("argv", serde_json::json!(["codex", "-rother"])),
        ("cwd", serde_json::json!(f.root())),
        ("argv", serde_json::json!(["codex", "-C/other"])),
        ("argv", serde_json::json!(["codex", "resume", "--last"])),
        (
            "foreground",
            serde_json::json!({"argv":["/usr/bin/codex","resume","another"],"name":"codex","pid":88}),
        ),
        (
            "foreground",
            serde_json::json!({"argv":["claude"],"name":"claude","pid":89}),
        ),
        (
            "foreground",
            serde_json::json!({"argv":[],"name":"claude","pid":89}),
        ),
        ("labels", serde_json::json!({"vega.kind":"pi"})),
    ] {
        let mut bad = terminal.clone();
        bad["t8"][key] = value;
        fs::write(&path, bad.to_string()).unwrap();
        refuse("t8", "session-8");
    }
    assert!(!f
        .calls()
        .iter()
        .any(|c| c[0] == "send" || c[0] == "keys" || c[0] == "run"));
}

#[test]
fn hook_session_refresh_preserves_spawn_policy_and_ignores_session_end() {
    use std::io::Write;
    use std::process::Stdio;
    let f = Fixture::new();
    f.spawn();
    let path = f.root().join("state/vega/spawns/local_hc-7438");
    let before: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    for (event, session, expected) in [
        ("SessionStart", "fresh-session", "fresh-session"),
        ("Stop", "after-clear", "after-clear"),
        ("SessionEnd", "ignored", "after-clear"),
    ] {
        let mut child = f
            .cmd()
            .env("HC_TERMINAL_ID", "t8")
            .args(["hook", "state"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(
                serde_json::json!({"hook_event_name":event,"session_id":session})
                    .to_string()
                    .as_bytes(),
            )
            .unwrap();
        assert_eq!(success(child.wait_with_output().unwrap()), "");
        let record: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(record["session"], expected);
        for field in ["argv", "env", "parent", "model", "cwd"] {
            assert_eq!(record[field], before[field], "{field}");
        }
    }
}

#[test]
fn explicit_hc_target_and_self_close_refusal() {
    let f = Fixture::new();
    f.spawn();
    success(f.cmd().args(["show", "hc:t8"]).output().unwrap());
    success(f.cmd().args(["show", "hc:worker"]).output().unwrap());
    let o = f.cmd().args(["close", "t7"]).output().unwrap();
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stdout).contains("self_close"));
    assert!(!f.calls().iter().any(|v| v[0] == "kill"));
}
#[test]
fn paused_remote_targets_are_refused_before_transport() {
    let f = Fixture::new();
    fs::create_dir_all(f.root().join("config/vega")).unwrap();
    fs::write(f.root().join("config/vega/paused-machines"), "corp\n").unwrap();
    for args in [
        vec!["show", "corp/t8"],
        vec!["--machine", "corp", "show", "worker"],
        vec!["mode", "corp/t8"],
    ] {
        let output = f.cmd().args(args).output().unwrap();
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stdout).contains("machine corp is paused"));
    }
    assert!(!f
        .calls()
        .iter()
        .any(|c| c[0] == "exec" || c[1] == "corp/t8" || c[1] == "corp/worker"));
}

#[test]
fn blocked_send_and_trust_answer_never_force_or_press_keys() {
    let f = Fixture::new();
    f.spawn();
    let path = f.root().join("terminals.json");
    let mut ts: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    ts["t8"]["status"]["state"] = "blocked".into();
    fs::write(path, ts.to_string()).unwrap();
    let o = f
        .cmd()
        .args(["send", "t8", "go", "--now"])
        .output()
        .unwrap();
    assert!(!o.status.success());
    let o = f
        .cmd()
        .env("TEST_DIALOG", "trust")
        .args(["answer", "t8", "--option", "1"])
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(2));
    assert!(!f
        .calls()
        .iter()
        .any(|v| v[0] == "keys" || v.as_array().unwrap().iter().any(|s| s == "--force")));
}
#[test]
fn hc_next_focuses_through_app() {
    let f = Fixture::new();
    f.spawn();
    let state = f.root().join("state/vega");
    fs::create_dir_all(&state).unwrap();
    // Ledger filename/shape is owned by the shared waiting module.
    let ledger = serde_json::json!({"panes":{"t8":{"status":"done","since":1}}});
    fs::write(state.join("waiting.json"), ledger.to_string()).unwrap();
    f.run(&["next"]);
    assert!(fs::read_to_string(f.root().join("app-calls"))
        .unwrap()
        .contains("agent.focus --terminal t8"));
}

#[test]
fn next_on_an_inbox_only_host_skips_the_registry_without_a_warning() {
    let f = Fixture::new();
    f.spawn();
    let run = |inbox_only: bool| {
        let mut c = f.cmd();
        if inbox_only {
            c.env("VEGA_POST_HOST", "puck")
                .env("VEGA_POST_INBOX_ONLY", "puck");
        }
        c.arg("next").output().unwrap()
    };
    let skipped = run(true);
    let err = String::from_utf8_lossy(&skipped.stderr);
    assert!(!err.contains("warning: registry:"), "{err}");
    assert!(String::from_utf8_lossy(&skipped.stdout).contains("none:"));
    // An owner host still says that the registry is unreadable.
    let owner = run(false);
    assert!(String::from_utf8_lossy(&owner.stderr).contains("warning: registry:"));
}

#[test]
fn hc_dialog_answer_rechecks_and_moves_question() {
    let f = Fixture::new();
    f.spawn();
    let path = f.root().join("terminals.json");
    let mut ts: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    ts["t8"]["status"]["state"] = "blocked".into();
    fs::write(path, ts.to_string()).unwrap();
    let out = success(
        f.cmd()
            .env("TEST_DIALOG", "question")
            .args(["dialog", "t8", "--json"])
            .output()
            .unwrap(),
    );
    assert!(out.contains("question"), "{out}");
    success(
        f.cmd()
            .env("TEST_DIALOG", "question")
            .args(["answer", "t8", "--option", "2"])
            .output()
            .unwrap(),
    );
    let keys: Vec<_> = f.calls().into_iter().filter(|v| v[0] == "keys").collect();
    assert_eq!(
        keys,
        vec![
            serde_json::json!(["keys", "t8", "down"]),
            serde_json::json!(["keys", "t8", "enter"])
        ]
    );
}

#[test]
fn hc_backend_override_and_remote_direction_are_checked_before_run() {
    let f = Fixture::new();
    success(
        f.cmd()
            .env_remove("HC_TERMINAL_ID")
            .args([
                "spawn",
                "worker",
                "--backend",
                "hc",
                "--kind",
                "codex",
                "--no-parent",
            ])
            .output()
            .unwrap(),
    );
    let o = f
        .cmd()
        .env("VEGA_POST_HOST", "puck")
        .args([
            "spawn",
            "remote",
            "--kind",
            "codex",
            "--no-parent",
            "--machine",
            "private-host",
            "--cwd",
            "/repo",
        ])
        .output()
        .unwrap();
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stdout).contains("machine_direction"));
    assert_eq!(f.calls().iter().filter(|v| v[0] == "run").count(), 1);
}

#[test]
fn an_unwritable_brief_never_advertises_resume() {
    let f = Fixture::new();
    // An existing but unwritable destination is not proof of a saved brief.
    fs::create_dir_all(f.root().join("state/vega/undelivered/local_hc-7438")).unwrap();
    let out = f
        .cmd()
        .env("TEST_UNDELIVERED", "1")
        .args([
            "spawn",
            "worker",
            "--kind",
            "codex",
            "--headless",
            "--prompt",
            "new brief",
            "--",
            "-m",
            "chosen",
        ])
        .output()
        .unwrap();
    assert!(!out.status.success());
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(
        text.contains("brief_not_delivered") && text.contains("show t8"),
        "{text}"
    );
    assert!(
        text.contains("brief could not be saved") && !text.contains("--resume"),
        "{text}"
    );
    assert!(!f.calls().iter().any(|c| c[0] == "send"));
}

#[test]
fn explicitly_undelivered_brief_can_resume_without_spawning_twice() {
    let f = Fixture::new();
    let o = f
        .cmd()
        .env("TEST_UNDELIVERED", "1")
        .args([
            "spawn",
            "worker",
            "--kind",
            "codex",
            "--headless",
            "--prompt",
            "saved task",
            "--",
            "-m",
            "chosen",
        ])
        .output()
        .unwrap();
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stdout).contains("brief_not_delivered"));
    f.run(&["spawn", "--resume", "t8"]);
    let calls = f.calls();
    assert_eq!(calls.iter().filter(|v| v[0] == "run").count(), 1);
    let sent = calls.iter().find(|v| v[0] == "send").unwrap();
    assert!(sent[2].as_str().unwrap().contains("saved task"));
    assert!(f.run(&["mode", "t8"]).contains("headless"));
}

#[test]
fn qualified_mail_preserves_the_machine_host_convention() {
    let f = Fixture::new();
    f.spawn();
    let path = f.root().join("terminals.json");
    let mut terminals: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let mut remote = terminals["t8"].clone();
    remote["address"] = "corp/t8".into();
    remote["name"] = "remote".into();
    terminals["corp/t8"] = remote;
    fs::write(path, terminals.to_string()).unwrap();
    let post = f.root().join("bin/vega");
    fs::write(&post, include_str!("fixtures/post.py")).unwrap();
    fs::set_permissions(&post, fs::Permissions::from_mode(0o755)).unwrap();
    let state = f.root().join("state/vega");
    fs::create_dir_all(&state).unwrap();
    let relay = fs::File::create(state.join("post-relay-test.lock")).unwrap();
    relay.lock().unwrap();
    let out = f
        .cmd()
        .args(["send", "corp/t8", "remote mail"])
        .output()
        .unwrap();
    success(out);
    assert_eq!(
        fs::read_to_string(f.root().join("mail-corp-t8")).unwrap(),
        "remote mail"
    );
    assert!(!f.root().join("mail-local-t8").exists());
    let calls: Vec<Value> = fs::read_to_string(f.root().join("post-calls"))
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(
        calls[0],
        serde_json::json!(["post", "send", "corp/t8", "remote mail"])
    );
    let scoped = f
        .cmd()
        .args(["--machine", "corp", "send", "t8", "scoped mail"])
        .output()
        .unwrap();
    success(scoped);
    assert_eq!(
        fs::read_to_string(f.root().join("mail-corp-t8")).unwrap(),
        "scoped mail"
    );
    assert!(!f.root().join("mail-local-t8").exists());
    drop(relay);
    f.run(&["send", "corp/t8", "remote without local relay"]);
    assert_eq!(
        fs::read_to_string(f.root().join("mail-corp-t8")).unwrap(),
        "remote without local relay"
    );
    f.run(&["send", "hc:corp/t8", "direct remote", "--now"]);
    let calls = f.calls();
    let direct = calls.iter().rev().find(|v| v[0] == "send").unwrap();
    assert_eq!(direct[1], "corp/t8");
    assert!(direct[2]
        .as_str()
        .unwrap()
        .contains("vega post send --host test t7"));
}

fn fake_worktree(f: &Fixture) {
    fs::create_dir(f.root().join("worktree")).unwrap();
    let wt = f.root().join("bin/wt");
    fs::write(
        &wt,
        r#"#!/usr/bin/python3
import json, os, sys
from pathlib import Path
root=Path(os.environ['HOME'])
with open(root/'wt-calls','a') as f: f.write(json.dumps(sys.argv[1:])+'\n')
if sys.argv[1:] == ['--version']: print('fixture wt')
elif sys.argv[-3:] == ['hook','show','--format=json']: print('[]')
else: print(json.dumps({'path':os.environ.get('TEST_PARALLEL_WT',str(root/'worktree')),'action':'created','base_branch':'main'}))
"#,
    )
    .unwrap();
    fs::set_permissions(wt, fs::Permissions::from_mode(0o755)).unwrap();
}

fn setup_worktree() -> Fixture {
    let f = Fixture::new();
    let tree = f.root().join("worktree");
    fs::create_dir(&tree).unwrap();
    for dir in [f.root(), tree.as_path()] {
        fs::write(dir.join("mise.toml"), "[tools]\n").unwrap();
    }
    for (name, script) in [
        (
            "mise",
            r#"#!/bin/sh
set -eu
test "$1" = trust
test "$2" = --show
echo trust >> "$HOME/order"
if test -n "${TEST_MISE_DENY:-}"; then
    echo "$HOME: trusted"
    echo "$PWD: untrusted"
elif test -n "${TEST_MISE_FILES:-}"; then
    echo "$PWD/mise.toml: trusted"
    echo "$PWD/.mise.toml: untrusted"
else
    echo "~/worktree: trusted"
fi
"#,
        ),
        (
            "wt",
            r#"#!/usr/bin/python3
import json, os, sys
from pathlib import Path
home = Path(os.environ["HOME"])
tree = home / "worktree"
args = sys.argv[1:]
assert "--yes" not in args
if args == ["--version"]:
    print("fixture wt")
    sys.exit(0)
assert args[0] == "-C"
where = Path(args[1])
phase = args[3] if args[2] == "hook" else "switch"
if phase == "show":
    print(json.dumps([{"type": k, "name": "copy", "needs_approval": bool(os.environ.get("TEST_DENY"))}
                      for k in ("pre-switch", "pre-start", "post-start", "post-switch")]))
    sys.exit(0)
with (home / "order").open("a") as out:
    print(phase, file=out)
if phase == os.environ.get("TEST_FAIL_PHASE"):
    print("unexpected hook payload", file=sys.stderr)
    sys.exit(14)
if phase == "switch":
    assert "--no-hooks" in args
    print(json.dumps(dict(path=str(tree), action=os.environ.get("TEST_ACTION", "created"), base_branch="main")))
elif phase == "pre-switch":
    assert where.resolve() == home.resolve() and "--branch=worker" in args
else:
    assert where.resolve() == tree.resolve() and "--base=main" in args
    if phase == "post-start":
        assert "--foreground" in args
        # Simulate the end of project bootstrap before terminal.run.
        (tree/".ready").touch()
        print("unexpected hook payload", file=sys.stderr)
        print("✗ post-start project:js-deps failed (exit code 5)", file=sys.stderr)
        print("✗ post-start user:build failed (exit code 1)", file=sys.stderr)
"#,
        ),
    ] {
        let path = f.root().join("bin").join(name);
        fs::write(&path, script).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }
    f
}

fn setup_spawn(f: &Fixture) -> Command {
    let mut c = f.cmd();
    c.args([
        "spawn",
        "worker",
        "--kind",
        "codex",
        "--worktree",
        "worker",
        "--base",
        "main",
        "--",
        "-m",
        "chosen",
    ]);
    c
}

#[test]
fn worktree_setup_checks_mise_waits_for_post_start_and_names_failures() {
    let f = setup_worktree();
    // fixtures/hc.py checks the setup marker at terminal.run, not after spawn.
    let out = success(
        setup_spawn(&f)
            .env("TEST_REQUIRE_SETUP", "1")
            .output()
            .unwrap(),
    );
    assert_eq!(
        fs::read_to_string(f.root().join("order")).unwrap(),
        "pre-switch\nswitch\ntrust\npre-start\npost-switch\npost-start\n"
    );
    assert!(
        out.contains("project:js-deps") && out.contains("user:build"),
        "{out}"
    );
    assert!(!out.contains("unexpected hook payload"));
    assert!(f.calls().iter().any(|v| v[0] == "run"));
}

#[test]
fn worktree_setup_aborts_on_failed_blocking_phase() {
    for phase in ["pre-start", "post-switch"] {
        let f = setup_worktree();
        let out = setup_spawn(&f)
            .env("TEST_FAIL_PHASE", phase)
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(!out.status.success());
        assert!(
            text.contains(&format!("worktrunk {phase} failed")),
            "{text}"
        );
        assert!(!text.contains("unexpected hook payload"));
        assert!(!f.root().join("worktree/.ready").exists());
        assert!(!f.calls().iter().any(|v| v[0] == "run"));
    }
}

#[test]
fn worktree_setup_is_not_replayed_when_switch_reuses_a_worktree() {
    let f = setup_worktree();
    success(
        setup_spawn(&f)
            .env("TEST_ACTION", "existing")
            .output()
            .unwrap(),
    );
    assert_eq!(
        fs::read_to_string(f.root().join("order")).unwrap(),
        "pre-switch\nswitch\npost-switch\n"
    );
}

#[test]
fn worktree_setup_never_grants_project_hook_or_mise_approval() {
    let f = setup_worktree();
    let denied = setup_spawn(&f).env("TEST_DENY", "1").output().unwrap();
    assert!(!denied.status.success());
    assert!(String::from_utf8_lossy(&denied.stdout).contains("approval_required"));
    assert!(!f.root().join("order").exists());
    let changed = setup_spawn(&f).env("TEST_MISE_DENY", "1").output().unwrap();
    assert!(!changed.status.success());
    assert!(String::from_utf8_lossy(&changed.stdout).contains("mise_untrusted"));
    assert_eq!(
        fs::read_to_string(f.root().join("order")).unwrap(),
        "pre-switch\nswitch\ntrust\n"
    );
    assert!(!f.calls().iter().any(|v| v[0] == "run"));
}

#[test]
fn worktree_setup_needs_each_grant_when_mise_reports_per_file_trust() {
    let f = setup_worktree();
    let extra = f.root().join("worktree/.mise.toml");
    fs::write(&extra, "[tools]\n").unwrap();
    let run = || {
        setup_spawn(&f)
            .env("TEST_MISE_FILES", "1")
            .output()
            .unwrap()
    };
    let denied = run();
    assert!(!denied.status.success());
    assert!(String::from_utf8_lossy(&denied.stdout).contains("mise_untrusted"));
    assert!(!f.calls().iter().any(|v| v[0] == "run"));
    fs::remove_file(extra).unwrap();
    success(run());
}

#[test]
fn parallel_headless_worktrees_launch_with_their_own_brief_or_a_complete_error() {
    use std::process::Stdio;

    let f = Fixture::new();
    fake_worktree(&f);
    fs::remove_file(f.root().join("bin/herdr-app")).unwrap();
    // Start all three clients before waiting for any. Each has a separate
    // checkout and prompt file, and all use the same hc and vega state.
    let mut children = Vec::new();
    for name in ["alpha", "beta", "rejected"] {
        let cwd = f.root().join(name);
        fs::create_dir(&cwd).unwrap();
        let file = format!("{name}.md");
        fs::write(f.root().join(&file), format!("brief for {name}")).unwrap();
        let mut cmd = f.cmd();
        cmd.env("TEST_PARALLEL_WT", &cwd)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .args([
                "spawn",
                name,
                "--kind",
                "codex",
                "--headless",
                "--worktree",
                name,
                "--base",
                "main",
                "--prompt-file",
                &file,
                "--",
                "-m",
                "chosen",
            ]);
        if name == "rejected" {
            cmd.env("TEST_RUN_FAIL", "1");
        }
        children.push((name, cmd.spawn().unwrap()));
    }
    for (name, child) in children {
        let out = child.wait_with_output().unwrap();
        if name == "rejected" {
            assert_eq!(out.status.code(), Some(1));
            let text = String::from_utf8(out.stdout).unwrap();
            assert!(
                text.ends_with(
                    "error{code,message,hint}:\n  hc_unavailable,unavailable,inspect target\n"
                ),
                "{text}"
            );
            assert!(!text.contains("spawned:"), "{text}");
        } else {
            let text = success(out);
            assert!(text.contains(&format!("spawned: {name} (codex)")), "{text}");
        }
    }

    let calls = f.calls();
    assert_eq!(calls.iter().filter(|c| c[0] == "run").count(), 3);
    assert!(!calls.iter().any(|c| c[0] == "send"));
    let terminals: Value =
        serde_json::from_slice(&fs::read(f.root().join("terminals.json")).unwrap()).unwrap();
    let terminals = terminals.as_object().unwrap();
    assert_eq!(terminals.len(), 2);
    for name in ["alpha", "beta"] {
        let t = terminals.values().find(|t| t["name"] == name).unwrap();
        assert_eq!(t["state"], "live");
        assert_eq!(t["cwd"], f.root().join(name).to_str().unwrap());
        assert_eq!(t["labels"]["vega.mode"], "headless");
        let brief = t["argv"]
            .as_array()
            .unwrap()
            .last()
            .unwrap()
            .as_str()
            .unwrap();
        assert!(brief.starts_with(&format!("brief for {name}\n")), "{brief}");
        assert!(brief.contains("vega post done"), "{brief}");
    }
}

#[test]
fn hc_worktree_falls_back_to_tab_without_a_local_app() {
    for unavailable in ["binary", "socket", "window", "structured"] {
        let f = Fixture::new();
        fake_worktree(&f);
        match unavailable {
            "binary" => fs::remove_file(f.root().join("bin/herdr-app")).unwrap(),
            "socket" => fs::remove_file(f.root().join("config/herdr-app/herdr-app.sock")).unwrap(),
            _ => fs::write(f.root().join("app-unavailable"), unavailable).unwrap(),
        }
        let o = f
            .cmd()
            .args([
                "spawn",
                "worker",
                "--kind",
                "codex",
                "--worktree",
                "fix-branch",
                "--prompt",
                "do the task",
                "--",
                "-m",
                "chosen",
            ])
            .output()
            .unwrap();
        assert!(
            o.stderr.is_empty(),
            "{}",
            String::from_utf8_lossy(&o.stderr)
        );
        let text = success(o);
        assert_eq!(text.matches("no local herdr-app").count(), 1, "{text}");
        let calls = f.calls();
        let run = &calls.iter().find(|v| v[0] == "run").unwrap()[1];
        assert_eq!(run["cwd"], f.root().join("worktree").to_str().unwrap());
        assert_eq!(run["caller"], "t7");
        assert_eq!(run["no_parent"], false);
        assert_eq!(run["labels"]["herdr.space"], "s1");
        assert_eq!(run["labels"]["vega.harness"], "codex");
        assert!(run["labels"].get("vega.worktree-placeholder").is_none());
        let brief = run["argv"]
            .as_array()
            .unwrap()
            .last()
            .unwrap()
            .as_str()
            .unwrap();
        assert!(
            brief.contains("do the task") && brief.contains("vega post done"),
            "{brief}"
        );
        let shown = f.run(&["show", "worker"]);
        assert!(shown.contains("t7"), "{shown}");
        let app = fs::read_to_string(f.root().join("app-calls")).unwrap_or_default();
        assert_eq!(
            app,
            if unavailable == "window" || unavailable == "structured" {
                "ls\n"
            } else {
                ""
            }
        );
    }
}

#[test]
fn remote_hc_worktree_uses_target_preparation_and_no_local_app_space() {
    let f = Fixture::new();
    // Execute the actual prepare command under a separate target home. Local wt
    // is deliberately absent: all worktree filesystem operations must run there.
    let remote = f.root().join("remote-home");
    fs::create_dir_all(remote.join("bin")).unwrap();
    fs::create_dir(remote.join("worktree")).unwrap();
    fake_direnv(&remote);
    fs::write(remote.join("worktree/.envrc"), "exit 1\n").unwrap();
    fs::write(remote.join("worktree/.approved"), "").unwrap();
    let wt = remote.join("bin/wt");
    fs::write(
        &wt,
        r#"#!/usr/bin/python3
import json, os, sys
from pathlib import Path
root=Path(os.environ['HOME'])
with open(root/'wt-calls','a') as f: f.write(json.dumps(sys.argv[1:])+'\n')
if sys.argv[1:] == ['--version']: print('fixture wt')
elif sys.argv[-3:] == ['hook','show','--format=json']: print('[{"type":"post-start","name":"remote-build","needs_approval":false}]')
elif sys.argv[3:5] == ['hook', 'post-start']:
 assert '--foreground' in sys.argv and Path(sys.argv[2]) == root/'worktree'
 print('✗ post-start user:remote-build failed (exit code 1)', file=sys.stderr)
else: print(json.dumps({'path':str(root/'worktree'),'action':'created','base_branch':'main'}))
"#,
    )
    .unwrap();
    fs::set_permissions(&wt, fs::Permissions::from_mode(0o755)).unwrap();
    let text = success(f.cmd()
        .env("TEST_MUX_EXE", env!("CARGO_BIN_EXE_vega-mux"))
        .env("TEST_MACHINES", r#"{"machines":[{"name":"remote","host":"remote","id":"id","version":"0.1.18","state":"connected","target":"user@remote","via":false}]}"#)
        .args(["spawn", "worker", "--kind", "codex", "--machine", "remote", "--cwd", "/remote/repo", "--worktree", "fix-branch", "--base", "main", "--prompt", "remote task", "--", "-m", "chosen"]).output().unwrap());
    assert!(text.contains("child remains unplaced"), "{text}");
    assert!(
        text.contains("post-start failed: user:remote-build"),
        "{text}"
    );
    let calls = f.calls();
    let prepare = calls
        .iter()
        .find(|c| c[0] == "exec" && c[7] == "prepare")
        .unwrap();
    assert_eq!(prepare[4].as_str().unwrap().parse::<f64>().unwrap(), 210.0);
    let run = &calls.iter().find(|v| v[0] == "run").unwrap()[1];
    assert_eq!(run["cwd"], remote.join("worktree").to_str().unwrap());
    assert_eq!(run["on"], "remote");
    assert_eq!(run["argv"][0], "direnv");
    assert!(remote.join("direnv-probes").exists());
    assert!(!f.root().join("direnv-probes").exists());
    assert_eq!(run["caller"], "t7");
    assert_eq!(run["no_parent"], false);
    assert!(run["labels"].get("herdr.space").is_none());
    assert!(run["argv"]
        .as_array()
        .unwrap()
        .last()
        .unwrap()
        .as_str()
        .unwrap()
        .contains("remote task"));
    let wt_calls = fs::read_to_string(remote.join("wt-calls")).unwrap();
    assert!(
        wt_calls.contains("fix-branch") && wt_calls.contains("--base") && wt_calls.contains("main"),
        "{wt_calls}"
    );
}

#[test]
fn hc_worktree_warns_when_the_shown_space_cannot_be_reselected() {
    let f = Fixture::new();
    let tree = f.root().join("worktree");
    fs::create_dir(&tree).unwrap();
    let wt = f.root().join("bin/wt");
    fs::write(
        &wt,
        r#"#!/usr/bin/python3
import json, os, sys
from pathlib import Path
root=Path(os.environ['HOME'])
with open(root/'wt-calls','a') as f: f.write(json.dumps(sys.argv[1:])+'\n')
if sys.argv[1:] == ['--version']: print('fixture wt')
elif sys.argv[-3:] == ['hook','show','--format=json']: print('[]')
else: print(json.dumps({'path':str(root/'worktree'),'action':'created','base_branch':'main'}))
"#,
    )
    .unwrap();
    fs::set_permissions(&wt, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(
        f.root().join("app-ls.json"),
        r#"{"spaces":[{"id":"s1","active":true}]}"#,
    )
    .unwrap();
    fs::write(f.root().join("app-select-fails"), "").unwrap();
    let o = f
        .cmd()
        .args([
            "spawn",
            "worker",
            "--kind",
            "codex",
            "--worktree",
            "fix-branch",
            "--",
            "-m",
            "chosen",
        ])
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&o.stderr).into_owned();
    success(o);
    assert!(err.contains("cannot show space s1 again"), "{err}");
}

#[test]
fn hc_worktree_uses_wt_path_and_the_created_app_space() {
    let f = Fixture::new();
    let tree = f.root().join("worktree");
    fs::create_dir(&tree).unwrap();
    let wt = f.root().join("bin/wt");
    fs::write(
        &wt,
        r#"#!/usr/bin/python3
import json, os, sys
from pathlib import Path
root=Path(os.environ['HOME'])
with open(root/'wt-calls','a') as f: f.write(json.dumps(sys.argv[1:])+'\n')
if sys.argv[1:] == ['--version']: print('fixture wt')
elif sys.argv[-3:] == ['hook','show','--format=json']: print('[]')
else: print(json.dumps({'path':str(root/'worktree'),'action':'created','base_branch':'main'}))
"#,
    )
    .unwrap();
    fs::set_permissions(&wt, fs::Permissions::from_mode(0o755)).unwrap();
    // The person looks at s1 while the sentinel's space is made.
    fs::write(
        f.root().join("app-ls.json"),
        r#"{"spaces":[{"id":"s1","active":true},{"id":"s0","active":false}]}"#,
    )
    .unwrap();
    f.run(&[
        "spawn",
        "worker",
        "--kind",
        "codex",
        "--worktree",
        "fix-branch",
        "--base",
        "main",
        "--",
        "-m",
        "chosen",
    ]);
    let calls = f.calls();
    let run = &calls.iter().find(|v| v[0] == "run").unwrap()[1];
    assert_eq!(run["cwd"], tree.to_str().unwrap());
    assert_eq!(run["labels"]["herdr.space"], "s2");
    assert!(run["labels"].get("vega.worktree-placeholder").is_none());
    assert_eq!(run["labels"]["vega.harness"], "codex");
    let worker = run["name"].as_str().unwrap();
    // The space.new shell goes once the agent is in the space: one terminal left.
    let verbs: Vec<_> = calls.iter().map(|v| v[0].as_str().unwrap()).collect();
    let at = |verb: &str, t: &str| calls.iter().position(|v| v[0] == verb && v[1] == t);
    let (killed, removed) = (at("kill", "t0").unwrap(), at("rm", "t0").unwrap());
    let ran = verbs.iter().position(|v| *v == "run").unwrap();
    assert!(ran < killed && killed < removed, "{verbs:?}");
    let left: Value =
        serde_json::from_str(&fs::read_to_string(f.root().join("terminals.json")).unwrap())
            .unwrap();
    assert_eq!(left.as_object().unwrap().len(), 1, "{left}");
    f.run(&["close", worker]);
    let terminals: Value =
        serde_json::from_str(&fs::read_to_string(f.root().join("terminals.json")).unwrap())
            .unwrap();
    assert!(
        terminals.as_object().unwrap().is_empty(),
        "owned space shell must close with its worker: {terminals}"
    );
    let app = fs::read_to_string(f.root().join("app-calls")).unwrap();
    assert!(
        app.contains(&format!(
            "space.new --name fix-branch --folder {}",
            tree.display()
        )),
        "{app}"
    );
    assert!(
        app.contains("do space.select --id s1"),
        "the space shown before the spawn is shown again: {app}"
    );
    let wt_calls: Vec<Value> = fs::read_to_string(f.root().join("wt-calls"))
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert!(wt_calls.iter().any(|c| c
        .as_array()
        .unwrap()
        .windows(2)
        .any(|w| w[0] == "--base" && w[1] == "main")));
}

#[test]
fn remote_hc_spawn_routes_to_machine_without_local_space_label() {
    let f = Fixture::new();
    fs::write(f.root().join("app-unavailable"), "structured").unwrap();
    let out = success(
        f.cmd()
            .env("TEST_MACHINES", r#"{"machines":[{"name":"remote","host":"remote","id":"id","version":"0.1.18","state":"connected","target":"user@remote","via":false}]}"#)
            .args(["spawn", "worker", "--kind", "codex", "--machine", "remote", "--cwd", "/remote/repo", "--", "-m", "chosen"])
            .output().unwrap(),
    );
    assert!(out.contains("remote/t8"), "{out}");
    let calls = f.calls();
    let run = &calls.iter().find(|v| v[0] == "run").unwrap()[1];
    assert_eq!(run["on"], "remote");
    assert_eq!(run["cwd"], "/remote/repo");
    assert_eq!(run["argv"][0], "codex");
    assert!(run["labels"].get("herdr.space").is_none());
    assert_eq!(run["labels"]["vega.kind"], "codex");
    assert_eq!(run["labels"]["vega.mode"], "headless");
    assert_eq!(run["labels"]["vega.role"], "sentinel");
    assert!(out.contains("child remains unplaced"));
    assert!(!f.root().join("renice-calls").exists());
}

#[test]
fn hc_home_filters_space_and_finished_rows_and_reports_empty_state() {
    let f = Fixture::new();
    f.spawn();
    let path = f.root().join("terminals.json");
    let mut ts: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let mut other = ts["t8"].clone();
    other["address"] = "t9".into();
    other["name"] = "other-space".into();
    other["labels"]["herdr.space"] = "s2".into();
    ts["t9"] = other;
    let mut finished = ts["t8"].clone();
    finished["address"] = "t10".into();
    finished["name"] = "finished-worker".into();
    finished["state"] = "finished".into();
    ts["ta"] = finished;
    fs::write(&path, ts.to_string()).unwrap();

    let home = success(f.cmd().output().unwrap());
    assert!(home.contains("agents[2]"), "{home}");
    assert!(home.contains("t7,codex,parent,"), "{home}");
    assert!(home.contains("t8,codex,worker,"), "{home}");
    assert!(
        !home.contains("other-space") && !home.contains("finished-worker"),
        "{home}"
    );
    let all = f.run(&["--all"]);
    assert!(all.contains("agents[3]"), "{all}");
    assert!(all.contains("t9,codex,other-space,"), "{all}");
    assert!(!all.contains("finished-worker"), "{all}");

    ts["t8"]["state"] = "finished".into();
    fs::write(&path, ts.to_string()).unwrap();
    // A snapshot may omit the caller while get still verifies its identity.
    let empty = success(f.cmd().env("TEST_HIDE_PARENT", "1").output().unwrap());
    assert!(empty.contains("agents: 0 live agents"), "{empty}");
    ts["t9"]["state"] = "finished".into();
    fs::write(&path, ts.to_string()).unwrap();
    let empty_all = success(
        f.cmd()
            .env("TEST_HIDE_PARENT", "1")
            .arg("--all")
            .output()
            .unwrap(),
    );
    assert!(empty_all.contains("agents: 0 live agents"), "{empty_all}");
}

#[test]
fn hc_home_rejects_machine_scope_inside_and_outside_hc() {
    for outside in [false, true] {
        for all in [false, true] {
            let f = Fixture::new();
            let mut cmd = f.cmd();
            cmd.args(["--machine", "corp"]);
            if outside {
                cmd.env_remove("HC_TERMINAL_ID").args(["--backend", "hc"]);
            }
            if all {
                cmd.arg("--all");
            }
            let out = cmd.output().unwrap();
            let stdout = String::from_utf8(out.stdout).unwrap();
            assert_eq!(out.status.code(), Some(1), "{stdout}");
            assert!(stdout.contains("error{code,message,hint}:"), "{stdout}");
            assert!(stdout.contains("unsupported_scope"), "{stdout}");
            assert!(
                stdout.contains("run `vega mux` on that machine"),
                "{stdout}"
            );
            assert!(!stdout.contains("agents["), "{stdout}");
            assert!(!stdout.contains("agents: 0"), "{stdout}");
            let calls = fs::read_to_string(f.root().join("calls")).unwrap_or_default();
            assert!(
                !calls.lines().any(|line| {
                    let call: Value = serde_json::from_str(line).unwrap();
                    call[0] == "ls"
                }),
                "{calls}"
            );
        }
    }
}

#[test]
fn remote_prepare_uses_target_trust_and_copies_hook_approvals() {
    let f = Fixture::new();
    let remote = f.root().join("remote-home");
    let main = remote.join("repo/main");
    let tree = remote.join("repo/worker");
    fs::create_dir_all(&main).unwrap();
    let git = |cwd: &Path, args: &[&str]| {
        success(
            Command::new("git")
                .current_dir(cwd)
                .args(args)
                .output()
                .unwrap(),
        );
    };
    git(&main, &["init", "-b", "main"]);
    git(
        &main,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.test",
            "commit",
            "--allow-empty",
            "-m",
            "initial",
        ],
    );
    git(
        &remote,
        &[
            "clone",
            "--shared",
            main.to_str().unwrap(),
            tree.to_str().unwrap(),
        ],
    );
    git(&tree, &["checkout", "--detach"]);
    let main = main.canonicalize().unwrap();
    let tree = tree.canonicalize().unwrap();
    fs::create_dir_all(remote.join(".codex")).unwrap();
    let config = format!("[projects.\"{}\"]\ntrust_level = \"trusted\"\n\n[hooks.state.\"{}/.codex/hooks.json:stop:0:0\"]\ntrusted_hash = \"sha256:approved\"\n", main.display(), main.display());
    fs::write(remote.join(".codex/config.toml"), &config).unwrap();
    let out = success(
        f.cmd()
            .env("TEST_MUX_EXE", env!("CARGO_BIN_EXE_vega-mux"))
            .env(
                "TEST_MACHINES",
                r#"{"machines":[{"name":"remote","host":"remote","id":"id","version":"0.1.18","state":"connected","target":"user@remote"}]}"#,
            )
            .args([
                "spawn",
                "worker",
                "--kind",
                "codex",
                "--machine",
                "remote",
                "--cwd",
                tree.to_str().unwrap(),
                "--",
                "-m",
                "chosen",
            ])
            .output()
            .unwrap(),
    );
    assert!(out.contains("hook approvals copied"), "{out}");
    let written = fs::read_to_string(remote.join(".codex/config.toml")).unwrap();
    assert!(
        written.contains(&format!("[projects.\"{}\"]", tree.display())),
        "{written}"
    );
    assert!(written.contains(&format!("{}/.codex/hooks.json:stop:0:0", tree.display())));
    assert!(!f.root().join(".codex/config.toml").exists());
    let calls = f.calls();
    let prepare = calls.iter().position(|v| v[0] == "exec").unwrap();
    let launch = calls.iter().position(|v| v[0] == "run").unwrap();
    assert!(prepare < launch);
}

#[test]
fn remote_preparation_failure_never_launches() {
    let f = Fixture::new();
    let out = f
        .cmd()
        .env("TEST_PREPARE_FAIL", "1")
        .env(
            "TEST_MACHINES",
            r#"{"machines":[{"name":"remote","host":"remote","id":"id","version":"0.1.18","state":"connected","target":"user@remote"}]}"#,
        )
        .args([
            "spawn",
            "worker",
            "--kind",
            "codex",
            "--machine",
            "remote",
            "--cwd",
            "/remote/repo",
            "--",
            "-m",
            "chosen",
        ])
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(!f.calls().iter().any(|v| v[0] == "run"));
}

#[test]
fn hc_session_is_bound_before_dispatch() {
    let f = Fixture::new();
    f.spawn();
    success(
        f.cmd()
            .env("HC_TERMINAL_ID", "t8")
            .env("CODEX_THREAD_ID", "eager-session")
            .args([
                "prepare",
                "--kind",
                "pi",
                "--cwd",
                f.root().to_str().unwrap(),
            ])
            .output()
            .unwrap(),
    );
    let records: Vec<Value> = fs::read_dir(f.root().join("state/vega/spawns"))
        .unwrap()
        .map(|p| serde_json::from_slice(&fs::read(p.unwrap().path()).unwrap()).unwrap())
        .collect();
    let child = records.iter().find(|v| v["pane"] == "t8").unwrap();
    assert_eq!(child["session"], "eager-session");
}

fn mode_remote(f: &Fixture) -> std::path::PathBuf {
    let remote = f.root().join("remote-home");
    fs::create_dir_all(remote.join("bin")).unwrap();
    fs::copy(f.root().join("bin/hc"), remote.join("bin/hc")).unwrap();
    fs::write(
        remote.join("terminals.json"),
        serde_json::json!({"t8":{
            "address":"t8", "name":"worker", "state":"live", "parent":"t7",
            "argv":[], "cwd":"/remote/repo", "created_ms":0,
            "screen":"exact", "cols":80, "rows":24, "labels":{},
            "pid": std::process::id(), "status":{"app":"codex","state":"idle"}
        }})
        .to_string(),
    )
    .unwrap();
    remote
}

#[test]
fn remote_mode_uses_target_local_store_for_reads_and_writes() {
    let f = Fixture::new();
    let remote = mode_remote(&f);
    for (args, expected) in [
        (
            vec!["mode", "--machine", "remote", "t8", "headed"],
            "headed",
        ),
        (vec!["mode", "hc:remote/t8"], "headed"),
        (
            vec!["mode", "--machine", "remote", "worker", "headless"],
            "headless",
        ),
        (vec!["--machine", "remote", "mode", "t8"], "headless"),
        (vec!["mode", "remote/t8", "headed"], "headed"),
        (vec!["mode", "remote/t8."], "headed"),
        (vec!["mode", "`remote/t8`"], "headed"),
    ] {
        let out = success(
            f.cmd()
                .env("TEST_MUX_EXE", env!("CARGO_BIN_EXE_vega-mux"))
                .args(args)
                .output()
                .unwrap(),
        );
        assert!(out.contains(&format!("mode: {expected}")), "{out}");
        let local = success(
            f.cmd()
                .env("HOME", &remote)
                .env_remove("XDG_STATE_HOME")
                .env_remove("XDG_CONFIG_HOME")
                .args(["mode", "t8"])
                .output()
                .unwrap(),
        );
        assert!(local.contains(&format!("mode: {expected}")), "{local}");
        let mode =
            fs::read_to_string(remote.join(".local/state/vega/modes/local_hc-7438")).unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&mode).unwrap()["mode"],
            expected
        );
    }
    assert!(!f.root().join("state/vega/modes").exists());
    let calls = f.calls();
    let exec = calls.iter().find(|v| v[0] == "exec").unwrap();
    assert_eq!(exec[2], "remote");
    assert!(exec.as_array().unwrap().iter().any(|v| v == "hc:t8"));
}

#[test]
fn remote_mode_never_reports_success_for_unconfirmed_execution() {
    for failure in [
        "exit",
        "old",
        "json",
        "base64",
        "mismatch",
        "timeout",
        "truncated",
    ] {
        let f = Fixture::new();
        let out = f
            .cmd()
            .env("TEST_MODE_FAILURE", failure)
            .args(["mode", "--machine", "remote", "t8", "headed"])
            .output()
            .unwrap();
        assert!(!out.status.success(), "accepted {failure}");
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(text.contains("remote_mode_failed"), "{failure}: {text}");
        assert!(!text.contains("mode: headed"), "{failure}: {text}");
        assert!(!f.root().join("state/vega/modes").exists());
    }
}

#[test]
fn remote_mode_reports_target_write_failures_and_refuses_conflicting_hosts() {
    let f = Fixture::new();
    let remote = mode_remote(&f);
    fs::create_dir_all(remote.join(".local/state/vega")).unwrap();
    fs::write(remote.join(".local/state/vega/modes"), "not a directory").unwrap();
    let out = f
        .cmd()
        .env("TEST_MUX_EXE", env!("CARGO_BIN_EXE_vega-mux"))
        .args(["mode", "--machine", "remote", "t8", "headed"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("remote_mode_failed"));
    let out = f
        .cmd()
        .args(["mode", "--machine", "remote", "other/t8", "headed"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("different hosts"));
    assert_eq!(f.calls().iter().filter(|v| v[0] == "exec").count(), 1);
    assert!(!f.root().join("state/vega/modes").exists());
}

#[test]
fn remote_mode_refuses_unavailable_transport_and_disallowed_direction() {
    for (variable, value, expected) in [
        ("TEST_PREPARE_FAIL", "1", "remote_mode_failed"),
        ("VEGA_POST_HOST", "puck", "machine_direction"),
    ] {
        let f = Fixture::new();
        let out = f
            .cmd()
            .env(variable, value)
            .args(["mode", "--machine", "remote", "t8", "headed"])
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(!out.status.success());
        assert!(text.contains(expected), "{text}");
        assert!(!f.root().join("state/vega/modes").exists());
    }
}

const REMOTE_MACHINES: &str = r#"{"machines":[{"name":"remote","host":"remote","id":"id","version":"0.1.18","state":"connected","target":"user@remote","via":false}]}"#;

fn remote_spawn_command(f: &Fixture) -> Command {
    let mut c = f.cmd();
    c.env("TEST_MUX_EXE", env!("CARGO_BIN_EXE_vega-mux"))
        .env("TEST_MACHINES", REMOTE_MACHINES)
        .args([
            "spawn",
            "worker",
            "--kind",
            "codex",
            "--machine",
            "remote",
            "--cwd",
            "/remote/repo",
            "--prompt",
            "implement remote task",
        ]);
    c
}

#[test]
fn remote_spawn_identifies_the_caller_and_missing_label_before_launch() {
    let f = Fixture::new();
    let out = remote_spawn_command(&f)
        .env("TEST_MACHINES", r#"{"machines":[]}"#)
        .args(["--", "-m", "chosen"])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(!out.status.success());
    for part in [
        "unknown_machine",
        "caller on test",
        "--machine label remote",
        "hc machine ls",
    ] {
        assert!(text.contains(part), "{text}");
    }
    assert!(!f.calls().iter().any(|c| c[0] == "run" || c[0] == "exec"));
}

#[test]
fn remote_spawn_records_are_readable_on_the_pane_host() {
    for headless in [false, true] {
        let f = Fixture::new();
        let remote = mode_remote(&f);
        let mut command = remote_spawn_command(&f);
        if !headless {
            command.arg("--headed");
        }
        success(command.args(["--", "-m", "chosen"]).output().unwrap());
        let state = remote.join(".local/state/vega");
        let mode = if headless { "headless" } else { "headed" };
        for verb in ["mode", "show"] {
            let text = success(
                f.cmd()
                    .env("HOME", &remote)
                    .env_remove("XDG_STATE_HOME")
                    .env_remove("XDG_CONFIG_HOME")
                    .env("VEGA_POST_HOST", "remote")
                    .args([verb, "t8"])
                    .output()
                    .unwrap(),
            );
            assert!(text.contains(&format!("mode: {mode}")), "{text}");
            if verb == "show" {
                assert!(text.contains("parent: t7\n"), "{text}");
                assert!(text.contains("title: implement remote task"), "{text}");
                assert!(text.contains("cwd: /remote/repo"), "{text}");
                assert!(text.contains("model: chosen"), "{text}");
            } else {
                assert!(!text.contains("no parent recorded"), "{text}");
            }
        }
        let read = |kind: &str| fs::read_to_string(state.join(kind).join("local_hc-7438")).unwrap();
        let record: Value = serde_json::from_str(&read("spawns")).unwrap();
        assert_eq!(record["pane"], "t8");
        assert_eq!(record["cwd"], "/remote/repo");
        assert_eq!(
            record["parent"],
            serde_json::json!({"pane":"t7","host":"test"})
        );
        assert!(read("briefs").parse::<u64>().unwrap() > 0);
        assert!(!state.join("undelivered/local_hc-7438").exists());
        let calls = f.calls();
        let exec = calls
            .iter()
            .find(|v| {
                v.as_array()
                    .is_some_and(|a| a.iter().any(|v| v == "record-spawn"))
            })
            .unwrap();
        assert_eq!(exec[4], "15.0");
    }
}

#[test]
fn remote_spawn_removes_stale_parent_title_and_brief_for_no_parent() {
    let f = Fixture::new();
    let remote = mode_remote(&f);
    for kind in ["parents", "tasks", "undelivered"] {
        let dir = remote.join(".local/state/vega").join(kind);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("local_hc-7438"), "stale").unwrap();
    }
    success(
        f.cmd()
            .env("TEST_MUX_EXE", env!("CARGO_BIN_EXE_vega-mux"))
            .env("TEST_MACHINES", REMOTE_MACHINES)
            .args([
                "spawn",
                "worker",
                "--kind",
                "codex",
                "--machine",
                "remote",
                "--cwd",
                "/remote/repo",
                "--no-parent",
                "--headless",
            ])
            .output()
            .unwrap(),
    );
    for kind in ["parents", "tasks", "undelivered"] {
        assert!(!remote
            .join(".local/state/vega")
            .join(kind)
            .join("local_hc-7438")
            .exists());
    }
    let text = success(
        f.cmd()
            .env("HOME", &remote)
            .env_remove("XDG_STATE_HOME")
            .args(["mode", "t8"])
            .output()
            .unwrap(),
    );
    assert!(
        text.contains("mode: headless") && text.contains("no parent recorded"),
        "{text}"
    );
}

#[test]
fn remote_spawn_keeps_undelivered_brief_on_target() {
    let f = Fixture::new();
    let remote = mode_remote(&f);
    let out = remote_spawn_command(&f)
        .env("TEST_UNDELIVERED", "1")
        .args(["--", "-m", "chosen"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("brief_not_delivered"));
    let brief: Value = serde_json::from_slice(
        &fs::read(remote.join(".local/state/vega/undelivered/local_hc-7438")).unwrap(),
    )
    .unwrap();
    assert_eq!(brief["brief"], "implement remote task");
    assert_eq!(brief["name"], "worker");
    assert_eq!(brief["no_parent"], false);
}

#[test]
fn remote_spawn_reports_unconfirmed_records_without_claiming_success() {
    for failure in [
        "unavailable",
        "exit",
        "old",
        "json",
        "base64",
        "mismatch",
        "timeout",
        "truncated",
    ] {
        let f = Fixture::new();
        mode_remote(&f);
        let out = remote_spawn_command(&f)
            .env("TEST_RECORD_FAILURE", failure)
            .args(["--", "-m", "chosen"])
            .output()
            .unwrap();
        assert!(!out.status.success(), "accepted {failure}");
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(
            text.contains("remote_spawn_record_failed") && text.contains("remote/t8 started"),
            "{failure}: {text}"
        );
        assert!(!text.contains("spawned:"), "{failure}: {text}");
    }
}

#[test]
fn remote_spawn_reports_each_target_record_write_failure() {
    for kind in [
        "spawns",
        "modes",
        "parents",
        "tasks",
        "briefs",
        "undelivered",
    ] {
        let f = Fixture::new();
        let remote = mode_remote(&f);
        let path = remote.join(".local/state/vega").join(kind);
        fs::create_dir_all(&path).unwrap();
        // A directory in place of the record blocks both replacement and removal.
        fs::create_dir(path.join("local_hc-7438")).unwrap();
        let out = remote_spawn_command(&f)
            .args(["--", "-m", "chosen"])
            .output()
            .unwrap();
        assert!(!out.status.success(), "accepted {kind}");
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(
            text.contains("remote_spawn_record_failed")
                && text.contains(&format!("cannot save {kind}")),
            "{kind}: {text}"
        );
        assert!(!text.contains("spawned:"), "{kind}: {text}");
    }
}

#[test]
fn target_spawn_receiver_rejects_tui_and_invalid_requests() {
    use base64::Engine;
    let f = Fixture::new();
    let record = vega_herdr::state::SpawnRecord {
        backend: "hc".into(),
        pane: "t8".into(),
        name: "worker".into(),
        kind: "codex".into(),
        cwd: "/remote/tree".into(),
        mode: "headed".into(),
        parent: Some(vega_herdr::state::Parent {
            pane: "t7".into(),
            host: "caller".into(),
        }),
        task: Some("task title".into()),
        started_ms: Some(123),
        ..Default::default()
    };
    let request = serde_json::json!({"schema":1,"record":record,"undelivered":"brief"});
    let encode = |v: &Value| base64::engine::general_purpose::STANDARD.encode(v.to_string());
    let text = success(
        f.cmd()
            .args(["record-spawn", &encode(&request)])
            .output()
            .unwrap(),
    );
    assert_eq!(serde_json::from_str::<Value>(&text).unwrap(), request);
    for kind in [
        "spawns",
        "modes",
        "parents",
        "tasks",
        "briefs",
        "undelivered",
    ] {
        assert!(f
            .root()
            .join("state/vega")
            .join(kind)
            .join("local_hc-7438")
            .exists());
    }
    for change in [
        serde_json::json!({"schema":2}),
        serde_json::json!({"record":{"pane":"remote/t8"}}),
        // The removed herdr TUI backend: such a record is never written.
        serde_json::json!({"record":{"backend":"herdr"}}),
        serde_json::json!({"record":{"backend":"herdr","pane":"w1:p2"}}),
        serde_json::json!({"record":{"mode":"bogus"}}),
        // The target only learns checkout paths from its own local Git.
        serde_json::json!({"record":{"checkout":{"root":"/old","common":"/repo","linked":true,"branch":"main"}}}),
        serde_json::json!({"undelivered":false}),
    ] {
        let mut invalid = request.clone();
        if let Some(r) = change.get("record") {
            for (k, v) in r.as_object().unwrap() {
                invalid["record"][k] = v.clone();
            }
        } else {
            for (k, v) in change.as_object().unwrap() {
                invalid[k] = v.clone();
            }
        }
        let out = f
            .cmd()
            .args(["record-spawn", &encode(&invalid)])
            .output()
            .unwrap();
        assert!(!out.status.success(), "accepted {invalid}");
        assert!(serde_json::from_slice::<Value>(&out.stdout)
            .unwrap()
            .get("error")
            .is_some());
    }
    let out = f
        .cmd()
        .args(["--machine", "remote", "record-spawn", &encode(&request)])
        .output()
        .unwrap();
    assert!(!out.status.success());
}

#[test]
fn remote_show_uses_live_metadata_without_local_spawn_records() {
    let f = Fixture::new();
    let mut terminal = serde_json::json!({
        "address":"io/t36", "name":"guide", "state":"live", "pid":1,
        "argv":["claude", "--model", "claude-fable-5-2"],
        "cwd":"/remote/repo", "created_ms":0, "screen":"exact", "cols":80,"rows":24,
        "status":{"app":"claude-code","state":"done"}, "parent":"ganymede/t1j",
        "labels":{"vega.mode":"headed","vega.parent":"↑ t1j","vega.harness":"claude"}
    });
    let save = |t: &Value| {
        fs::write(
            f.root().join("terminals.json"),
            serde_json::json!({"io/t36":t}).to_string(),
        )
        .unwrap()
    };
    save(&terminal);
    let output = f.run(&["show", "io/t36"]);
    for expected in [
        "parent: ganymede/t1j",
        "mode: headed",
        "tier: -",
        "model: claude-fable-5-2",
    ] {
        assert!(output.contains(expected), "{output}");
    }
    terminal["labels"]["vega.mode"] = "headless".into();
    terminal["labels"]["vega.tier"] = "balanced".into();
    terminal["labels"]["vega.model"] = "published-model".into();
    terminal["labels"]["vega.tier-why"] = "remote justification".into();
    terminal["labels"]["vega.bead"] = "work-1".into();
    save(&terminal);
    let output = f.run(&["show", "hc:io/t36"]);
    for expected in [
        "parent: ganymede/t1j",
        "mode: headless",
        "tier: balanced",
        "tier_why: remote justification",
        "bead: work-1",
        "model: published-model",
    ] {
        assert!(output.contains(expected), "{output}");
    }
    terminal["labels"] = serde_json::json!({});
    terminal["argv"] = serde_json::json!(["claude"]);
    save(&terminal);
    let output = f.run(&["show", "io/t36"]);
    assert!(output.contains("mode: -"), "{output}");
    assert!(output.contains("model: -"), "{output}");
    assert!(f
        .calls()
        .iter()
        .all(|c| ["connect", "get", "read"].contains(&c[0].as_str().unwrap())));
}

fn fake_bd(f: &Fixture) {
    let path = f.root().join("bin/bd");
    fs::write(&path, include_str!("fixtures/bd.py")).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn bead_spawn_project_discovery_distinguishes_non_repository_from_broken_repository() {
    // Force /tmp so a caller's TMPDIR inside a checkout cannot supply a parent
    // repository accidentally. The fake bd supports manual tasks outside Git.
    let f = Fixture::new();
    fake_bd(&f);
    let outside = tempfile::Builder::new()
        .prefix("vega-mux-nonrepo-")
        .tempdir_in("/tmp")
        .unwrap();
    let output = f
        .cmd()
        .current_dir(outside.path())
        .args([
            "spawn", "manual", "--kind", "codex", "--bead", "work-1", "--", "-m", "chosen",
        ])
        .output()
        .unwrap();
    success(output);
    let calls = f.calls();
    assert!(calls.iter().any(|c| c[0] == "run"));
    assert!(Command::new("git")
        .args(["init", "-q"])
        .current_dir(outside.path())
        .status()
        .unwrap()
        .success());
    fs::write(outside.path().join(".git/config"), "[broken\n").unwrap();
    let output = f
        .cmd()
        .current_dir(outside.path())
        .args([
            "spawn", "broken", "--kind", "codex", "--bead", "work-1", "--", "-m", "chosen",
        ])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stdout).contains("project_git_failed"));
    assert_eq!(
        f.calls().iter().filter(|c| c[0] == "run").count(),
        calls.iter().filter(|c| c[0] == "run").count()
    );
    fs::remove_dir_all(outside.path().join(".git")).unwrap();
    let output = f
        .cmd()
        .current_dir(outside.path())
        .args([
            "spawn",
            "automatic",
            "--kind",
            "codex",
            "--bead",
            "work-1",
            "--dispatch",
            "d1",
            "--",
            "-m",
            "chosen",
        ])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("dispatch requires a project repository")
    );
    assert_eq!(
        f.calls().iter().filter(|c| c[0] == "run").count(),
        calls.iter().filter(|c| c[0] == "run").count()
    );
}

#[test]
fn bead_policy_types_labels_overrides_notes_and_show() {
    for (kind, labels, explicit, why, expected, reason) in [
        ("task", "[]", None, None, "balanced", "bead type task"),
        ("bug", "[]", None, None, "balanced", "bead type bug"),
        ("feature", "[]", None, None, "balanced", "bead type feature"),
        ("epic", "[]", None, None, "balanced", "bead type epic"),
        ("chore", "[]", None, None, "budget", "bead type chore"),
        (
            "decision",
            "[]",
            None,
            Some("architecture"),
            "flagship",
            "architecture",
        ),
        (
            "research",
            "[]",
            None,
            Some("root cause"),
            "flagship",
            "root cause",
        ),
        (
            "task",
            r#"["tier:budget"]"#,
            None,
            None,
            "budget",
            "bead label tier:budget",
        ),
        (
            "chore",
            r#"["tier:flagship"]"#,
            None,
            None,
            "flagship",
            "bead label tier:flagship",
        ),
        (
            "task",
            "[]",
            Some("budget"),
            Some("mechanical"),
            "budget",
            "mechanical",
        ),
        (
            "task",
            "[]",
            Some("flagship"),
            Some("deep analysis"),
            "flagship",
            "deep analysis",
        ),
        (
            "task",
            "[]",
            Some("balanced"),
            None,
            "balanced",
            "bead type task",
        ),
    ] {
        let f = Fixture::new();
        fake_bd(&f);
        let mut cmd = f.cmd();
        cmd.env("TEST_BD_TYPE", kind)
            .env("TEST_BD_LABELS", labels)
            .args([
                "spawn",
                "worker",
                "--kind",
                "codex",
                "--bead",
                "work-1",
                "--prompt",
                "implement",
            ]);
        if let Some(tier) = explicit {
            cmd.args(["--tier", tier]);
        }
        if let Some(why) = why {
            cmd.args(["--why", why]);
        }
        let effort = match kind {
            "chore" => {
                cmd.args(["--effort", "low"]);
                "low"
            }
            "bug" => {
                cmd.args(["--effort", "low"]);
                "high"
            }
            _ => "medium",
        };
        cmd.args(["--", "-m", "chosen"]);
        if kind == "bug" {
            cmd.args(["-c", "model_reasoning_effort=high"]);
        }
        success(cmd.output().unwrap());
        let calls = f.calls();
        let run = &calls.iter().find(|v| v[0] == "run").unwrap()[1];
        assert_eq!(run["labels"]["vega.tier"], expected);
        assert_eq!(run["labels"]["vega.model"], "chosen");
        assert_eq!(run["labels"]["vega.effort"], effort);
        let effort_arg = format!("model_reasoning_effort={effort}");
        let argv = run["argv"].as_array().unwrap();
        assert!(argv
            .windows(2)
            .any(|pair| pair[0] == "-c" && pair[1] == effort_arg));
        assert_eq!(
            argv.iter()
                .filter(|arg| arg
                    .as_str()
                    .is_some_and(|s| s.starts_with("model_reasoning_effort=")))
                .count(),
            1
        );
        assert_eq!(run["labels"]["vega.tier-why"], reason);
        assert_eq!(run["labels"]["vega.bead"], "work-1");
        assert!(run.to_string().contains("Bead: work-1"));
        assert!(run["argv"]
            .as_array()
            .unwrap()
            .last()
            .unwrap()
            .as_str()
            .unwrap()
            .starts_with("implement\n\nBead: work-1"));
        let bd_calls: Vec<Value> = fs::read_to_string(f.root().join("bd-calls"))
            .unwrap()
            .lines()
            .map(|s| serde_json::from_str(s).unwrap())
            .collect();
        assert_eq!(bd_calls.len(), 2);
        assert_eq!(
            bd_calls[1][3],
            format!("mux spawn selection: tier={expected}, model=chosen, effort={effort}, reason={reason}")
        );
        let shown = f.run(&["show", "worker"]);
        assert!(shown.contains(&format!("tier: {expected}")), "{shown}");
        assert!(shown.contains(&format!("effort: {effort}")), "{shown}");
        assert!(shown.contains(&format!("tier_why: {reason}")), "{shown}");
        assert!(shown.contains("bead: work-1"), "{shown}");
        let record: Value = serde_json::from_str(
            &fs::read_to_string(
                fs::read_dir(f.root().join("state/vega/spawns"))
                    .unwrap()
                    .next()
                    .unwrap()
                    .unwrap()
                    .path(),
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(record["tier_why"], reason);
        assert_eq!(record["effort"], effort);
        assert_eq!(record["bead"], "work-1");
        if kind == "task" && explicit.is_none() && labels == "[]" {
            success(
                f.cmd()
                    .env("HC_TERMINAL_ID", "t8")
                    .env("CODEX_THREAD_ID", "session-8")
                    .args(["show", "t8"])
                    .output()
                    .unwrap(),
            );
            f.run(&["close", "worker"]);
            f.run(&["reopen", "worker"]);
            let shown = f.run(&["show", "worker"]);
            assert!(shown.contains("effort: medium"), "{shown}");
            assert!(shown.contains("tier_why: bead type task"), "{shown}");
            assert!(shown.contains("bead: work-1"), "{shown}");
            assert_eq!(
                fs::read_to_string(f.root().join("bd-calls"))
                    .unwrap()
                    .lines()
                    .count(),
                2
            );
        }
    }
}

#[test]
fn bead_policy_errors_precede_briefs_and_terminal_calls() {
    for (kind, labels, tier, why, mode, error) in [
        ("task", "[]", Some("budget"), None, "", "--why"),
        ("decision", "[]", None, None, "", "--why"),
        ("task", "[]", Some("flagship"), None, "", "--why"),
        ("task", "[]", None, Some("  "), "", "nonempty"),
        ("other", "[]", None, None, "", "no tier policy"),
        (
            "task",
            r#"["tier:invalid"]"#,
            None,
            None,
            "",
            "valid tier label",
        ),
        (
            "task",
            r#"["tier:budget","tier:balanced"]"#,
            None,
            None,
            "",
            "valid tier label",
        ),
        ("task", "[]", None, None, "missing", "bead_not_found"),
        ("task", "[]", None, None, "invalid", "bead_read_failed"),
        ("task", "[]", None, None, "fail", "bead_command_failed"),
        ("task", "[]", None, None, "hang", "bead_timeout"),
    ] {
        let f = Fixture::new();
        fake_bd(&f);
        let mut cmd = f.cmd();
        cmd.env("TEST_BD_TYPE", kind)
            .env("TEST_BD_LABELS", labels)
            .env("TEST_BD_MODE", mode)
            .args([
                "spawn",
                "worker",
                "--kind",
                "codex",
                "--bead",
                "work-1",
                "--prompt-file",
                "/nonexistent/brief",
            ]);
        if let Some(tier) = tier {
            cmd.args(["--tier", tier]);
        }
        if let Some(why) = why {
            cmd.args(["--why", why]);
        }
        let out = cmd.output().unwrap();
        assert!(!out.status.success());
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(
            text.contains(error),
            "{text} lacks {error}; status={:?}; stderr={}",
            out.status,
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(!f.calls().iter().any(|v| v[0] == "run"));
    }
}

#[test]
fn missing_bd_and_failed_note_append_never_launch() {
    for missing in [true, false] {
        let f = Fixture::new();
        if !missing {
            fake_bd(&f);
        }
        let out = f
            .cmd()
            .env("TEST_BD_MODE", "update-fail")
            .args([
                "spawn", "worker", "--kind", "codex", "--bead", "work-1", "--", "-m", "chosen",
            ])
            .output()
            .unwrap();
        assert!(!out.status.success());
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(
            text.contains(if missing {
                "cannot run bd"
            } else {
                "bead_command_failed"
            }),
            "{text}"
        );
        if !missing {
            assert!(!f.calls().iter().any(|v| v[0] == "run"));
        }
    }
}

#[test]
fn flagship_without_bead_requires_why_even_with_model_or_no_parent() {
    for extra in [vec![], vec!["--no-parent"], vec!["--", "-m", "chosen"]] {
        let f = Fixture::new();
        let out = f
            .cmd()
            .args(["spawn", "worker", "--kind", "codex", "--tier", "flagship"])
            .args(extra)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2));
        assert!(String::from_utf8_lossy(&out.stdout).contains("--why"));
        assert!(!f.calls().iter().any(|v| v[0] == "run"));
    }
    let f = Fixture::new();
    f.run(&[
        "spawn",
        "worker",
        "--kind",
        "codex",
        "--tier",
        "flagship",
        "--why",
        "architecture",
        "--",
        "-m",
        "chosen",
    ]);
    assert!(f
        .run(&["show", "worker"])
        .contains("tier_why: architecture"));
}

#[test]
fn bead_uses_member_worktree_and_coordination_database() {
    let f = Fixture::new();
    fake_bd(&f);
    assert!(Command::new("python3")
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests/fixtures/group-beads.py"
        ))
        .arg(f.root())
        .arg("coord")
        .status()
        .unwrap()
        .success());
    let checkout = f.root().join("sentinel");
    let out = f
        .cmd()
        .env(
            "TEST_BD_DIR",
            f.root().canonicalize().unwrap().join("coord/.beads"),
        )
        .args([
            "spawn",
            "worker",
            "--kind",
            "codex",
            "--bead",
            "work-1",
            "--cwd",
            checkout.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    success(out);
    assert_eq!(
        fs::read_to_string(f.root().join("bd-cwd")).unwrap(),
        checkout.canonicalize().unwrap().to_str().unwrap()
    );
    let shown = f.run(&["show", "worker"]);
    assert!(shown.contains("tier: balanced"), "{shown}");
    assert!(shown.contains("model: gpt-6.1-sol"), "{shown}");
    assert!(fs::read_to_string(f.root().join("bd-calls"))
        .unwrap()
        .contains("model=gpt-6.1-sol"));
}

#[test]
fn windows_remote_spawn_preserves_native_argv_env_and_policy_records() {
    use base64::Engine;
    for (kind, exe) in [
        (
            "codex",
            r"C:\ProgramData\orrery\codex\0.166.0\bin\codex.exe",
        ),
        ("claude", r"C:\Users\hild\.local\bin\claude.exe"),
    ] {
        let f = Fixture::new();
        let cwd = r"G:\checkout Grüße with spaces\$literal";
        success(
            f.cmd()
                .env("TEST_MACHINES", REMOTE_MACHINES)
                .env("TEST_WINDOWS_EXE", exe)
                .args([
                    "spawn",
                    "worker",
                    "--kind",
                    kind,
                    "--machine",
                    "remote",
                    "--cwd",
                    cwd,
                    "--tier",
                    "balanced",
                    "--why",
                    "Windows native validation",
                    "--headless",
                    "--prompt",
                    "native task",
                    "--env",
                    "SPECIAL=a b $literal Grüße",
                    "--",
                    "--model",
                    "coordinator-choice",
                ])
                .output()
                .unwrap(),
        );
        let calls = f.calls();
        let run = calls.iter().find(|v| v[0] == "run").unwrap();
        let p = &run[1];
        assert_eq!(p["argv"][0], exe);
        assert_eq!(p["cwd"], cwd);
        assert_eq!(p["env"]["SPECIAL"], "a b $literal Grüße");
        assert_eq!(p["labels"]["vega.kind"], kind);
        assert_eq!(p["labels"]["vega.tier"], "balanced");
        assert_eq!(p["labels"]["vega.model"], "coordinator-choice");
        assert_eq!(p["labels"]["vega.mode"], "headless");
        assert_eq!(p["labels"]["vega.tier-why"], "Windows native validation");
        assert!(p["labels"].get("herdr.space").is_none());
        assert!(p["argv"]
            .as_array()
            .unwrap()
            .last()
            .unwrap()
            .as_str()
            .unwrap()
            .contains("vega post done"));
        let exec = calls
            .iter()
            .find(|v| v.as_array().unwrap().iter().any(|x| x == "record-spawn"))
            .unwrap();
        let payload = exec.as_array().unwrap().last().unwrap().as_str().unwrap();
        let request: Value = serde_json::from_slice(
            &base64::engine::general_purpose::STANDARD
                .decode(payload)
                .unwrap(),
        )
        .unwrap();
        let record = &request["record"];
        assert_eq!(record["cwd"], cwd);
        assert_eq!(record["argv"][0], exe);
        assert_eq!(
            record["parent"],
            serde_json::json!({"pane":"t7","host":"test"})
        );
        assert_eq!(record["model"], "coordinator-choice");
        assert_eq!(record["tier_why"], "Windows native validation");
        assert!(record["started_ms"].as_u64().unwrap() > 0);
        assert!(!record["env"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v.as_str().unwrap().starts_with("SPECIAL=")));
        assert!(!f.root().join("renice-calls").exists());
    }
}

#[test]
fn windows_remote_refuses_worktrees_and_bad_executable_before_launch() {
    for (exe, worktree) in [
        (r"C:\bin\codex.exe", true),
        ("codex.exe", false),
        (r"C:\bin\codex.cmd", false),
    ] {
        let f = Fixture::new();
        let mut c = f.cmd();
        c.env("TEST_MACHINES", REMOTE_MACHINES)
            .env("TEST_WINDOWS_EXE", exe)
            .args([
                "spawn",
                "worker",
                "--kind",
                "codex",
                "--machine",
                "remote",
                "--cwd",
                r"G:\repo",
            ]);
        if worktree {
            c.args(["--worktree", "branch"]);
        }
        let out = c.args(["--", "-m", "chosen"]).output().unwrap();
        assert!(!out.status.success());
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(
            text.contains(if worktree {
                "Windows targets do not support --worktree"
            } else {
                "invalid Windows preparation"
            }),
            "{text}"
        );
        assert!(!f.calls().iter().any(|v| v[0] == "run"));
        assert!(!f.root().join("app-calls").exists());
    }
}

#[test]
fn remote_headed_placement_uses_target_ids_and_background_tabs() {
    for window in ["local", "proteus", "remote"] {
        for reuse in [false, true] {
            for windows in [false, true] {
                let f = Fixture::new();
                let cwd = if windows {
                    r"C:\src\repo"
                } else {
                    "/remote/repo"
                };
                let app_machine = if window == "remote" { "" } else { "remote" };
                let prefix = if app_machine.is_empty() {
                    ""
                } else {
                    "remote/"
                };
                let spaces = if reuse {
                    serde_json::json!([
                        {"id":"other/s1","machine":"other","folder":cwd},
                        {"id":format!("{prefix}s9"),"machine":app_machine,"folder":cwd,"tabs":[]}
                    ])
                } else {
                    serde_json::json!([])
                };
                fs::write(
                    f.root().join("app-ls.json"),
                    serde_json::json!({"spaces":spaces}).to_string(),
                )
                .unwrap();
                let mut c = f.cmd();
                c.env("TEST_MACHINES", r#"{"machines":[{"name":"remote","host":"remote","id":"id","version":"0.1.19","state":"connected","target":"user@remote","via":false},{"name":"proteus","host":"proteus","id":"id2","version":"0.1.19","state":"connected","target":"user@proteus","via":false}]}"#);
                if window != "local" {
                    // Local CLI absent; the same executable is available on the window host.
                    fs::write(f.root().join("app-unavailable"), "structured").unwrap();
                    c.env("TEST_APP_HOST", window);
                }
                if windows {
                    c.env("TEST_WINDOWS_EXE", r"C:\bin\codex.exe");
                }
                let out = success(
                    c.args([
                        "spawn",
                        "worker",
                        "--kind",
                        "codex",
                        "--machine",
                        "remote",
                        "--cwd",
                        cwd,
                        "--",
                        "-m",
                        "chosen",
                    ])
                    .output()
                    .unwrap(),
                );
                assert!(
                    !out.contains("remains unplaced"),
                    "{window} {reuse} {windows}: {out}"
                );
                let calls = f.calls();
                let run = &calls.iter().find(|v| v[0] == "run").unwrap()[1];
                assert_eq!(
                    run["labels"]["herdr.space"],
                    if reuse { "s9" } else { "s2" }
                );
                assert_eq!(run["labels"]["herdr.tab"], "tb2");
                assert_eq!(run["keep"], true);
                assert_eq!(run["caller"], "t7");
                assert!(run.get("parent").is_none());
                assert_eq!(run["no_parent"], false);
                let stored: Value =
                    serde_json::from_slice(&fs::read(f.root().join("terminals.json")).unwrap())
                        .unwrap();
                let child = vega_herdr::mux::hc::terminal(&stored["remote/t8"]).unwrap();
                assert_eq!(child.parent.unwrap().address(), "t7");
                assert_eq!(run["cwd"], cwd);
                assert!(
                    calls.iter().any(|v| v[0] == "kill" && v[1] == "remote/t0"),
                    "{calls:?}"
                );
                assert!(calls.iter().any(|v| v[0] == "rm" && v[1] == "remote/t0"));
                let app = fs::read_to_string(f.root().join("app-calls")).unwrap();
                assert!(app.contains(if reuse { "tab.new" } else { "space.new" }));
                assert!(app.contains("\"focus\":false"));
                if window != "local" {
                    assert!(calls.iter().any(|v| v[0] == "exec"
                        && v[2] == window
                        && v.as_array().unwrap().iter().any(|a| a == "herdr-app")));
                }
            }
        }
    }
}

#[test]
fn remote_headless_is_placed_like_headed() {
    let f = Fixture::new();
    fs::write(f.root().join("app-ls.json"), r#"{"spaces":[]}"#).unwrap();
    success(f.cmd().env("TEST_MACHINES", r#"{"machines":[{"name":"remote","host":"remote","id":"id","version":"0.1.19","state":"connected","target":"user@remote","via":false}]}"#)
        .args(["spawn","worker","--kind","codex","--machine","remote","--cwd","/remote/repo","--headless","--","-m","chosen"]).output().unwrap());
    let calls = f.calls();
    let run = &calls.iter().find(|v| v[0] == "run").unwrap()[1];
    // The mode only decides who answers questions: a headless child gets a tab and is kept.
    assert!(run["labels"].get("herdr.space").is_some(), "{run}");
    assert_eq!(run["keep"], true);
}

#[test]
fn failed_remote_launch_closes_only_its_placement_shell() {
    for reuse in [false, true] {
        let f = Fixture::new();
        let spaces = if reuse {
            serde_json::json!([{"id":"remote/s9","machine":"remote","folder":"/remote/repo","tabs":[]}])
        } else {
            serde_json::json!([])
        };
        fs::write(
            f.root().join("app-ls.json"),
            serde_json::json!({"spaces":spaces}).to_string(),
        )
        .unwrap();
        let out = remote_spawn_command(&f)
            .env("TEST_RUN_FAIL", "1")
            .args(["--", "-m", "chosen"])
            .output()
            .unwrap();
        assert!(!out.status.success());
        assert!(!String::from_utf8_lossy(&out.stdout).contains("spawned:"));
        let mutations: Vec<_> = f
            .calls()
            .into_iter()
            .filter(|v| v[0] == "kill" || v[0] == "rm")
            .collect();
        assert_eq!(
            mutations,
            vec![
                serde_json::json!(["kill", "remote/t0"]),
                serde_json::json!(["rm", "remote/t0"]),
            ]
        );
        let terminals: Value =
            serde_json::from_slice(&fs::read(f.root().join("terminals.json")).unwrap()).unwrap();
        assert!(terminals.as_object().unwrap().is_empty());
    }
}

#[test]
fn remote_placement_failure_and_unconfirmed_adoption_are_safe() {
    for failure in ["mutation", "wrong-namespace", "adoption"] {
        let f = Fixture::new();
        fs::write(f.root().join("app-ls.json"), r#"{"spaces":[]}"#).unwrap();
        fs::write(f.root().join("app-failure"), failure).unwrap();
        let mut c = f.cmd();
        if failure == "adoption" {
            c.env("TEST_NO_ADOPTION", "1");
        }
        let o=c.env("TEST_MACHINES", r#"{"machines":[{"name":"remote","host":"remote","id":"id","version":"0.1.19","state":"connected","target":"user@remote","via":false}]}"#)
            .args(["spawn","worker","--kind","codex","--machine","remote","--cwd","/remote/repo","--","-m","chosen"]).output().unwrap();
        let stderr = String::from_utf8_lossy(&o.stderr).into_owned();
        let out = success(o);
        let calls = f.calls();
        let run = &calls.iter().find(|v| v[0] == "run").unwrap()[1];
        assert!(!calls.iter().any(|v| v[0] == "kill" || v[0] == "rm"));
        if failure == "adoption" {
            assert_eq!(run["labels"]["herdr.space"], "s2");
            assert!(
                stderr.contains("placement shell remote/t0 retained"),
                "{stderr}"
            );
        } else {
            assert!(run["labels"].get("herdr.space").is_none());
            assert!(out.contains("child remains unplaced"));
            // A mutation failure must not be retried at another window.
            assert!(!calls
                .iter()
                .any(|v| v[0] == "exec" && v.as_array().unwrap().iter().any(|a| a == "herdr-app")));
        }
    }
}
#[test]
fn spawn_and_reopen_run_the_agent_through_the_toolbox_launcher() {
    let f = Fixture::new();
    let dir = f.root().join(".local/bin");
    fs::create_dir_all(&dir).unwrap();
    let launcher = dir.join("hc-toolbox-shell");
    fs::write(&launcher, "#!/bin/sh\nexit 0\n").unwrap();
    fs::set_permissions(&launcher, fs::Permissions::from_mode(0o755)).unwrap();
    f.spawn();
    f.run(&["send", "hc:t8", "hello", "--now"]);
    success(
        f.cmd()
            .env("HC_TERMINAL_ID", "t8")
            .env("CODEX_THREAD_ID", "session-8")
            .args(["show", "t8"])
            .output()
            .unwrap(),
    );
    f.run(&["close", "worker"]);
    f.run(&["close", "hc:t8"]);
    f.run(&["reopen", "worker"]);
    let calls = f.calls();
    let runs: Vec<_> = calls.iter().filter(|v| v[0] == "run").collect();
    assert_eq!(runs.len(), 2);
    for (n, run) in runs.into_iter().enumerate() {
        let a = run[1]["argv"].as_array().unwrap();
        assert_eq!(a[0], launcher.to_str().unwrap());
        assert_eq!(a[1], "env");
        let agent = a.iter().position(|v| v == "codex").unwrap();
        // A reopen starts without the original --env.
        assert_eq!(
            a[2..agent].iter().any(|v| v == "SPECIAL=a b $literal"),
            n == 0
        );
    }
}

#[test]
fn stale_tui_records_and_pane_ids_are_never_acted_on() {
    let f = Fixture::new();
    let record = vega_herdr::state::SpawnRecord {
        backend: "herdr".into(),
        pane: "w1:p2".into(),
        name: "old".into(),
        kind: "codex".into(),
        cwd: f.root().display().to_string(),
        mode: "headed".into(),
        session: Some("old-session".into()),
        ..Default::default()
    };
    let spawns = f.root().join("state/vega/spawns");
    fs::create_dir_all(&spawns).unwrap();
    fs::write(
        spawns.join("local_w1_p2"),
        serde_json::to_string(&record).unwrap(),
    )
    .unwrap();
    for target in ["old", "w1:p2"] {
        let out = f.cmd().args(["reopen", target]).output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(!out.status.success(), "{text}");
        assert!(text.contains("spawn_not_found"), "{text}");
    }
    // A TUI pane id or name resolves like any unknown hc target.
    let unknown = f.cmd().args(["show", "nosuch"]).output().unwrap();
    assert!(!unknown.status.success());
    let code = |o: &Output| {
        String::from_utf8_lossy(&o.stdout)
            .lines()
            .nth(1)
            .and_then(|l| l.trim().split(',').next().map(String::from))
            .unwrap()
    };
    for target in ["w1:p2", "herdr:w1:p2", "old"] {
        for verb in ["show", "dialog"] {
            let out = f.cmd().args([verb, target]).output().unwrap();
            assert!(!out.status.success(), "{verb} {target}");
            assert_eq!(code(&out), code(&unknown), "{verb} {target}");
        }
        // close settles an absent hc terminal; nothing is killed (checked below).
        f.cmd().args(["close", target]).output().unwrap();
    }
    let calls = fs::read_to_string(f.root().join("calls")).unwrap_or_default();
    assert!(
        !calls.lines().any(|l| {
            let c: Value = serde_json::from_str(l).unwrap();
            ["run", "kill", "rm", "send", "keys"].contains(&c[0].as_str().unwrap_or(""))
        }),
        "{calls}"
    );
}

#[test]
fn all_includes_plain_terminals_without_an_app() {
    let f = Fixture::new();
    fs::remove_file(f.root().join("bin/herdr-app")).unwrap();
    f.run(&["run", "--name", "console", "--cwd", "/tmp", "--", "sh"]);
    let normal = f.run(&[]);
    assert!(!normal.contains("console"), "{normal}");
    let all = f.run(&["--all"]);
    assert!(all.contains("console") && all.contains("t8"), "{all}");
    assert!(!f.root().join("app-calls").exists());
}

#[test]
fn absent_close_forgets_policy_records_but_keeps_reopen_receipt() {
    for target in ["hc:t8", "worker"] {
        let f = Fixture::new();
        fs::remove_file(f.root().join("bin/herdr-app")).unwrap();
        f.spawn();
        let state = f.root().join("state/vega");
        let mode = state.join("modes/local_hc-7438");
        assert!(mode.exists());
        fs::write(f.root().join("terminals.json"), "{}").unwrap();
        let out = f.run(&["close", target]);
        assert!(
            out.contains("already absent") && out.contains("receipt[1]"),
            "{out}"
        );
        assert!(
            out.contains("no agent session") && !out.contains("fallback:"),
            "{out}"
        );
        assert!(!mode.exists());
        assert!(!state.join("parents/local_hc-7438").exists());
        assert!(state.join("spawns/local_hc-7438").exists());
        assert!(!f.calls().iter().any(|c| c[0] == "kill" || c[0] == "rm"));
    }
}

#[test]
fn startup_dialog_reads_mux_screen_and_keeps_brief_without_an_app() {
    let f = Fixture::new();
    fs::remove_file(f.root().join("bin/herdr-app")).unwrap();
    let out = f
        .cmd()
        .env("TEST_UNDELIVERED", "1")
        .env("TEST_DIALOG", "trust")
        .args([
            "spawn",
            "worker",
            "--kind",
            "codex",
            "--prompt",
            "saved task",
            "--",
            "-m",
            "chosen",
        ])
        .output()
        .unwrap();
    assert!(!out.status.success());
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        text.contains("startup_dialog")
            && text.contains("trust")
            && text.contains("spawn --resume t8"),
        "{text}"
    );
    assert!(f.calls().iter().any(|c| c[0] == "read" && c[1] == "t8"));
    assert!(!f.calls().iter().any(|c| c[0] == "keys" || c[0] == "send"));
    assert!(f
        .root()
        .join("state/vega/undelivered/local_hc-7438")
        .exists());
    assert!(!f.root().join("app-calls").exists());
}

#[test]
fn prepare_authorizes_fresh_clone_only_under_host_policy_roots() {
    let f = Fixture::new();
    let origin = f.root().join("origin");
    let clone = f.root().join("src/clone");
    fs::create_dir_all(origin.join(".codex")).unwrap();
    fs::create_dir_all(clone.parent().unwrap()).unwrap();
    let git = |cwd: &Path, args: &[&str]| {
        success(
            Command::new("git")
                .current_dir(cwd)
                .args([
                    "-c",
                    "user.name=Test",
                    "-c",
                    "user.email=test@example.test",
                    "-c",
                    "commit.gpgsign=false",
                    "-c",
                    "core.hooksPath=/dev/null",
                ])
                .args(args)
                .output()
                .unwrap(),
        );
    };
    git(&origin, &["init", "-b", "main"]);
    fs::write(
        origin.join(".codex/hooks.json"),
        r#"{"hooks":{"Stop":[{"hooks":[{"type":"command","command":"echo fixture"}]}]}}"#,
    )
    .unwrap();
    git(&origin, &["add", ".codex/hooks.json"]);
    git(&origin, &["commit", "-m", "fixture"]);
    git(
        f.root(),
        &["clone", origin.to_str().unwrap(), clone.to_str().unwrap()],
    );
    fs::create_dir_all(f.root().join("config/vega")).unwrap();
    fs::write(
        f.root().join("config/vega/trust.toml"),
        "roots = ['~/src']\n",
    )
    .unwrap();

    for kind in ["claude", "codex"] {
        let outside: Value = serde_json::from_str(&f.run(&[
            "prepare",
            "--kind",
            kind,
            "--cwd",
            origin.to_str().unwrap(),
        ]))
        .unwrap();
        assert!(outside["trust"].is_null(), "{outside}");
        let inside: Value = serde_json::from_str(&f.run(&[
            "prepare",
            "--kind",
            kind,
            "--cwd",
            clone.to_str().unwrap(),
        ]))
        .unwrap();
        assert!(
            inside["trust"].as_str().unwrap().contains("authorized by"),
            "{inside}"
        );
    }
    let clone = clone.canonicalize().unwrap();
    let clone = clone.to_str().unwrap();
    let claude: Value =
        serde_json::from_slice(&fs::read(f.root().join(".claude.json")).unwrap()).unwrap();
    assert_eq!(claude["projects"][clone]["hasTrustDialogAccepted"], true);
    let config_file = f.root().join(".codex/config.toml");
    let config = fs::read_to_string(&config_file).unwrap();
    assert!(config.contains(&format!("[projects.{}]", serde_json::json!(clone))));
    assert!(config.contains("trust_level = \"trusted\""));
    let key = format!("{clone}/.codex/hooks.json:stop:0:0");
    assert!(config.contains(&format!("[hooks.state.{}]", serde_json::json!(key))));
    assert!(config.contains("trusted_hash = \"sha256:6679131a65994c5a503803af69661023f20b6929f62c2f86d65bb538d23a774b\""));
    let distrusted = config.replace("\"trusted\"", "\"untrusted\"");
    fs::write(&config_file, &distrusted).unwrap();
    let reply: Value =
        serde_json::from_str(&f.run(&["prepare", "--kind", "codex", "--cwd", clone])).unwrap();
    assert!(reply["trust"]
        .as_str()
        .unwrap()
        .contains("explicitly untrusted"));
    assert_eq!(fs::read_to_string(config_file).unwrap(), distrusted);
}

const BUILDER_ROUTE: &str = r#"{"machines":[{"name":"triton","id":"id","version":"0.1.23","state":"connected","host":"triton","target":"triton-builder","via":false}]}"#;
const BUILDER_REPO: &str = "/home/builder/src/vega";

fn builder_spawn(f: &Fixture, host: &str, cwd: &str) -> Command {
    let mut command = f.cmd();
    command.env("TEST_MACHINES", BUILDER_ROUTE).args([
        "spawn",
        "worker",
        "--kind",
        "codex",
        "--machine",
        host,
        "--cwd",
        cwd,
    ]);
    command
}

#[test]
fn triton_builder_checks_same_core_before_prepare_and_launch() {
    let f = Fixture::new();
    success(
        builder_spawn(&f, "triton", BUILDER_REPO)
            .env("SSH_AUTH_SOCK", "/caller/only")
            .args(["--", "-m", "chosen"])
            .output()
            .unwrap(),
    );
    let calls = f.calls();
    let mut steps = vec![];
    for call in &calls {
        if call[0] == "exec" {
            assert_eq!(call[2], "triton");
            match call[6].as_str().unwrap() {
                "/usr/bin/id" => steps.push("uid"),
                "vega-post" => steps.push("relay"),
                "vega-mux" if call[7] == "prepare" => {
                    assert!(call
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|a| a == "--require-builder"));
                    steps.push("prepare");
                }
                "vega-mux" if call[7] == "record-spawn" => steps.push("record"),
                _ => (),
            }
        } else if call[0] == "run" {
            assert_eq!(call[1]["on"], "triton");
            assert_eq!(call[1]["cwd"], BUILDER_REPO);
            assert_eq!(call[1]["argv"][0], "codex");
            assert!(!call.to_string().contains("/caller/only"));
            steps.push("run");
        }
    }
    assert_eq!(steps, ["uid", "relay", "prepare", "uid", "run", "record"]);
}

#[test]
fn triton_builder_rejects_stale_routes_and_overrides_before_prepare() {
    for (host, route, cwd, args) in [
        (
            "triton",
            BUILDER_ROUTE.replace("triton-builder", "mhild@triton"),
            BUILDER_REPO,
            vec![],
        ),
        (
            "triton",
            BUILDER_ROUTE.replace("false", "true"),
            BUILDER_REPO,
            vec![],
        ),
        (
            "triton",
            BUILDER_ROUTE.replace("false", r#"false,"session":"admin""#),
            BUILDER_REPO,
            vec![],
        ),
        (
            "old",
            BUILDER_ROUTE.replacen("triton", "old", 1),
            BUILDER_REPO,
            vec![],
        ),
        (
            "triton",
            BUILDER_ROUTE.into(),
            "/home/builder/src/../../mhild",
            vec![],
        ),
        (
            "triton",
            BUILDER_ROUTE.into(),
            BUILDER_REPO,
            vec!["--env", "HOME=/home/mhild"],
        ),
        (
            "triton",
            BUILDER_ROUTE.into(),
            BUILDER_REPO,
            vec!["--env", "SSH_AUTH_SOCK=/other"],
        ),
        (
            "triton",
            BUILDER_ROUTE.into(),
            BUILDER_REPO,
            vec![
                "--",
                "-m",
                "chosen",
                "-c",
                "shell_environment_policy.set.HOME='/other'",
            ],
        ),
    ] {
        let f = Fixture::new();
        let mut cmd = builder_spawn(&f, host, cwd);
        cmd.env("TEST_MACHINES", route).args(&args);
        if !args.contains(&"--") {
            cmd.args(["--", "-m", "chosen"]);
        }
        let out = cmd.output().unwrap();
        assert!(!out.status.success());
        assert!(
            String::from_utf8_lossy(&out.stdout).contains("builder"),
            "{out:?}"
        );
        assert!(!f.calls().iter().any(|v| v[0] == "exec" || v[0] == "run"));
    }
}

#[test]
fn triton_builder_probe_and_prepare_fail_closed() {
    for fault in [
        "admin",
        "partial",
        "exit",
        "timeout",
        "truncated",
        "relay",
        "changed",
        "rebound",
        "old",
        "outside",
    ] {
        let f = Fixture::new();
        let out = builder_spawn(&f, "triton", BUILDER_REPO)
            .env("TEST_BUILDER_FAULT", fault)
            .args(["--worktree", "branch", "--", "-m", "chosen"])
            .output()
            .unwrap();
        assert!(!out.status.success(), "{fault}");
        assert!(
            String::from_utf8_lossy(&out.stdout).contains("builder"),
            "{fault}: {out:?}"
        );
        let calls = f.calls();
        assert_eq!(
            calls.iter().any(|v| v[0] == "exec" && v[7] == "prepare"),
            matches!(fault, "changed" | "rebound" | "old" | "outside")
        );
        assert!(!calls.iter().any(|v| v[0] == "run"));
    }
}

#[test]
fn triton_builder_target_and_recovery_refuse_unverified_identity() {
    let f = Fixture::new();
    let out = f
        .cmd()
        .args([
            "prepare",
            "--require-builder",
            "--kind",
            "codex",
            "--cwd",
            BUILDER_REPO,
        ])
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("builder_required"),
        "{out:?}"
    );
    f.spawn();
    let out = f
        .cmd()
        .env("VEGA_POST_HOST", "triton")
        .args(["reopen", "t8"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("builder"),
        "{out:?}"
    );
    assert_eq!(f.calls().iter().filter(|v| v[0] == "run").count(), 1);
}

#[test]
fn triton_builder_kept_brief_rechecks_owner_before_send() {
    let f = Fixture::new();
    let result = builder_spawn(&f, "triton", BUILDER_REPO)
        .env("TEST_UNDELIVERED", "1")
        .args(["--prompt", "saved task", "--", "-m", "chosen"])
        .output()
        .unwrap();
    assert!(
        String::from_utf8_lossy(&result.stdout).contains("brief_not_delivered"),
        "{result:?}"
    );
    let failed = f
        .cmd()
        .env("TEST_MACHINES", BUILDER_ROUTE)
        .env("TEST_BUILDER_FAULT", "admin")
        .args(["spawn", "--resume", "triton/t8"])
        .output()
        .unwrap();
    assert!(!failed.status.success());
    assert!(
        String::from_utf8_lossy(&failed.stdout).contains("builder_required"),
        "{failed:?}"
    );
    assert!(!f.calls().iter().any(|v| v[0] == "send"));
    success(
        f.cmd()
            .env("TEST_MACHINES", BUILDER_ROUTE)
            .args(["spawn", "--resume", "triton/t8"])
            .output()
            .unwrap(),
    );
    assert_eq!(f.calls().iter().filter(|v| v[0] == "send").count(), 1);
}

#[test]
fn triton_builder_standalone_run_cannot_substitute_labels_for_preparation() {
    let f = Fixture::new();
    let out = f
        .cmd()
        .env("TEST_MACHINES", BUILDER_ROUTE)
        .args([
            "--machine",
            "triton",
            "run",
            "--name",
            "worker",
            "--meta",
            "vega.role=sentinel",
            "--",
            "codex",
        ])
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("builder_required"),
        "{out:?}"
    );
    assert!(!f.calls().iter().any(|v| v[0] == "run"));
}
