//! Scratch app socket and fake CLI: no live app window is used.
#![cfg(unix)]
use serde_json::Value;
use std::{
    env, fs,
    os::unix::{fs::PermissionsExt, net::UnixListener},
    process::Command,
};
use vega_herdr::{
    mux::{hc::Hc, Spawn, TerminalId},
    notes::Note,
    ui::{self, Place, Placed, Ui, UiKind},
};

#[test]
fn ui_detection_and_placement_keep_the_app_contract() {
    if let Ok(case) = env::var("VEGA_UI_TEST") {
        let ui = ui::current();
        let mut detached = Spawn {
            machine: Some("io".into()),
            ..Default::default()
        };
        assert!(matches!(
            ui::headless::Headless
                .place(&mut detached, &Place::Tab, &Hc)
                .unwrap(),
            Placed::Unplaced
        ));
        assert!(detached.meta.is_empty());
        if case == "headless" || case == "stale" {
            assert_eq!(
                ui.kind(),
                if case == "headless" {
                    UiKind::HerdrApp
                } else {
                    UiKind::Headless
                }
            );
            let mut spec = Spawn::default();
            assert!(matches!(
                ui.place(&mut spec, &Place::Tab, &Hc).unwrap(),
                Placed::Unplaced
            ));
            if case == "headless" {
                assert_eq!(spec.meta["herdr.space"], "sp1");
                let mut background = Spawn::default();
                ui.place(&mut background, &Place::Background, &Hc).unwrap();
                assert!(background.meta.is_empty());
                assert!(matches!(
                    ui.place(
                        &mut spec,
                        &Place::NewSpace {
                            name: "branch".into()
                        },
                        &Hc
                    )
                    .unwrap(),
                    Placed::Unplaced
                ));
                assert_eq!(spec.meta["herdr.space"], "sp1");
            } else {
                assert!(spec.meta.is_empty());
            }
            assert_eq!(
                ui.focus(&TerminalId::parse("t7").unwrap())
                    .unwrap_err()
                    .code,
                "app_unavailable"
            );
        } else {
            assert_eq!(ui.kind(), UiKind::HerdrApp);
            if case.starts_with("error_") {
                let f = ui::herdr_app::app(&["ls"]).unwrap_err();
                assert_eq!(
                    f.code,
                    if case == "error_bad" {
                        "app_bad_output"
                    } else if case == "error_failed" {
                        "app_failed"
                    } else {
                        "app_unavailable"
                    }
                );
                return;
            }
            let mut spec = Spawn {
                cwd: Some("/repo".into()),
                ..Default::default()
            };
            assert!(matches!(
                ui.place(&mut spec, &Place::Background, &Hc).unwrap(),
                Placed::Unplaced
            ));
            let placed = ui
                .place(
                    &mut spec,
                    &Place::NewSpace {
                        name: "branch".into(),
                    },
                    &Hc,
                )
                .unwrap();
            assert_eq!(spec.meta["herdr.space"], "sp2");
            let t =
                vega_herdr::mux::hc::terminal(&serde_json::json!({"address":"t7","state":"live"}))
                    .unwrap();
            ui.placed(&t, &placed).unwrap();
            ui.focus(&t.id).unwrap();
        }
        let note = Note {
            title: "title".into(),
            body: "body".into(),
            ..Default::default()
        };
        let f = ui.toast(&note).unwrap_err();
        let old = vega_herdr::notes::toast("title", "body").unwrap_err();
        assert_eq!(
            (f.code, f.message, f.hint),
            (old.code, old.message, old.hint)
        );
        return;
    }
    let d = tempfile::tempdir().unwrap();
    let app = d.path().join("herdr-app");
    fs::write(&app,r#"#!/usr/bin/python3
import json,sys,os
with open(os.environ['VEGA_UI_LOG'],'a') as f:f.write(json.dumps(sys.argv[1:])+'\n')
c=os.environ['VEGA_UI_TEST'];args=sys.argv[1:]
if c=='error_legacy': print('no Herdr window at /scratch',file=sys.stderr);sys.exit(1)
if c=='error_json': print(json.dumps({'error':{'code':'no_window'}}));sys.exit(1)
if c=='error_bad':print('not JSON');sys.exit(1)
if c=='error_failed':print(json.dumps({'error':{'code':'other'}}));sys.exit(1)
if args==['ls']:v={'spaces':[{'id':'sp1','active':True}]}
elif args[:2]==['do','space.new']:
 assert args==['do','space.new','--name','branch','--folder','/repo'];v={'space':'sp2','terminal':'t9'}
elif args[:2]==['do','space.select']:
 assert args==['do','space.select','--id','sp1'];v={}
elif args[:2]==['do','agent.focus']:
 assert args==['do','agent.focus','--terminal','t7'];v={}
else:raise Exception(args)
print(json.dumps(v))
"#).unwrap();
    fs::set_permissions(&app, fs::Permissions::from_mode(0o755)).unwrap();
    let hc = d.path().join("hc");
    fs::write(&hc,r#"#!/usr/bin/python3
import json,sys,os
r=json.loads(sys.stdin.readline())
with open(os.environ['VEGA_UI_LOG'],'a') as f:f.write(json.dumps(r)+'\n')
t={'address':'t9','labels':{},'state':'finished','argv':[],'cwd':'/repo','created_ms':0,'screen':'exact','cols':80,'rows':24}
if r['method']=='terminal.get':
 assert r['params']=={'terminal':'t7','caller':'t7'}
 t.update(address='t7',state='live',pid=int(os.environ['VEGA_UI_PARENT_PID']),labels={'herdr.space':'sp1'})
else:assert r['method'] in ['terminal.kill','terminal.rm'] and r['params']=={'terminal':'t9'}
print(json.dumps({'jsonrpc':'2.0','id':r['id'],'result':{'removed':'t9'} if r['method']=='terminal.rm' else t}))
"#).unwrap();
    fs::set_permissions(&hc, fs::Permissions::from_mode(0o755)).unwrap();
    for case in [
        "headless",
        "stale",
        "app",
        "error_legacy",
        "error_json",
        "error_bad",
        "error_failed",
    ] {
        let app_home = d.path().join(case);
        fs::create_dir(&app_home).unwrap();
        let socket = app_home.join("herdr-app.sock");
        let listener = if case == "headless" {
            None
        } else {
            let listener = UnixListener::bind(&socket).unwrap();
            if case == "stale" {
                drop(listener);
                None
            } else {
                Some(listener)
            }
        };
        let log = d.path().join(format!("{case}.log"));
        let out = Command::new(env::current_exe().unwrap())
            .args([
                "--exact",
                "ui_detection_and_placement_keep_the_app_contract",
                "--nocapture",
            ])
            .env_clear()
            .env("HOME", d.path())
            .env("XDG_CONFIG_HOME", d.path().join("config"))
            .env("XDG_STATE_HOME", d.path().join("state"))
            .env("HERDR_APP_HOME", app_home)
            .env("VEGA_UI_TEST", case)
            .env("VEGA_UI_LOG", &log)
            .env("HC_TERMINAL_ID", if case == "headless" { "t7" } else { "" })
            .env("VEGA_UI_PARENT_PID", std::process::id().to_string())
            .env("PATH", format!("{}:/usr/bin:/bin", d.path().display()))
            .output()
            .unwrap();
        drop(listener);
        assert!(
            out.status.success(),
            "{case}: {}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        if case == "stale" {
            assert!(!log.exists());
        }
        if case == "headless" {
            let calls: Vec<Value> = fs::read_to_string(&log)
                .unwrap()
                .lines()
                .map(|l| serde_json::from_str(l).unwrap())
                .collect();
            assert!(calls.len() >= 4);
            assert!(calls.iter().all(|c| c["method"] == "terminal.get"));
            assert!(String::from_utf8_lossy(&out.stdout)
                .contains("placement: no local herdr-app; started as a tab in the caller's space"));
        }
        if case == "app" {
            let calls: Vec<Value> = fs::read_to_string(log)
                .unwrap()
                .lines()
                .map(|l| serde_json::from_str(l).unwrap())
                .collect();
            assert_eq!(calls.len(), 6); // ls, new, reselect, kill, remove, focus
            assert_eq!(calls[3]["method"], "terminal.kill");
            assert_eq!(calls[4]["method"], "terminal.rm");
        }
    }
}

#[test]
fn remote_ui_can_place_from_a_headless_host_in_the_target_namespace() {
    if env::var_os("VEGA_REMOTE_UI_TEST").is_some() {
        assert_eq!(ui::current().kind(), UiKind::Headless);
        let ui = ui::detect(Some("io"));
        assert_eq!(ui.kind(), UiKind::HerdrApp);
        let mut spec = Spawn {
            machine: Some("io".into()),
            cwd: Some("/repo".into()),
            name: Some("worker".into()),
            ..Default::default()
        };
        let placed = ui.place(&mut spec, &Place::Tab, &Hc).unwrap();
        assert_eq!(spec.meta["herdr.space"], "s9");
        assert_eq!(spec.meta["herdr.tab"], "tab4");
        assert!(spec.keep);
        let t =
            vega_herdr::mux::hc::terminal(&serde_json::json!({"address":"io/t7","state":"live"}))
                .unwrap();
        ui.placed(&t, &placed).unwrap();
        return;
    }
    let d = tempfile::tempdir().unwrap();
    fs::write(
        d.path().join("herdr-app"),
        "#!/bin/sh\necho 'no Herdr window at /scratch' >&2\nexit 1\n",
    )
    .unwrap();
    fs::set_permissions(
        d.path().join("herdr-app"),
        fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    let hc = d.path().join("hc");
    fs::write(&hc,r#"#!/usr/bin/python3
import json,sys,base64,os
r=json.loads(sys.stdin.readline());m=r['method'];p=r['params']
with open(os.environ['VEGA_UI_LOG'],'a') as f:f.write(json.dumps(r)+'\n')
if m=='machine.list':
 v={'machines':[{'name':'viewer','target':'viewer','host':'viewer','state':'connected','id':'core1','version':'0.1.19'}]}
elif m=='machine.exec':
 assert p['on']=='viewer' and p['argv'][0]=='herdr-app'
 if p['argv'][1:]==['ls']:
  app={'spaces':[{'id':'io/s9','machine':'io','folder':'/repo','tabs':[{'id':'io/tab4','terminals':[{'terminal':'io/t7'}]}]}]}
 else:
  assert p['argv'][1:3]==['do','tab.new']
  assert json.loads(p['argv'][3])=={'space':'io/s9','name':'worker','folder':'/repo','focus':False}
  app={'space':'io/s9','tab':'io/tab4','terminal':'io/t8'}
 v={'code':0,'stdout':base64.b64encode(json.dumps(app).encode()).decode(),'stderr':'','ms':1,'truncated':False,'timed_out':False}
elif m=='terminal.kill':
 assert p['terminal']=='io/t8'
 v={'address':'io/t8','labels':{},'state':'finished','argv':[],'cwd':'/repo','created_ms':0,'screen':'exact','cols':80,'rows':24}
elif m=='terminal.rm':
 assert p['terminal']=='io/t8';v={'removed':'io/t8'}
else:raise Exception(m)
print(json.dumps({'jsonrpc':'2.0','id':r['id'],'result':v}))
"#).unwrap();
    fs::set_permissions(&hc, fs::Permissions::from_mode(0o755)).unwrap();
    let log = d.path().join("requests");
    let out = Command::new(env::current_exe().unwrap())
        .args([
            "--exact",
            "remote_ui_can_place_from_a_headless_host_in_the_target_namespace",
            "--nocapture",
        ])
        .env_clear()
        .env("HOME", d.path())
        .env("XDG_CONFIG_HOME", d.path().join("config"))
        .env("XDG_STATE_HOME", d.path().join("state"))
        .env("HERDR_APP_HOME", d.path().join("app"))
        .env("VEGA_REMOTE_UI_TEST", "1")
        .env("VEGA_UI_LOG", &log)
        .env("PATH", format!("{}:/usr/bin:/bin", d.path().display()))
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let calls: Vec<Value> = fs::read_to_string(log)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(calls.len(), 8);
    assert_eq!(calls[6]["method"], "terminal.kill");
    assert_eq!(calls[7]["method"], "terminal.rm");
}
