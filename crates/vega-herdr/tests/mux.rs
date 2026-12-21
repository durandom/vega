//! The fake hc binary remains the wire contract; no test contacts a live core.
#![cfg(unix)]
use serde_json::{json, Value};
use std::{env, fs, os::unix::fs::PermissionsExt, process::Command, time::Duration};
use vega_herdr::mux::{self, *};
#[path = "mux/rex_contract.rs"]
mod rex_contract;

#[test]
fn cli_targets_keep_hc_prose_parsing_without_relaxing_stored_identity() {
    let hc = TerminalId::parse("hc:io/t7").unwrap();
    for target in ["io/t7.", "`io/t7`", "(`hc:io/t7`).", "ask `io/t7`."] {
        assert_eq!(TerminalId::parse_target(target), Some(hc.clone()));
        assert!(TerminalId::parse(target).is_none());
    }
    let rex = "rex:block:12345678-1234-1234-1234-123456789abc";
    assert_eq!(TerminalId::parse_target(rex), TerminalId::parse(rex));
    for target in [format!("`{rex}`"), format!("{rex}."), "worker".into()] {
        assert!(TerminalId::parse_target(&target).is_none());
    }
}

fn assert_lookup(mux: &dyn Mux, id: &TerminalId) {
    assert_eq!(mux.get(id).unwrap().id, *id);
    assert_eq!(mux.get_within(id, Duration::from_secs(2)).unwrap().id, *id);
}
fn assert_spawn(mux: &dyn Mux, spec: &Spawn, id: &TerminalId) {
    let t = mux.spawn(spec).unwrap();
    assert_eq!(t.id, *id);
    assert_eq!(
        t.first_message_sent,
        if mux.caps().native_parent {
            Some(false)
        } else {
            None
        }
    );
}
fn assert_input(mux: &dyn Mux, id: &TerminalId, screen: &str) {
    for guard in [Guard::None, Guard::IfIdle, Guard::Force] {
        let result = mux.send(id, "literal\n--text", guard);
        if guard == Guard::IfIdle && !mux.caps().atomic_idle_send {
            assert_eq!(result.unwrap_err().code, "rex_unsupported");
        } else {
            assert_eq!(
                result.unwrap(),
                if mux.caps().atomic_idle_send {
                    Sent {
                        started: Some(true),
                        status: None,
                        turn: 5,
                    }
                } else {
                    Sent {
                        started: None,
                        status: None,
                        turn: 0,
                    }
                }
            );
        }
    }
    mux.keys(id, &["enter", "ctrl+c"]).unwrap();
    assert_eq!(mux.read(id, Lines::Visible).unwrap(), screen);
    assert_eq!(mux.read(id, Lines::Last(25)).unwrap(), screen);
    mux.set_meta(
        id,
        &[("vega.group", Some("review")), ("vega.waiting", None)],
    )
    .unwrap();
}
fn assert_close(mux: &dyn Mux, id: &TerminalId) {
    mux.kill(id).unwrap();
    mux.remove(id).unwrap();
}

fn contract() {
    if let Ok(case) = env::var("VEGA_OWN_CASE") {
        let own = mux::hc::Hc.own().unwrap();
        if matches!(case.as_str(), "verified" | "foreground") {
            assert_eq!(own.unwrap(), TerminalId::parse("t7").unwrap());
        } else {
            assert!(own.is_none());
        }
        if case == "restricted" {
            assert_eq!(mux::current().unwrap().backend(), Backend::Rex);
        }
        return;
    }
    let mux: &dyn Mux = mux::current().unwrap();
    assert_eq!(mux.backend(), Backend::Hc);
    assert!(mux.caps().atomic_idle_send);
    assert_eq!(mux.caps().status, StatusCapability::Native);
    assert!(mux.own().unwrap().is_none());
    let machines = mux.machines().unwrap();
    assert_eq!(machines[0].name, "io");
    let ts = mux.list().unwrap();
    assert_eq!(ts.len(), 2);
    assert_eq!(ts[1].id.machine.as_deref(), Some("io"));
    let id = TerminalId::parse("hc:io/t7").unwrap();
    assert_lookup(mux, &id);
    let started = std::time::Instant::now();
    assert!(mux
        .get_within(
            &TerminalId::parse("t98").unwrap(),
            Duration::from_millis(100)
        )
        .unwrap_err()
        .is_timeout());
    assert!(started.elapsed() < Duration::from_secs(2));
    let mut kept = ts[0].clone();
    kept.keep = true;
    kept.foreground = Some(Program {
        name: "codex".into(),
        pid: Some(123),
        argv: vec!["codex".into(), "resume".into(), "explicit-session".into()],
    });
    vega_herdr::resume::record_terminals(&[kept.clone(), ts[1].clone()]);
    let record =
        vega_herdr::state::spawn_of_on(None, &kept.id.address(), &kept.name, "codex").unwrap();
    assert_eq!(record.session.as_deref(), Some("explicit-session"));
    assert!(
        vega_herdr::state::spawn_of_on(None, &ts[1].id.address(), &ts[1].name, "codex").is_none()
    );
    assert_eq!(mux.resolve("worker", Some("io")).unwrap().id, id);
    assert!(mux.resolve("hc:other/t7", Some("io")).is_err());
    assert!(mux.resolve("rex:abc", None).is_err());
    let mut spec = Spawn {
        argv: vec!["codex".into(), "literal $text; no shell".into()],
        env: [("SPECIAL".into(), "a b".into())].into(),
        cwd: Some("/repo".into()),
        name: Some("worker".into()),
        machine: Some("io".into()),
        meta: [("vega.role".into(), "sentinel".into())].into(),
        parent: TerminalId::parse("t2"),
        outlive_parent: true,
        keep: true,
        ..Default::default()
    };
    assert_spawn(mux, &spec, &id);
    spec.wait = true;
    // The fake checks the first-turn timeout on the wire. The unit test
    // spawn_transport_covers_the_first_turn checks the transport's longer
    // deadline directly, without sleeping past the old 30-second cap here.
    assert_eq!(mux.spawn(&spec).unwrap().id, id);
    assert_input(mux, &id, "screen\n");
    assert_close(mux, &id);
    let out = mux
        .exec(
            Some("io"),
            &Exec {
                argv: vec!["cat".into()],
                stdin: Some(vec![0, 255, 10]),
                timeout: Duration::from_secs(2),
            },
        )
        .unwrap();
    assert_eq!(out.stdout, [0, 255, 10]);
    assert_eq!(out.stderr, b"warning\n");
    assert_eq!(out.code, Some(7));
    assert!(out.truncated);
    assert!(!out.timed_out);
    let mut stream = mux.events().unwrap();
    let next = |s: &mut Box<dyn Events>| s.next(Duration::from_secs(2)).unwrap().unwrap();
    assert!(matches!(next(&mut stream), Event::Snapshot(ts) if ts.len() == 2));
    assert!(
        matches!(next(&mut stream), Event::Changed(t) if t.agent.as_ref().unwrap().status == Status::Working)
    );
    assert!(
        matches!(next(&mut stream), Event::Changed(t) if t.agent.as_ref().unwrap().status == Status::Done)
    );
    assert!(
        matches!(next(&mut stream), Event::Changed(t) if t.agent.as_ref().unwrap().turn == 6 && t.state == State::Live)
    );
    assert!(matches!(next(&mut stream), Event::Changed(t) if t.title == "new title"));
    assert!(matches!(next(&mut stream), Event::Changed(t) if t.meta["vega.group"] == "updated"));
    assert!(
        matches!(next(&mut stream), Event::Changed(t) if t.cwd == "/new-folder" && t.pids == [123,789])
    );
    assert!(
        matches!(next(&mut stream), Event::Changed(t) if t.state == State::Live && t.pids.is_empty() && t.foreground.is_none())
    );
    assert!(matches!(next(&mut stream), Event::Created(t) if t.id == id));
    assert!(
        matches!(next(&mut stream), Event::Finished(t) if t.state == State::Finished {exit_code:Some(3)})
    );
    assert!(matches!(next(&mut stream), Event::Removed(t) if t == id));
    assert!(matches!(next(&mut stream), Event::Missed));
    assert!(matches!(next(&mut stream), Event::Snapshot(ts) if ts.len() == 1));
    assert!(matches!(next(&mut stream), Event::Created(t) if t.id.id == "t8"));
    assert!(matches!(next(&mut stream), Event::Heartbeat));
    assert!(stream.next(Duration::from_millis(30)).unwrap().is_none());
    drop(stream);
    assert_eq!(
        mux.wait(&id, Until::Status(Status::Working), Duration::from_secs(2))
            .unwrap()
            .agent
            .unwrap()
            .status,
        Status::Working
    );
    assert_eq!(
        mux.wait(&id, Until::Exit, Duration::from_secs(2))
            .unwrap()
            .state,
        State::Finished { exit_code: Some(3) }
    );
    assert!(mux
        .wait(&id, Until::Status(Status::Error), Duration::from_secs(2))
        .unwrap_err()
        .is_not_found());
    assert!(mux
        .wait(
            &TerminalId::parse("t99").unwrap(),
            Until::Exit,
            Duration::from_millis(100)
        )
        .unwrap_err()
        .is_not_found());
}

fn hc_host_identity_contract() {
    let mux = mux::current().unwrap();
    // Equal labels on two owners remain distinct, full terminal identities.
    let local = mux.resolve("worker", None).unwrap();
    let remote = mux.resolve("worker", Some("io")).unwrap();
    assert_eq!(local.name, remote.name);
    assert_eq!(local.id.to_string(), "hc:t1");
    assert_eq!(remote.id.to_string(), "hc:io/t7");
    let ambiguous = mux.resolve("7", Some("io")).unwrap_err();
    assert_eq!(ambiguous.code, "hc_ambiguous");
    assert!(ambiguous.message.contains("io/t7") && ambiguous.message.contains("io/t17"));
    assert!(mux
        .resolve("worker", Some("offline"))
        .unwrap_err()
        .is_unavailable());
}

#[test]
fn mux_trait_uses_the_hc_rpc_contract() {
    if env::var_os("VEGA_MUX_CONTRACT").is_some() {
        contract();
        if env::var_os("VEGA_OWN_CASE").is_none() {
            hc_host_identity_contract();
        }
        return;
    }
    let d = tempfile::tempdir().unwrap();
    let fake = d.path().join("hc");
    fs::write(&fake, r#"#!/usr/bin/python3
import json,sys,os,time,base64
assert sys.argv[1:]==['connect']
r=json.loads(sys.stdin.readline()); m=r['method'];p=r['params']
with open(os.environ['VEGA_MUX_LOG'],'a') as f:f.write(json.dumps(r)+'\n')
t={'address':'io/t7','name':'worker','labels':{'vega.harness':'codex'},'state':'live','argv':['codex'],'cwd':'/repo','created_ms':0,'screen':'exact','cols':80,'rows':24,'status':{'app':'codex','state':'idle'},'turn':5,'pid':123}
def reply(v):print(json.dumps({'jsonrpc':'2.0','id':r['id'],'result':v}),flush=True)
def event(n,k,data={},terminal='io/t7'):print(json.dumps({'method':'event','params':{'seq':n,'terminal':terminal,'type':k,'data':data}}),flush=True)
if m=='events.subscribe':
 reply({'seq':10,'terminals':[dict(t,address='t1'),t]})
 event(10,'status',{'status':{'app':'codex','state':'blocked'}})
 event(11,'status',{'status':{'app':'codex','state':'working'}})
 # Shapes from hc v0.1.19 events.rs, viewers.rs, runtime.rs, foreground.rs.
 event(12,'status',{'status':{'app':'codex','state':'done'}})
 event(13,'turn',{'turn':6,'state':'done'})
 event(14,'title',{'title':'new title'})
 event(15,'labels',{'labels':{'vega.group':'updated'}})
 event(16,'foreground',{'pid':789,'name':'codex','argv':['codex'],'cwd':'/new-folder'})
 event(17,'lost',{'exit_code':None,'reason':'holder_lost','signal':None,'finished_ms':None})
 event(18,'restarted',t)
 event(19,'finished',{'exit_code':3})
 event(20,'removed')
 print(json.dumps({'method':'missed','params':{'seq':30,'terminals':[t]}}),flush=True)
 event(29,'status',{'status':{'app':'codex','state':'blocked'}})
 event(31,'created',dict(t,address='t8'),terminal='t8')
 print(json.dumps({'method':'heartbeat','params':{}}),flush=True)
 time.sleep(10);sys.exit()
elif m=='machine.list': reply({'machines':[{'name':'io','target':'user@io','host':'io','via':False,'state':'connected','id':'core1','version':'0.1.19'}]})
elif m=='terminal.list':reply({'hidden_finished':0,'machines':[],'terminals':[dict(t,address='t1'),t]})
elif m=='terminal.run':
 assert p['argv']==['codex','literal $text; no shell'] and p['env']=={'SPECIAL':'a b'}
 assert p['on']=='io' and p['cwd']=='/repo' and p['labels']=={'vega.role':'sentinel'}
 assert 'parent' not in p and p['caller']=='t2' and p['no_parent']==False and p['outlive_parent'] and p['keep']
 if p['wait']:
  assert p['timeout']==180
 else:assert 'timeout' not in p
 reply(dict(t,first_message={'sent':False}))
elif m=='terminal.get':
 if p['terminal'] in ('io/7','offline/worker'):
  ambiguous=p['terminal']=='io/7'
  print(json.dumps({'jsonrpc':'2.0','id':r['id'],'error':{'message':'ambiguous terminal: io/t7, io/t17; use a full address' if ambiguous else 'owner unavailable','data':{'kind':'ambiguous' if ambiguous else 'unavailable'}}}));sys.exit()
 if p['terminal']=='worker':reply(dict(t,address='t1'));sys.exit()
 if p['terminal']=='t98':time.sleep(5);sys.exit()
 if p['terminal']=='t99':
  print(json.dumps({'jsonrpc':'2.0','id':r['id'],'error':{'message':'no terminal t99','data':{'kind':'not_found'}}}));sys.exit()
 c=os.environ.get('VEGA_OWN_CASE')
 if c:
  assert p['terminal']=='t7' and p['caller']=='t7'
  t.update(address='t7',pid=int(os.environ['VEGA_OWN_PID']))
  if c=='foreground':t.update(pid=0,foreground={'pid':int(os.environ['VEGA_OWN_PID']),'name':'codex','argv':['codex'],'cwd':'/repo'})
  elif c=='stale':t['pid']=4294967295
  elif c=='wrong_address':t['address']='t8'
  elif c=='finished':t['state']='finished'
 else:assert p['terminal'] in ('io/t7','io/worker')
 reply(t)
elif m=='terminal.send':
 assert p['text']=='literal\n--text' and p['terminal']=='io/t7';reply({'started':True,'turn':5})
elif m=='terminal.keys':
 assert p['keys']==['enter','ctrl+c'];reply({'turn':5})
elif m=='terminal.read':
 assert p['lines'] in [0,25];reply({'text':'screen\n','complete':True,'how':'screen'})
elif m=='terminal.label':
 assert p['labels']=={'vega.group':'review','vega.waiting':''};reply(t)
elif m=='terminal.kill':reply(dict(t,state='finished'))
elif m=='terminal.rm':reply({'removed':'io/t7'})
elif m=='machine.exec':
 assert p['on']=='io' and p['argv']==['cat'] and p['input']=='AP8K' and p['timeout']==2
 reply({'code':7,'signal':None,'stdout':'AP8K','stderr':base64.b64encode(b'warning\n').decode(),'ms':8,'truncated':True,'timed_out':False})
else:raise Exception(m)
"#).unwrap();
    fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
    let log = d.path().join("requests");
    let out = Command::new(env::current_exe().unwrap())
        .args([
            "--exact",
            "mux_trait_uses_the_hc_rpc_contract",
            "--nocapture",
        ])
        .env_clear()
        .env("HOME", d.path())
        .env("XDG_CONFIG_HOME", d.path().join("config"))
        .env("XDG_STATE_HOME", d.path().join("state"))
        .env("VEGA_TEST_NATIVE_HOST", "fixture")
        .env("VEGA_POST_HOST", "fixture")
        .env("VEGA_MUX_CONTRACT", "1")
        .env("VEGA_MUX_LOG", &log)
        .env("PATH", format!("{}:/usr/bin:/bin", d.path().display()))
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let config = d.path().join("config/vega");
    fs::create_dir_all(&config).unwrap();
    fs::write(config.join("mux.toml"), "backend = \"hc\"\n").unwrap();
    let explicit_log = d.path().join("explicit-requests");
    let out = Command::new(env::current_exe().unwrap())
        .args([
            "--exact",
            "mux_trait_uses_the_hc_rpc_contract",
            "--nocapture",
        ])
        .env_clear()
        .env("HOME", d.path())
        .env("XDG_CONFIG_HOME", d.path().join("config"))
        .env("XDG_STATE_HOME", d.path().join("state"))
        .env("VEGA_TEST_NATIVE_HOST", "fixture")
        .env("VEGA_POST_HOST", "fixture")
        .env("VEGA_MUX_CONTRACT", "1")
        .env("VEGA_MUX_LOG", &explicit_log)
        .env("PATH", format!("{}:/usr/bin:/bin", d.path().display()))
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "explicit hc: {}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let sorted_requests = |path| {
        let text = fs::read_to_string(path).unwrap();
        text.lines()
            // The t98 deadline covers hc startup too: a slow fake can be killed
            // before it logs the request. Its timeout is asserted in contract().
            .filter(|line| {
                let request: Value = serde_json::from_str(line).unwrap();
                !(request["method"] == "terminal.get" && request["params"]["terminal"] == "t98")
            })
            .map(str::to_owned)
            .collect::<std::collections::BTreeSet<_>>()
    };
    assert_eq!(sorted_requests(&log), sorted_requests(&explicit_log));
    fs::remove_file(config.join("mux.toml")).unwrap();
    for case in [
        "verified",
        "foreground",
        "stale",
        "wrong_address",
        "finished",
        "restricted",
    ] {
        let out = Command::new(env::current_exe().unwrap())
            .args([
                "--exact",
                "mux_trait_uses_the_hc_rpc_contract",
                "--nocapture",
            ])
            .env_clear()
            .env("HOME", d.path())
            .env("XDG_CONFIG_HOME", d.path().join("config"))
            .env("XDG_STATE_HOME", d.path().join("state"))
            .env("VEGA_TEST_NATIVE_HOST", "fixture")
            .env("VEGA_POST_HOST", "fixture")
            .env("VEGA_MUX_CONTRACT", "1")
            .env("VEGA_MUX_LOG", &log)
            .env("VEGA_OWN_CASE", case)
            .env("VEGA_OWN_PID", std::process::id().to_string())
            .env("HC_TERMINAL_ID", "t7")
            .env("REX_BLOCK", "block:12345678-1234-1234-1234-123456789abc")
            .env("VEGA_MUX", if case == "restricted" { "rex" } else { "hc" })
            .env("PATH", format!("{}:/usr/bin:/bin", d.path().display()))
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{case}: {}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let requests: Vec<Value> = fs::read_to_string(log)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let sent: Vec<_> = requests
        .iter()
        .filter(|r| r["method"] == "terminal.send")
        .collect();
    assert_eq!(sent.len(), 3);
    assert_eq!(
        sent[0]["params"],
        json!({"terminal":"io/t7","text":"literal\n--text"})
    );
    assert_eq!(sent[1]["params"]["if"], "idle");
    assert_eq!(sent[2]["params"]["force"], true);
}
