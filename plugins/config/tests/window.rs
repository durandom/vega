#![cfg(unix)]
//! Full CLI exercise, with every hc/app call handled by fakes in a private HOME.
use std::{fs, os::unix::fs::PermissionsExt, process::Command};

#[test]
fn apply_and_open_twice_only_starts_three_terminals_in_the_profile_home() {
    let d = tempfile::tempdir().unwrap();
    let config = d.path().join("config");
    // Settings edits the checkout profile; keep this fake HOME on the shared fixture.
    let profiles = config.join("vega/config/herdr-app/profiles");
    fs::create_dir_all(&profiles).unwrap();
    fs::write(
        profiles.join("status.toml"),
        include_str!("../src/testdata/status-profile.toml"),
    )
    .unwrap();
    let bin = d.path().join("bin");
    fs::create_dir_all(&bin).unwrap();
    // inline-md: allow (executable test fixture, not guide/help)
    let fake = r#"#!/usr/bin/python3
import json, os, pathlib, sys
root = pathlib.Path(os.environ['HOME'])
a = sys.argv[1:]
with (root/'calls').open('a') as f: f.write(json.dumps([pathlib.Path(sys.argv[0]).name, a, os.environ.get('HERDR_APP_HOME')])+'\n')
state = root/'terminals.json'
terms = json.loads(state.read_text()) if state.exists() else []
if pathlib.Path(sys.argv[0]).name == 'hc':
    assert a == ['connect']
    req = json.loads(sys.stdin.readline())
    method, p = req['method'], req['params']
    if method == 'terminal.list':
        result = {'terminals':terms,'hidden_finished':0}
    elif method == 'machine.list':
        result = {'machines':[dict(name=h, target=h, host=h, id='core-'+h, version='0.1.23', state='connected')
                              for h in ('proteus','ganymede','io')]}
    elif method == 'machine.exec':
        assert p['on'] == 'io' and p['timeout'] == 10
        assert p['argv'] == ['sh','-lc','command -v -- "$1" >/dev/null','vega-window','btop']
        result = dict(code=1, stdout='', stderr='', elapsed_ms=0)
    else:
        assert method == 'terminal.run' and p['no_parent'] and not p['wait']
        t = dict(address=(p.get('on') or 'local')+'/t'+str(len(terms)+1), labels=p['labels'], argv=p['argv'], cwd='/', state='live', created_ms=0, screen='exact', cols=80, rows=24)
        terms.append(t); state.write_text(json.dumps(terms)); result = t
    print(json.dumps({'jsonrpc':'2.0','id':req['id'],'result':result}))
else:
    if a and a[0] == 'check':
        assert pathlib.Path(a[1], 'main.js').is_file()
        sys.exit(0)
    app_home = pathlib.Path(os.environ['HERDR_APP_HOME'])
    assert app_home == root/'config/herdr-app-status'
    if a: assert a == ['do','layout.switch','--name','vega-window'] or a == ['status'] or a == ['do','vega-window-tabs.toggle-window']
    print(json.dumps({'layout':'vega-window','errors':[]}))
"#;
    for name in ["hc", "herdr-app"] {
        let p = bin.join(name);
        fs::write(&p, fake).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let command = |exe: &str, args: &[&str]| {
        let out = Command::new(exe)
            .args(args)
            .env("VEGA_TEST_NATIVE_HOST", "fixture")
            .env("VEGA_POST_HOST", "fixture")
            .env("HOME", d.path())
            .env("XDG_CONFIG_HOME", &config)
            .env("XDG_STATE_HOME", d.path().join("state"))
            .env("HERDR_APP_HOME", d.path().join("must-not-touch"))
            .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
            .env_remove("VEGA_CONFIG_PHASE")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    };
    let skipped = command(
        env!("CARGO_BIN_EXE_vega-config"),
        &["apply", "herdr-app.profiles"],
    );
    assert!(skipped.contains("skipped"));
    assert!(
        !d.path().join("calls").exists(),
        "skip must not invoke the app"
    );
    assert!(!config.join("herdr-app-status").exists());
    fs::create_dir_all(config.join("herdr-app")).unwrap();
    command(
        env!("CARGO_BIN_EXE_vega-config"),
        &["apply", "herdr-app.profiles"],
    );
    let calls = fs::read_to_string(d.path().join("calls")).unwrap();
    for line in calls.lines() {
        let call: serde_json::Value = serde_json::from_str(line).unwrap();
        assert_eq!(call[0], "herdr-app");
        assert_eq!(call[1][0], "check", "apply must only validate staged mods");
    }
    let first = command(env!("CARGO_BIN_EXE_vega-window"), &["status"]);
    assert!(first.contains("started: 3"));
    assert!(first.contains("skipped: 1"));
    assert!(first.contains("skipping io-btop"));
    let layout_path = config.join("herdr-app-status/layouts/vega-window.json");
    let first_layout = fs::read(&layout_path).unwrap();
    let second = command(env!("CARGO_BIN_EXE_vega-window"), &["status"]);
    assert_eq!(fs::read(&layout_path).unwrap(), first_layout);
    assert!(second.contains("started: 0"));
    assert!(second.contains("reused: 3"));
    let before_toggle = fs::read(d.path().join("terminals.json")).unwrap();
    let toggle = command(env!("CARGO_BIN_EXE_vega-window"), &["toggle", "status"]);
    assert!(toggle.contains("toggle requested"));
    assert_eq!(
        fs::read(d.path().join("terminals.json")).unwrap(),
        before_toggle
    );

    let generated: serde_json::Value = serde_json::from_slice(&first_layout).unwrap();
    assert_eq!(
        generated["children"][0]["content"]["props"]["order"],
        serde_json::json!(["proteus", "ganymede", "io", "tokens"])
    );
    assert_eq!(
        generated["children"][1]["children"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    assert!(!d.path().join("must-not-touch").exists());
    let terms: serde_json::Value =
        serde_json::from_slice(&fs::read(d.path().join("terminals.json")).unwrap()).unwrap();
    assert_eq!(terms.as_array().unwrap().len(), 3);
    assert_eq!(terms[2]["argv"], serde_json::json!(["token-burn", "tui"]));
    let exe = env!("CARGO_BIN_EXE_vega-window");
    let clean: serde_json::Value =
        serde_json::from_str(&command(exe, &["show", "status"])).unwrap();
    assert_eq!(clean["diff"], "");
    command(exe, &["move", "status", "proteus", "4"]);
    command(exe, &["status"]);
    let reordered: serde_json::Value =
        serde_json::from_slice(&fs::read(&layout_path).unwrap()).unwrap();
    assert_eq!(
        reordered["children"][1]["children"][2]["id"], "proteus",
        "drop onto last visible group survives reopen despite missing optional io"
    );
    command(exe, &["move", "status", "proteus", "1"]);
    let calls_before = fs::read_to_string(d.path().join("calls")).unwrap();
    command(exe, &["add", "status", "--machine", "local"]);
    let added: serde_json::Value =
        serde_json::from_str(&command(exe, &["show", "status"])).unwrap();
    let id = added["overlay"]["added"][0]["name"].as_str().unwrap();
    command(exe, &["rename", "status", id, "My shell"]);
    command(exe, &["move", "status", id, "1"]);
    command(exe, &["close", "status", "proteus"]);
    let show: serde_json::Value = serde_json::from_str(&command(exe, &["show", "status"])).unwrap();
    assert_eq!(show["profile"]["tab"][0]["title"], "My shell");
    assert_eq!(show["profile"]["tab"][0]["name"], id);
    let diff = show["diff"].as_str().unwrap();
    assert!(diff.starts_with("--- repo profile (applied)\n+++ effective profile\n@@"));
    assert!(diff.contains("+title = \"My shell\""));
    assert!(diff.contains("-name = \"proteus\""));
    let calls_after = fs::read_to_string(d.path().join("calls")).unwrap();
    assert!(
        !calls_after[calls_before.len()..].contains("herdr-app"),
        "edits must not launch/raise app"
    );
    let reopen = command(exe, &["status"]);
    assert!(reopen.contains("started: 0"));
    assert!(reopen.contains("reused: 3"));
    let repo = d.path().join("repo");
    fs::create_dir_all(repo.join("config/herdr-app/profiles")).unwrap();
    fs::write(repo.join(".git"), "gitdir: fake").unwrap();
    fs::copy(
        config.join("herdr-app-status/profile.toml"),
        repo.join("config/herdr-app/profiles/status.toml"),
    )
    .unwrap();
    command(
        exe,
        &["promote", "status", "--repo", repo.to_str().unwrap()],
    );
    let promoted = fs::read_to_string(repo.join("config/herdr-app/profiles/status.toml")).unwrap();
    assert!(promoted.contains("My shell"));
    for id in [id, "ganymede", "io", "tokens"] {
        command(exe, &["close", "status", id]);
    }
    command(exe, &["status"]);
    let layout: serde_json::Value =
        serde_json::from_slice(&fs::read(&layout_path).unwrap()).unwrap();
    assert_eq!(layout["children"][1]["children"], serde_json::json!([]));
    command(exe, &["reset", "status"]);
    let reset: serde_json::Value =
        serde_json::from_str(&command(exe, &["show", "status"])).unwrap();
    assert_eq!(reset["diff"], "");
    assert!(command(exe, &["status"]).contains("reused: 3"));
    let terms: serde_json::Value =
        serde_json::from_slice(&fs::read(d.path().join("terminals.json")).unwrap()).unwrap();
    assert_eq!(
        terms.as_array().unwrap().len(),
        4,
        "close/reset never kill terminals"
    );
    assert_eq!(
        terms[3]["argv"],
        serde_json::json!([]),
        "machine chooses its own shell"
    );
}
