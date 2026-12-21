//! hc adapter. Raw hc values are converted here, never by Mux consumers.
use super::*;
use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::{json, Value};

#[cfg(all(unix, feature = "attachment"))]
mod attach;
#[cfg(windows)]
mod core_status;
mod events;
mod identity;
#[cfg(windows)]
pub use core_status::core_status;

#[derive(Debug, Clone, Copy, Default)]
pub struct Hc;

fn bad(message: impl Into<String>) -> Failure {
    Failure::new("hc_bad_output", message, "check hc --version")
}

fn strings(v: &Value) -> Vec<String> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| s.as_str().map(String::from))
        .collect()
}
fn pid(v: &Value) -> Option<u32> {
    v.as_u64().and_then(|p| u32::try_from(p).ok())
}
fn status(v: &Value) -> Status {
    match v.as_str() {
        Some("idle") => Status::Idle,
        Some("working") => Status::Working,
        Some("done") => Status::Done,
        Some("blocked") => Status::Blocked,
        Some("error") => Status::Error,
        _ => Status::Unknown,
    }
}

/// The one conversion of hc's full RPC Terminal (list, get, run, and events).
/// Preserve all labels, including UI keys; policy remains above the adapter.
pub fn terminal(v: &Value) -> Result<Terminal, Failure> {
    let id = v["address"]
        .as_str()
        .and_then(TerminalId::parse)
        .filter(|id| id.backend == Backend::Hc)
        .ok_or_else(|| bad("terminal has no valid address"))?;
    let state = match v["state"].as_str() {
        Some("live") => State::Live,
        Some("finished") => State::Finished {
            exit_code: v["exit_code"].as_i64().and_then(|n| i32::try_from(n).ok()),
        },
        _ => return Err(bad("terminal has no valid state")),
    };
    let meta: BTreeMap<String, String> = v["labels"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.into())))
        .collect();
    let kind = v["status"]["app"]
        .as_str()
        .filter(|s| !s.is_empty())
        .or_else(|| {
            meta.get("vega.harness")
                .map(String::as_str)
                .filter(|s| !s.is_empty())
        })
        .or_else(|| {
            meta.get("vega.kind")
                .map(String::as_str)
                .filter(|s| !s.is_empty())
        });
    let agent = kind
        .or_else(|| v["status"].is_object().then_some(""))
        .map(|kind| Agent {
            kind: if kind == "claude-code" {
                "claude"
            } else {
                kind
            }
            .into(),
            status: status(&v["status"]["state"]),
            turn: v["turn"].as_u64().unwrap_or(0),
        });
    let root = pid(&v["pid"]);
    let foreground = v["foreground"].as_object().map(|_| Program {
        name: v["foreground"]["name"].as_str().unwrap_or("").into(),
        pid: pid(&v["foreground"]["pid"]),
        argv: strings(&v["foreground"]["argv"]),
    });
    let pids = [root, foreground.as_ref().and_then(|p| p.pid)]
        .into_iter()
        .flatten()
        .collect();
    let parent = v["parent"]
        .as_str()
        .filter(|s| !s.is_empty())
        // hc already addresses parent links relative to the connected core.
        // A remote child can have a local parent; borrowing the child's
        // machine here breaks that link in the inventory/sidebar.
        .map(|p| TerminalId::parse(p).ok_or_else(|| bad("terminal has no valid parent address")))
        .transpose()?;
    let launch_cwd = v["cwd"].as_str().unwrap_or("").to_string();
    Ok(Terminal {
        id,
        name: v["name"].as_str().unwrap_or("").into(),
        state,
        agent,
        argv: strings(&v["argv"]),
        cwd: v["foreground"]["cwd"]
            .as_str()
            .unwrap_or(&launch_cwd)
            .into(),
        launch_cwd,
        pids,
        parent,
        meta,
        title: v["title"].as_str().unwrap_or("").into(),
        template: v["template"].as_str().map(str::to_owned),
        status_ms: v["status_ms"].as_u64(),
        pid: root,
        foreground,
        first_message_sent: v["first_message"]["sent"].as_bool(),
        keep: v["keep"].as_bool().unwrap_or(false),
    })
}

/// Retired TUI records are stale; other unknown live rows make cleanup unsafe.
fn cleanup_terminals(v: &Value) -> Result<Vec<Terminal>, Failure> {
    v["terminals"]
        .as_array()
        .ok_or_else(|| bad("terminal.list has no terminals array"))?
        .iter()
        .filter(|t| {
            let original = t["address"].as_str().unwrap_or("");
            let address = original.strip_prefix("herdr:").unwrap_or(original);
            let id = address.rsplit_once('/').map_or(address, |(_, id)| id);
            let retired = crate::pane::is_legacy_pane_id(id)
                || id
                    .split_once(':')
                    .is_some_and(|(_, id)| crate::pane::is_legacy_pane_id(id));
            !retired && (t["state"] == "live" || crate::pane::is_address(original))
        })
        .map(terminal)
        .collect()
}

fn address(id: &TerminalId) -> Result<String, Failure> {
    if id.backend != Backend::Hc {
        return Err(Failure::new(
            "mux_mismatch",
            format!("hc cannot operate on {id}"),
            "use the target host's declared mux",
        ));
    }
    Ok(id.local_on(&crate::state::post_host()).address())
}

fn caller(p: &mut Value) {
    if let Ok(id) = std::env::var("HC_TERMINAL_ID") {
        if !id.is_empty() {
            p["caller"] = id.into();
        }
    }
}

fn call(method: &str, mut p: Value) -> Result<Value, Failure> {
    if matches!(
        method,
        "terminal.get"
            | "terminal.run"
            | "terminal.send"
            | "terminal.keys"
            | "terminal.read"
            | "terminal.kill"
            | "terminal.rm"
    ) {
        caller(&mut p);
    }
    crate::hc::rpc_with_timeout(
        method,
        p,
        crate::BOUNDED
            .load(std::sync::atomic::Ordering::Relaxed)
            .then_some(if method == "terminal.send" {
                Duration::from_secs(15)
            } else {
                crate::DAEMON_CALL_TIMEOUT
            }),
    )
}

// A failed --on lookup belongs to the calling core. An explicit parent
// instead has to be a local terminal on the destination. Both cases use
// hc's machine_unknown. Preserve its diagnostic if there are two labels.
fn run_error(f: Failure, target: Option<&str>, parent: Option<&str>) -> Failure {
    if f.code != "unknown_machine" {
        return f;
    }
    let here = crate::state::post_host();
    if let Some(parent) = parent.filter(|p| p.contains('/')) {
        let dest = target.unwrap_or(&here);
        let route = target
            .map(|label| format!("caller on {here} routes --on {label}, "))
            .unwrap_or_default();
        let hint = if target.is_some() {
            "check `hc machine ls` on the caller for --on, and use a local parent on the target or spawn from the parent terminal with --machine"
        } else {
            "use a local parent on this core or spawn from the parent terminal with --machine"
        };
        return Failure::new(
            "unknown_machine",
            format!(
                "{route}target core on {dest} must resolve explicit parent {parent} locally: {}",
                f.message
            ),
            hint,
        );
    }
    if let Some(label) = target {
        return Failure::new(
            "unknown_machine",
            format!(
                "caller hc core on {here} cannot route --on {label}: {}",
                f.message
            ),
            &format!("check `hc machine ls` on {here} and the saved label {label} before retrying"),
        );
    }
    f
}

// Inject the transport so tests can inspect its deadline without waiting
// through the production launch budget. No runtime override is exposed.
fn spawn_with_rpc(
    spec: &Spawn,
    rpc: impl FnOnce(&str, Value, Duration) -> Result<Value, Failure>,
) -> Result<Terminal, Failure> {
    let parent = spec.parent.as_ref().map(address).transpose()?;
    let mut p = json!({"argv":spec.argv,"env":spec.env,"cwd":spec.cwd,"name":spec.name,
        "on":spec.machine,"labels":spec.meta,"no_parent":spec.parent.is_none(),
        "parent":parent,
        "outlive_parent":spec.outlive_parent,"wait":spec.wait,"keep":spec.keep});
    caller(&mut p);
    // hc resolves an explicit parent in the destination's namespace. For
    // a local parent of a remote child, let hc forward the caller link
    // across machines instead (the same path as `hc run --on`).
    // address() normalizes an owner-qualified local ID to a bare caller.
    if let Some(local) = parent
        .as_deref()
        .filter(|p| spec.machine.is_some() && crate::pane::is_hc_id(p))
    {
        p.as_object_mut().expect("run params").remove("parent");
        p["caller"] = local.into();
    }
    let launch_budget = Duration::from_secs(30);
    let timeout = if spec.wait {
        let wait = Duration::from_secs(180);
        p["timeout"] = wait.as_secs_f64().into();
        wait + launch_budget
    } else {
        launch_budget
    };
    let run = rpc("terminal.run", p, timeout)
        .map_err(|f| run_error(f, spec.machine.as_deref(), parent.as_deref()))?;
    terminal(&run)
}

fn labels(id: &TerminalId, changes: &[(&str, Option<&str>)]) -> Result<Value, Failure> {
    let labels: BTreeMap<_, _> = changes.iter().map(|(k, v)| (*k, v.unwrap_or(""))).collect();
    Ok(json!({"terminal":address(id)?,"labels":labels}))
}

impl Mux for Hc {
    #[cfg(all(unix, feature = "attachment"))]
    fn attach(
        &self,
        view: attachment::View,
    ) -> attachment::Pending<'static, Box<dyn attachment::Channel>> {
        Box::pin(attach::open(view))
    }

    fn backend(&self) -> Backend {
        Backend::Hc
    }
    fn caps(&self) -> Caps {
        Caps {
            native_meta: true,
            native_parent: true,
            child_bound_to_parent: true,
            status: StatusCapability::Native,
            atomic_idle_send: true,
            merged_inventory: true,
            first_turn_wait: true,
            shell_recovery: true,
        }
    }
    fn own(&self) -> Result<Option<TerminalId>, Failure> {
        if super::declaration::load()?.backend != Backend::Hc {
            return Ok(None);
        }
        match crate::hc::own_terminal() {
            Ok(t) => Ok(TerminalId::parse(t.pane())),
            Err(f) if f.code == "not_in_terminal" => Ok(None),
            Err(f) => Err(f),
        }
    }
    fn agent_caller(&self) -> Result<Option<TerminalId>, Failure> {
        // Never reinterpret stale or invalid explicit context.
        if std::env::var_os("HC_TERMINAL_ID").is_some_and(|s| !s.is_empty()) {
            return self.own();
        }
        identity::discover(self)
    }
    fn machines(&self) -> Result<Vec<Machine>, Failure> {
        let v = call("machine.list", json!({}))?;
        v["machines"]
            .as_array()
            .ok_or_else(|| bad("machine list has no machines array"))?
            .iter()
            .map(|m| {
                Ok(Machine {
                    default_core_id: m["id"]
                        .as_str()
                        .filter(|id| {
                            !id.is_empty() && m["session"].is_null() && m["temporary"] != true
                        })
                        .map(str::to_owned),
                    name: m["name"]
                        .as_str()
                        .ok_or_else(|| bad("machine has no name"))?
                        .into(),
                    target: m["target"].as_str().unwrap_or("").into(),
                    host: m["host"].as_str().unwrap_or("").into(),
                    via: m["via"].as_bool().unwrap_or(false),
                    state: m["state"].as_str().unwrap_or("").into(),
                })
            })
            .collect()
    }
    fn list(&self) -> Result<Vec<Terminal>, Failure> {
        self.list_within(crate::DAEMON_CALL_TIMEOUT)
    }
    fn list_within(&self, timeout: Duration) -> Result<Vec<Terminal>, Failure> {
        let v = crate::hc::rpc("terminal.list", json!({}), timeout)?;
        v["terminals"]
            .as_array()
            .ok_or_else(|| bad("terminal.list has no terminals array"))?
            .iter()
            // Retired or unknown backend rows are stale, not a broken UI inventory.
            .filter(|t| t["address"].as_str().is_some_and(crate::pane::is_address))
            .map(terminal)
            .collect()
    }
    fn list_for_cleanup(&self) -> Result<Vec<Terminal>, Failure> {
        cleanup_terminals(&crate::hc::terminal_list()?)
    }
    fn get(&self, id: &TerminalId) -> Result<Terminal, Failure> {
        terminal(&call("terminal.get", json!({"terminal":address(id)?}))?)
    }
    fn get_within(&self, id: &TerminalId, timeout: Duration) -> Result<Terminal, Failure> {
        let mut params = json!({"terminal":address(id)?});
        caller(&mut params);
        terminal(&crate::hc::rpc_with_timeout(
            "terminal.get",
            params,
            Some(timeout),
        )?)
    }
    fn resolve(&self, target: &str, machine: Option<&str>) -> Result<Terminal, Failure> {
        if crate::pane::is_legacy_pane_id(target.strip_prefix("herdr:").unwrap_or(target)) {
            return Err(Failure::new(
                "pane_not_found",
                "terminal not found",
                "run `vega mux --all` to list terminals",
            ));
        }
        let target = if let Some(mut id) = TerminalId::parse(target) {
            id = id.with_machine(machine)?;
            address(&id)?
        } else {
            if target.contains([':', '/']) {
                return Err(Failure::new(
                    "usage",
                    "invalid terminal address",
                    "use hc:<machine>/t7 or <name> --machine <machine>",
                ));
            }
            match machine {
                Some(m) => format!("{m}/{target}"),
                None => target.into(),
            }
        };
        terminal(&call("terminal.get", json!({"terminal":target}))?)
    }
    fn spawn(&self, spec: &Spawn) -> Result<Terminal, Failure> {
        #[cfg(unix)]
        crate::builder::before_run(self, spec)?;
        spawn_with_rpc(spec, crate::hc::rpc)
    }
    fn send(&self, id: &TerminalId, text: &str, guard: Guard) -> Result<Sent, Failure> {
        let mut p = json!({"terminal":address(id)?,"text":text});
        match guard {
            Guard::IfIdle => p["if"] = "idle".into(),
            Guard::Force => p["force"] = true.into(),
            Guard::None => (),
        }
        let v = call("terminal.send", p)?;
        Ok(Sent {
            started: v["started"].as_bool(),
            status: v["status"].as_str().map(|_| status(&v["status"])),
            turn: v["turn"]
                .as_u64()
                .ok_or_else(|| bad("send returned no turn"))?,
        })
    }
    fn keys(&self, id: &TerminalId, keys: &[&str]) -> Result<(), Failure> {
        call(
            "terminal.keys",
            json!({"terminal":address(id)?,"keys":keys}),
        )
        .map(|_| ())
    }
    fn read(&self, id: &TerminalId, lines: Lines) -> Result<String, Failure> {
        let lines = match lines {
            Lines::Visible => 0,
            Lines::Last(n) => n,
        };
        let v = call(
            "terminal.read",
            json!({"terminal":address(id)?,"lines":lines}),
        )?;
        v["text"]
            .as_str()
            .map(String::from)
            .ok_or_else(|| bad("terminal read has no text"))
    }
    fn wait(&self, id: &TerminalId, until: Until, timeout: Duration) -> Result<Terminal, Failure> {
        address(id)?;
        let local = id.local_on(&crate::state::post_host());
        let id = &local;
        let deadline = std::time::Instant::now() + timeout;
        // Subscribe first so a transition between reading and waiting cannot be lost.
        let mut events = self.events()?;
        let satisfies = |t: &Terminal| match until {
            Until::Exit => matches!(t.state, State::Finished { .. }),
            Until::Status(s) => t.agent.as_ref().is_some_and(|a| a.status == s),
        };
        let current = self.get(id)?;
        if satisfies(&current) {
            return Ok(current);
        }
        loop {
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            let Some(event) = events.next(remaining)? else {
                return Err(crate::hc::timeout_error());
            };
            let found = match event {
                Event::Snapshot(ts) => ts.into_iter().find(|t| t.id == *id),
                Event::Created(t) | Event::Changed(t) | Event::Finished(t) if t.id == *id => {
                    Some(t)
                }
                Event::Removed(t) if t == *id => {
                    return Err(Failure::new(
                        "pane_not_found",
                        "terminal was removed",
                        "inspect vega mux --all",
                    ))
                }
                _ => None,
            };
            if let Some(t) = found {
                if satisfies(&t) {
                    return Ok(t);
                }
            }
            if std::time::Instant::now() >= deadline {
                return Err(crate::hc::timeout_error());
            }
        }
    }
    fn kill(&self, id: &TerminalId) -> Result<(), Failure> {
        call("terminal.kill", json!({"terminal":address(id)?})).map(|_| ())
    }
    fn remove(&self, id: &TerminalId) -> Result<(), Failure> {
        call("terminal.rm", json!({"terminal":address(id)?})).map(|_| ())
    }
    fn set_meta(&self, id: &TerminalId, changes: &[(&str, Option<&str>)]) -> Result<(), Failure> {
        call("terminal.label", labels(id, changes)?).map(|_| ())
    }
    fn set_meta_within(
        &self,
        id: &TerminalId,
        changes: &[(&str, Option<&str>)],
        timeout: Duration,
    ) -> Result<(), Failure> {
        crate::hc::rpc("terminal.label", labels(id, changes)?, timeout).map(|_| ())
    }
    fn events(&self) -> Result<Box<dyn Events>, Failure> {
        Ok(Box::new(events::Stream::start()?))
    }
    fn exec(&self, machine: Option<&str>, cmd: &Exec) -> Result<ExecOutput, Failure> {
        let v = crate::hc::rpc(
            "machine.exec",
            json!({"on":machine,"argv":cmd.argv,
            "input":cmd.stdin.as_ref().map(|s| STANDARD.encode(s)),"timeout":cmd.timeout.as_secs_f64()}),
            cmd.timeout.saturating_add(Duration::from_secs(1)),
        )?;
        let bytes = |key| {
            v[key]
                .as_str()
                .and_then(|s| STANDARD.decode(s).ok())
                .ok_or_else(|| bad(format!("machine.exec returned no valid {key}")))
        };
        Ok(ExecOutput {
            code: v["code"].as_i64().and_then(|n| i32::try_from(n).ok()),
            signal: v["signal"].as_i64().and_then(|n| i32::try_from(n).ok()),
            stdout: bytes("stdout")?,
            stderr: bytes("stderr")?,
            elapsed: Duration::from_millis(v["ms"].as_u64().unwrap_or(0)),
            truncated: v["truncated"].as_bool().unwrap_or(false),
            timed_out: v["timed_out"].as_bool().unwrap_or(false),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cross_core_parent_after_target_reboot() {
        // Minimal model of hc 0.1.23 remote::route, hello.core, and
        // api::run. Incoming peers do not become local parent addresses.
        #[derive(Default)]
        struct CorePair {
            saved: bool,
            incoming: Option<String>,
            parent_on_target: Option<String>,
        }
        impl CorePair {
            fn run(&mut self, spec: &Spawn, here: &str) -> Result<Terminal, Failure> {
                spawn_with_rpc(spec, |method, p, _| {
                    assert_eq!(method, "terminal.run");
                    self.route(p, here)
                })
            }
            fn route(&mut self, p: Value, here: &str) -> Result<Value, Failure> {
                let unknown = |label: &str| {
                    Failure::new(
                        "unknown_machine",
                        format!("unknown machine {label:?}"),
                        "inspect machine inventory",
                    )
                };
                if p["on"] != "lane" || !self.saved {
                    return Err(unknown("lane"));
                }
                // Reconnect advertises the calling core. Only caller is
                // qualified on the wire and renamed for the incoming peer.
                let peer = self.incoming.get_or_insert_with(|| here.to_owned());
                if let Some(parent) = p["parent"].as_str() {
                    if let Some((label, _)) = parent.split_once('/') {
                        if label != "lane" {
                            return Err(unknown(label));
                        }
                    }
                    return Err(Failure::new(
                        "pane_not_found",
                        "no such local terminal on lane",
                        "",
                    ));
                }
                assert_ne!(p["no_parent"], true);
                let caller = p["caller"].as_str().expect("forwarded local caller");
                assert!(crate::pane::is_hc_id(caller));
                self.parent_on_target = Some(format!("{peer}/{caller}"));
                // On the return route the parent is caller-local again.
                Ok(json!({"address":"lane/t8","parent":caller,"state":"live"}))
            }
        }
        let here = crate::state::post_host();
        let mut cores = CorePair::default();
        let mut spec = Spawn {
            machine: Some("lane".into()),
            parent: TerminalId::parse("t1j"),
            ..Default::default()
        };
        let f = cores.run(&spec, &here).unwrap_err();
        assert_eq!(f.code, "unknown_machine");
        assert!(
            f.message.contains("caller") && f.message.contains("lane") && f.message.contains(&here)
        );
        assert!(cores.incoming.is_none());

        // Caller retains the saved outbound label. Target reboot loses
        // transient peers, and a reverse saved machine is unnecessary.
        cores.saved = true;
        for parent in ["t1j".to_owned(), format!("hc:{here}/t1j")] {
            cores.incoming = None;
            cores.parent_on_target = None;
            spec.parent = TerminalId::parse(&parent);
            let result = cores.run(&spec, &here).unwrap();
            assert_eq!(result.parent, TerminalId::parse("t1j"));
            assert_eq!(cores.incoming.as_deref(), Some(here.as_str()));
            assert_eq!(cores.parent_on_target, Some(format!("{here}/t1j")));
            // Same core and terminal, using native --parent instead of
            // caller. Even a connected incoming peer is not lane-local.
            let explicit = json!({"on":"lane","parent":format!("{here}/t1j")});
            let error = cores.route(explicit, &here).unwrap_err();
            assert_eq!(error.code, "unknown_machine");
            assert!(error.message.contains(&here));
        }
        spec.parent = TerminalId::parse("other/t1j");
        let f = cores.run(&spec, &here).unwrap_err();
        assert_eq!(f.code, "unknown_machine");
        assert!(f.message.contains("target core on lane") && f.message.contains("other/t1j"));
        assert!(f.hint.contains("local parent"));
        spec.parent = TerminalId::parse("lane/t1j");
        assert_eq!(cores.run(&spec, &here).unwrap_err().code, "pane_not_found");

        // Running an explicit --parent other/t1j directly on the lane
        // does not involve the --on routing table at all.
        spec.machine = None;
        spec.parent = TerminalId::parse("other/t1j");
        let err = spawn_with_rpc(&spec, |_, params, _| {
            assert!(params["on"].is_null());
            assert_eq!(params["parent"], "other/t1j");
            Err(Failure::new(
                "unknown_machine",
                "unknown machine other",
                "local terminals only",
            ))
        })
        .unwrap_err();
        assert!(err.message.contains(&format!("target core on {here}")));
        assert!(err.message.contains("other/t1j"));
        assert!(!err.hint.contains("--on"));
    }

    #[test]
    fn spawn_transport_covers_the_first_turn() {
        for wait in [false, true] {
            let spec = Spawn {
                argv: vec!["codex".into()],
                wait,
                ..Default::default()
            };
            let mut called = false;
            let result = spawn_with_rpc(&spec, |method, params, timeout| {
                called = true;
                assert_eq!(method, "terminal.run");
                assert_eq!(params["wait"], wait);
                if wait {
                    assert_eq!(params["timeout"], 180.0);
                    assert_eq!(timeout, Duration::from_secs(210));
                } else {
                    assert!(params.get("timeout").is_none());
                    assert_eq!(timeout, Duration::from_secs(30));
                }
                Err(Failure::new("transport_checked", "", ""))
            });
            assert!(called);
            assert_eq!(result.unwrap_err().code, "transport_checked");
        }
    }

    #[test]
    fn retired_terminal_ids_are_absent_before_transport() {
        for target in ["w1:p2", "herdr:w1:p2"] {
            assert_eq!(Hc.resolve(target, None).unwrap_err().code, "pane_not_found");
        }
    }

    #[test]
    fn full_terminal_conversion_covers_all_three_inventory_readers() {
        let t = terminal(&json!({"address":"io/t34", "name":"coach", "parent":"t2",
            "state":"live", "cwd":"/home/user", "argv":["/bin/zsh","-l"],
            "pid":123, "turn":4, "foreground":{"argv":["claude"],
                "cwd":"/projects/rally-coach", "name":"claude", "pid":456},
            "status":{"app":"claude-code","state":"working"}, "title":"Review",
            "first_message":{"sent":false},
            "labels":{"herdr.space":"sp1","herdr.tab":"tb2","vega.project":"vega",
                "vega.harness":"codex","vega.mode":"headless","vega.model":"opus",
                "vega.tier":"flagship","vega.effort":"high","vega.tier-why":"review",
                "vega.bead":"vega-105f.3","vega.parent":"t9"}}))
        .unwrap();
        assert_eq!(t.id.to_string(), "hc:io/t34");
        assert_eq!(t.parent.unwrap().to_string(), "hc:t2");
        assert_eq!(
            t.agent,
            Some(Agent {
                kind: "claude".into(),
                status: Status::Working,
                turn: 4
            })
        );
        assert_eq!(t.cwd, "/projects/rally-coach");
        assert_eq!(t.launch_cwd, "/home/user");
        assert_eq!(t.argv, ["/bin/zsh", "-l"]);
        assert_eq!(t.pids, [123, 456]);
        assert_eq!(t.meta["vega.parent"], "t9");
        assert_eq!(t.meta["herdr.tab"], "tb2");
        assert_eq!(t.meta["vega.bead"], "vega-105f.3");
        assert_eq!(t.foreground.unwrap().name, "claude");
        assert_eq!(t.first_message_sent, Some(false));
        assert_eq!(t.title, "Review");
    }

    #[test]
    fn recovery_shell_harness_fallback_and_finished_exit_are_preserved() {
        let mut raw = json!({"address":"t7","state":"live","cwd":"/launch","pid":42,
            "foreground":{"pid":42,"name":"zsh","argv":["-zsh"]},
            "status":{"app":"","state":"future-status"},
            "labels":{"vega.harness":"codex","vega.parent":"t8"}});
        let t = terminal(&raw).unwrap();
        assert!(t.launch_shell());
        assert_eq!(t.cwd, "/launch");
        assert_eq!(t.name, "");
        assert_eq!(t.agent.unwrap().status, Status::Unknown);
        assert_eq!(t.parent, None); // vega parent is policy, not a native link.
        assert_eq!(t.first_message_sent, None);
        raw["state"] = "finished".into();
        raw["exit_code"] = 17.into();
        raw["foreground"] = Value::Null;
        raw["status"] = Value::Null;
        let t = terminal(&raw).unwrap();
        assert_eq!(
            t.state,
            State::Finished {
                exit_code: Some(17)
            }
        );
        assert!(!t.launch_shell());
        assert_eq!(t.agent.unwrap().kind, "codex");
        raw["exit_code"] = Value::Null;
        raw["labels"] = json!({});
        let t = terminal(&raw).unwrap();
        assert_eq!(t.state, State::Finished { exit_code: None });
        assert_eq!(t.agent, None);
        raw["labels"] = json!({"vega.kind":"pi"});
        assert_eq!(terminal(&raw).unwrap().agent.unwrap().kind, "pi");
        raw["labels"] = json!({});
        raw["state"] = "live".into();
        raw["status"] = json!({"state":"blocked"});
        assert_eq!(
            terminal(&raw).unwrap().agent.unwrap().status,
            Status::Blocked
        );
        raw["address"] = "io/w1:p2".into();
        assert!(terminal(&raw).is_err());
    }

    #[test]
    fn addresses_and_failure_predicates_keep_existing_storage_and_errors() {
        for address in ["t7", "hc:t7", "io/t1b", "hc:io/t1b"] {
            let id = TerminalId::parse(address).unwrap();
            assert_eq!(
                id.storage_token(),
                crate::pane::hc_storage_token(address).unwrap()
            );
        }
        for code in [
            "hc_not_found",
            "hc_unavailable",
            "hc_timeout",
            "app_unavailable",
        ] {
            assert!(Failure::new(code, "", "").is_unavailable());
        }
        for code in [
            "pane_not_found",
            "unknown_machine",
            "agent_blocked",
            "hc_bad_output",
            "usage",
        ] {
            assert!(!Failure::new(code, "", "").is_unavailable());
        }
    }
}
