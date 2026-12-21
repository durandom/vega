//! Rex API revision 31 adapter. Host-local only; fleet policy belongs to the hub.
use super::*;
use serde_json::{json, Value};
use std::{
    path::Path,
    time::{Duration, Instant},
};
mod events;
mod exec;
mod store;
mod transport;
use store::{Record, Store};
use transport::{call, Deadline, Identity};

#[derive(Debug, Clone, Copy, Default)]
pub struct Rex;
fn bad(message: impl Into<String>) -> Failure {
    Failure::new(
        "rex_bad_output",
        message,
        "check the owner's Rex API compatibility",
    )
}
fn unsupported(message: &str) -> Failure {
    Failure::new(
        "rex_unsupported",
        message,
        "use direct vega mux spawn or vega mux run without --keep; use vega mux send --now for explicit input; read mail with vega post inbox",
    )
}
fn string<'a>(v: &'a Value, key: &str) -> Result<&'a str, Failure> {
    v[key]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| bad(format!("missing {key}")))
}
fn array<'a>(v: &'a Value, key: &str) -> Result<&'a Vec<Value>, Failure> {
    v[key]
        .as_array()
        .ok_or_else(|| bad(format!("missing {key} array")))
}
fn local(machine: Option<&str>) -> Result<(), Failure> {
    if machine.is_some_and(|m| m != crate::state::post_host()) {
        return Err(Failure::new(
            "mux_unavailable",
            "Rex operations must run on the owning host",
            "run the command on the owning host; mail can still use vega post send --host <host>",
        ));
    }
    Ok(())
}
fn address(id: &TerminalId) -> Result<&str, Failure> {
    if id.backend != Backend::Rex || TerminalId::parse(&id.to_string()).is_none() {
        return Err(Failure::new(
            "mux_mismatch",
            format!("Rex cannot operate on {id}"),
            "use the target host's declared mux",
        ));
    }
    local(id.machine.as_deref())?;
    Ok(&id.id)
}
fn block_id(raw: &str) -> Result<TerminalId, Failure> {
    TerminalId::parse(&format!("rex:{raw}"))
        .filter(|id| id.machine.is_none())
        .ok_or_else(|| bad("invalid full Rex block ID"))
}
fn resolve(query: &str, deadline: Deadline) -> Result<Value, Failure> {
    let v = call(
        "target.resolve",
        json!({"kinds":["block"],"queries":[query]}),
        deadline,
    )?;
    let results = array(&v, "results")?;
    if results.len() != 1 {
        return Err(bad("target.resolve returned a different query count"));
    }
    let r = &results[0];
    match r["status"].as_str() {
        Some("resolved") if r["target"]["kind"] == "block" => {
            block_id(string(&r["target"], "block_id")?)?;
            string(&r["target"], "session_id")?;
            Ok(r["target"].clone())
        }
        Some("not_found") => Err(Failure::new(
            "pane_not_found",
            format!("Rex terminal {query} not found"),
            "list terminals on the owner",
        )),
        Some("ambiguous") => Err(Failure::new(
            "rex_ambiguous",
            format!(
                "ambiguous Rex target {query}: {}",
                array(r, "candidates")?
                    .iter()
                    .filter_map(|t| t["block_id"].as_str())
                    .map(|id| format!("rex:{id}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            "use a full Rex terminal address",
        )),
        _ => Err(bad("invalid target.resolve result")),
    }
}
fn method(name: &str, target: &Value, args: Value, deadline: Deadline) -> Result<Value, Failure> {
    call(
        &format!("com.superlogical.terminal.{name}"),
        json!({"session_id":string(target,"session_id")?,"block_id":string(target,"block_id")?,"args":args}),
        deadline,
    )
}
fn pid(v: &Value) -> Option<u32> {
    v["pid"]
        .as_u64()
        .and_then(|n| u32::try_from(n).ok())
        .filter(|n| *n > 0)
}
fn program(v: &Value) -> Option<Program> {
    Some(Program {
        name: v["name"].as_str()?.into(),
        pid: pid(v),
        argv: v["argv0"]
            .as_str()
            .map(|s| vec![s.into()])
            .unwrap_or_default(),
    })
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
fn known_kind(name: &str) -> Option<&str> {
    match Path::new(name).file_name()?.to_str()? {
        "codex" => Some("codex"),
        "claude" | "claude-code" => Some("claude"),
        "pi" => Some("pi"),
        "agy" => Some("agy"),
        _ => None,
    }
}
fn finish(t: &mut Terminal, exit: Option<i32>) {
    t.state = State::Finished { exit_code: exit };
    t.meta.clear();
    t.parent = None;
    t.pids.clear();
    t.pid = None;
    t.foreground = None;
}
impl Rex {
    fn details(
        &self,
        target: &Value,
        identity: &Identity,
        deadline: Deadline,
    ) -> Result<Terminal, Failure> {
        let raw_id = string(target, "block_id")?;
        let id = block_id(raw_id)?;
        let d = call(
            "session.describe_block",
            json!({"session_id":string(target,"session_id")?,"block_id":raw_id}),
            deadline,
        )?;
        let b = &d["block"];
        if string(b, "block_id")? != raw_id {
            return Err(bad("block identity changed"));
        }
        if string(b, "creator_name")? != "com.superlogical.terminal" {
            return Err(unsupported("target is not a Rex terminal"));
        }
        if string(b, "host_id")? != identity.host {
            return Err(bad("terminal belongs to a different Rex host"));
        }
        let p = method("process", target, json!({}), deadline)?;
        if p.get("last_exit").is_none() {
            return Err(bad("process lacks last_exit"));
        }
        let title = method("title", target, json!({}), deadline)?;
        let reports = method("program_status", target, json!({}), deadline)?;
        let records = array(&reports, "records")?;
        if Identity::read(deadline)? != *identity {
            return Err(Failure::new(
                "rex_unavailable",
                "Rex restarted during terminal read",
                "retry with a fresh owner snapshot",
            ));
        }
        let store = Store::open(deadline)?;
        let previous = store.read(&id, identity)?;
        // A confirmed closure is terminal for this incarnation. Never reattach lineage.
        if previous.as_ref().is_some_and(|r| r.closed) {
            return Err(bad(
                "closed block ID reappeared in the same server instance",
            ));
        }
        let meta = previous
            .as_ref()
            .map(|r| r.terminal.meta.clone())
            .unwrap_or_default();
        let foreground = program(&p["foreground"]);
        let child = program(&p["child"]);
        let reporter = if foreground.is_some() {
            &p["foreground"]
        } else {
            &p["child"]
        };
        let root = records.iter().find(|r| {
            r["id"].as_str().is_none_or(str::is_empty)
                && pid(&r["owner"]).is_some()
                && pid(&r["owner"]) == pid(reporter)
                && r["owner"]["name"].as_str() == reporter["name"].as_str()
        });
        let kind = meta
            .get("vega.harness")
            .or_else(|| meta.get("vega.kind"))
            .map(String::as_str)
            .or_else(|| reporter["argv0"].as_str().and_then(known_kind))
            .or_else(|| reporter["name"].as_str().and_then(known_kind))
            .or_else(|| root.and_then(|r| r["app"].as_str()).and_then(known_kind));
        let agent = kind.map(|kind| Agent {
            kind: kind.into(),
            status: root.map(|r| status(&r["state"])).unwrap_or(Status::Unknown),
            turn: 0,
        });
        let status_ms = root
            .and_then(|r| r["updated_at"].as_str())
            .and_then(crate::capacity::parse_rfc3339)
            .and_then(|s| u64::try_from(s).ok())
            .and_then(|s| s.checked_mul(1000));
        let launch_cwd = previous
            .as_ref()
            .map(|r| r.terminal.launch_cwd.clone())
            .unwrap_or_default();
        let mut t = Terminal {
            id,
            name: b["label"].as_str().unwrap_or("").into(),
            state: State::Live,
            agent,
            argv: previous
                .as_ref()
                .map(|r| r.terminal.argv.clone())
                .unwrap_or_else(|| child.as_ref().map(|p| p.argv.clone()).unwrap_or_default()),
            cwd: reporter["cwd"].as_str().unwrap_or("").into(),
            launch_cwd,
            pids: [pid(&p["child"]), pid(&p["foreground"])]
                .into_iter()
                .flatten()
                .collect(),
            parent: previous.as_ref().and_then(|r| r.terminal.parent.clone()),
            meta,
            title: title["title"].as_str().unwrap_or("").into(),
            template: None,
            status_ms,
            pid: pid(&p["child"]),
            foreground,
            first_message_sent: None,
            keep: false,
        };
        if p["last_exit"].is_object() {
            let code = p["last_exit"]["exit_code"]
                .as_i64()
                .ok_or_else(|| bad("invalid exit code"))?;
            finish(&mut t, i32::try_from(code).ok().filter(|c| *c >= 0));
        }
        if previous.is_some() {
            store.put(&Record {
                identity: identity.clone(),
                terminal: t.clone(),
                closed: false,
            })?;
        }
        Ok(t)
    }
    fn get_at(
        &self,
        id: &TerminalId,
        identity: &Identity,
        deadline: Deadline,
    ) -> Result<Terminal, Failure> {
        let raw_id = address(id)?;
        for attempt in 0..2 {
            let result = resolve(raw_id, deadline).and_then(|target| {
                if string(&target, "block_id")? != raw_id {
                    return Err(bad("resolved a different block"));
                }
                self.details(&target, identity, deadline)
            });
            match result {
                Err(f)
                    if (f.is_not_found() || f.code == "rex_resource_not_found") && attempt == 0 =>
                {
                    continue
                } // One session-move retry.
                Err(f) if f.is_not_found() => {
                    let store = Store::open(deadline)?;
                    if let Some(mut record) = store.read(id, identity)? {
                        if !matches!(record.terminal.state, State::Finished { .. }) {
                            finish(&mut record.terminal, None);
                        }
                        record.closed = true;
                        store.put(&record)?;
                        return Ok(record.terminal);
                    }
                    return Err(f);
                }
                result => return result,
            }
        }
        Err(bad("unreachable retry state"))
    }
    fn enumerate(&self, identity: &Identity, deadline: Deadline) -> Result<Vec<Value>, Failure> {
        let sessions = call("session.list", json!({}), deadline)?;
        let mut targets = vec![];
        for session in array(&sessions, "sessions")? {
            let sid = string(session, "session_id")?;
            let blocks = call("session.list_blocks", json!({"session_id":sid}), deadline)?;
            for b in array(&blocks, "blocks")? {
                let creator = string(b, "creator_name")?;
                if creator != "com.superlogical.terminal" {
                    continue;
                }
                if string(b, "host_id")? != identity.host {
                    return Err(bad("inventory includes a terminal on another Rex host"));
                }
                let id = string(b, "block_id")?;
                block_id(id)?;
                targets.push(json!({"kind":"block","session_id":sid,"block_id":id}));
            }
        }
        targets.sort_by_key(|t| t["block_id"].as_str().unwrap_or("").to_owned());
        if targets
            .windows(2)
            .any(|p| p[0]["block_id"] == p[1]["block_id"])
        {
            return Err(bad("duplicate block in inventory"));
        }
        Ok(targets)
    }
    fn scan(&self, deadline: Deadline) -> Result<Vec<Terminal>, Failure> {
        let identity = Identity::read(deadline)?;
        let before = self.enumerate(&identity, deadline)?;
        let mut rows = before
            .iter()
            .map(|t| self.details(t, &identity, deadline))
            .collect::<Result<Vec<_>, _>>()?;
        let after = self.enumerate(&identity, deadline)?;
        if before != after || Identity::read(deadline)? != identity {
            return Err(bad("Rex inventory changed during scan; retry a fresh scan"));
        }
        let store = Store::open(deadline)?;
        for mut r in store.records(&identity)? {
            if rows.iter().any(|t| t.id == r.terminal.id) {
                continue;
            }
            if !matches!(r.terminal.state, State::Finished { .. }) {
                finish(&mut r.terminal, None);
            }
            r.closed = true;
            store.put(&r)?;
            rows.push(r.terminal);
        }
        Ok(rows)
    }
}
impl Mux for Rex {
    fn backend(&self) -> Backend {
        Backend::Rex
    }
    fn caps(&self) -> Caps {
        Caps {
            native_meta: false,
            native_parent: false,
            child_bound_to_parent: false,
            status: StatusCapability::Reported,
            atomic_idle_send: false,
            merged_inventory: false,
            first_turn_wait: false,
            shell_recovery: false,
        }
    }
    fn own(&self) -> Result<Option<TerminalId>, Failure> {
        if declaration::load()?.backend != Backend::Rex {
            return Ok(None);
        }
        let Some(id) = std::env::var("REX_BLOCK")
            .ok()
            .and_then(|s| block_id(&s).ok())
        else {
            return Ok(None);
        };
        let t = match self.get(&id) {
            Ok(t) => t,
            Err(f) if f.is_not_found() => return Ok(None),
            Err(f) => return Err(f),
        };
        Ok((t.state == State::Live
            && crate::reaches(std::process::id(), &t.pids, crate::parent_of))
        .then_some(id))
    }
    fn machines(&self) -> Result<Vec<Machine>, Failure> {
        let name = crate::state::post_host();
        Ok(vec![Machine {
            default_core_id: None,
            name: name.clone(),
            target: String::new(),
            host: name,
            via: false,
            state: if Identity::read(Deadline::new(crate::DAEMON_CALL_TIMEOUT)).is_ok() {
                "connected"
            } else {
                "unavailable"
            }
            .into(),
        }])
    }
    fn list(&self) -> Result<Vec<Terminal>, Failure> {
        self.list_within(crate::DAEMON_CALL_TIMEOUT)
    }
    fn list_within(&self, timeout: Duration) -> Result<Vec<Terminal>, Failure> {
        self.scan(Deadline::new(timeout))
    }
    fn get(&self, id: &TerminalId) -> Result<Terminal, Failure> {
        self.get_within(id, crate::DAEMON_CALL_TIMEOUT)
    }
    fn get_within(&self, id: &TerminalId, timeout: Duration) -> Result<Terminal, Failure> {
        address(id)?;
        let deadline = Deadline::new(timeout);
        let identity = Identity::read(deadline)?;
        self.get_at(id, &identity, deadline)
    }
    fn resolve(&self, query: &str, machine: Option<&str>) -> Result<Terminal, Failure> {
        local(machine)?;
        if query.contains(':') || query.contains('/') {
            let id = TerminalId::parse(query)
                .ok_or_else(|| bad("invalid terminal address"))?
                .with_machine(machine)?;
            return self.get(&id);
        }
        let deadline = Deadline::new(crate::DAEMON_CALL_TIMEOUT);
        let identity = Identity::read(deadline)?;
        self.details(&resolve(query, deadline)?, &identity, deadline)
    }
    fn spawn(&self, spec: &Spawn) -> Result<Terminal, Failure> {
        #[cfg(unix)]
        crate::builder::local(false)?;
        spawn(self, spec)
    }
    fn send(&self, id: &TerminalId, text: &str, guard: Guard) -> Result<Sent, Failure> {
        address(id)?;
        if guard == Guard::IfIdle {
            return Err(unsupported("Rex cannot send atomically when idle"));
        }
        let deadline = Deadline::new(crate::DAEMON_CALL_TIMEOUT);
        let identity = Identity::read(deadline)?;
        let t = self.get_at(id, &identity, deadline)?;
        if t.state != State::Live {
            return Err(unsupported("exited Rex terminal accepts no input"));
        }
        let target = resolve(address(id)?, deadline)?;
        let events = vec![
            event(&target, "paste", json!({"text":text}))?,
            event(&target, "key", key("enter")?)?,
        ];
        transport::input(&events, &identity, deadline).map_err(|_| {
            Failure::new(
                "rex_partial_send",
                "partial send, inspect the terminal before retrying",
                "read the terminal; never replay uncertain input automatically",
            )
        })?;
        Ok(Sent {
            started: None,
            turn: 0,
            status: None,
        })
    }
    fn keys(&self, id: &TerminalId, keys: &[&str]) -> Result<(), Failure> {
        address(id)?;
        let keys = keys.iter().map(|k| key(k)).collect::<Result<Vec<_>, _>>()?;
        let deadline = Deadline::new(crate::DAEMON_CALL_TIMEOUT);
        let identity = Identity::read(deadline)?;
        if self.get_at(id, &identity, deadline)?.state != State::Live {
            return Err(unsupported("exited Rex terminal accepts no input"));
        }
        let target = resolve(address(id)?, deadline)?;
        let events = keys
            .into_iter()
            .map(|k| event(&target, "key", k))
            .collect::<Result<Vec<_>, _>>()?;
        transport::input(&events, &identity, deadline).map_err(|_| {
            Failure::new(
                "rex_partial_send",
                "partial key sequence, inspect the terminal before retrying",
                "read the terminal; never replay uncertain input automatically",
            )
        })
    }
    fn read(&self, id: &TerminalId, lines: Lines) -> Result<String, Failure> {
        address(id)?;
        let deadline = Deadline::new(crate::DAEMON_CALL_TIMEOUT);
        Identity::read(deadline)?;
        let target = resolve(address(id)?, deadline)?;
        let count = match lines {
            Lines::Visible => method("size", &target, json!({}), deadline)?["rows"]
                .as_u64()
                .filter(|n| *n > 0)
                .ok_or_else(|| bad("invalid screen height"))?,
            Lines::Last(n) => u64::from(n),
        };
        let mut v = method(
            "format",
            &target,
            json!({"format":"text","trim":false,"unwrap":false,"max_bytes":49152}),
            deadline,
        )?;
        let mut text = v["content"]
            .as_str()
            .ok_or_else(|| bad("format lacks content"))?
            .to_owned();
        while v["eof"] != true && v.get("id").is_some() {
            let id = v["id"].as_u64().ok_or_else(|| bad("invalid blob ID"))?;
            v = method(
                "blob_read",
                &target,
                json!({"id":id,"offset":text.len(),"max_bytes":49152}),
                deadline,
            )?;
            let chunk = v["data"].as_str().ok_or_else(|| bad("blob lacks data"))?;
            if chunk.is_empty() && v["eof"] != true {
                return Err(bad("blob made no progress"));
            }
            text.push_str(chunk);
            if text.len() > 32 * 1024 * 1024 {
                return Err(bad("terminal text exceeds 32 MiB"));
            }
            if v.get("eof").is_none() {
                return Err(bad("blob lacks completion flag"));
            }
        }
        let rows = text.split_inclusive('\n').collect::<Vec<_>>();
        Ok(rows[rows
            .len()
            .saturating_sub(usize::try_from(count).unwrap_or(usize::MAX))..]
            .concat())
    }
    fn wait(&self, id: &TerminalId, until: Until, timeout: Duration) -> Result<Terminal, Failure> {
        address(id)?;
        let deadline = Deadline::new(timeout);
        let mut events = events::Stream::start(deadline)?; // Subscribe before checking current state.
        loop {
            let t = self.get_within(id, deadline.left()?)?;
            let done = match until {
                Until::Exit => matches!(t.state, State::Finished { .. }),
                Until::Status(s) => {
                    if t.agent.is_none() || t.status_ms.is_none() {
                        return Err(unsupported("agent status unavailable on Rex"));
                    }
                    t.agent.as_ref().is_some_and(|a| a.status == s)
                }
            };
            if done {
                return Ok(t);
            }
            events.next(deadline.left()?)?;
        }
    }
    fn kill(&self, id: &TerminalId) -> Result<(), Failure> {
        address(id)?;
        let deadline = Deadline::new(crate::DAEMON_CALL_TIMEOUT);
        let identity = Identity::read(deadline)?;
        let mut t = self.get_at(id, &identity, deadline)?;
        let target = match resolve(address(id)?, deadline) {
            Ok(v) => v,
            Err(f) if f.is_not_found() && matches!(t.state, State::Finished { .. }) => {
                return Ok(())
            }
            Err(f) => return Err(f),
        };
        transport::mutation(
            "block.close",
            json!({"session_id":string(&target,"session_id")?,"block_id":address(id)?,"undoable":false}),
            &identity,
            deadline,
        )?;
        loop {
            match resolve(address(id)?, deadline) {
                Err(f) if f.is_not_found() => break,
                Err(f) => return Err(f),
                Ok(_) => std::thread::sleep(deadline.left()?.min(Duration::from_millis(20))),
            }
        }
        let code = match t.state {
            State::Finished { exit_code } => exit_code,
            _ => None,
        };
        finish(&mut t, code);
        Store::open(deadline)?.put(&Record {
            identity,
            terminal: t,
            closed: true,
        })
    }
    fn remove(&self, id: &TerminalId) -> Result<(), Failure> {
        match self.get(id) {
            Ok(t) if t.state == State::Live => {
                return Err(Failure::new(
                    "rex_live",
                    "Rex terminal still runs",
                    "kill it explicitly before removing",
                ))
            }
            Ok(_) => self.kill(id)?,
            Err(f) if f.is_not_found() => (),
            Err(f) => return Err(f),
        };
        Store::open(Deadline::new(crate::DAEMON_CALL_TIMEOUT))?.forget(id)
    }
    fn set_meta(&self, id: &TerminalId, changes: &[(&str, Option<&str>)]) -> Result<(), Failure> {
        address(id)?;
        let deadline = Deadline::new(crate::DAEMON_CALL_TIMEOUT);
        let identity = Identity::read(deadline)?;
        let t = self.get_at(id, &identity, deadline)?;
        if t.state != State::Live {
            return Err(unsupported(
                "cannot attach metadata to a finished Rex terminal",
            ));
        }
        let store = Store::open(deadline)?;
        let mut r = store.read(id, &identity)?.unwrap_or(Record {
            identity,
            terminal: t,
            closed: false,
        });
        if r.closed || r.terminal.state != State::Live {
            return Err(unsupported(
                "cannot attach metadata to a finished Rex terminal",
            ));
        }
        for (k, v) in changes {
            match v {
                Some(v) => {
                    r.terminal.meta.insert((*k).into(), (*v).into());
                }
                None => {
                    r.terminal.meta.remove(*k);
                }
            }
        }
        store.put(&r)
    }
    fn events(&self) -> Result<Box<dyn Events>, Failure> {
        Ok(Box::new(events::Stream::start(Deadline::new(
            crate::DAEMON_CALL_TIMEOUT,
        ))?))
    }
    fn exec(&self, machine: Option<&str>, cmd: &Exec) -> Result<ExecOutput, Failure> {
        local(machine)?;
        exec::run(cmd)
    }
}
fn event(target: &Value, kind: &str, payload: Value) -> Result<Value, Failure> {
    Ok(
        json!({"session_id":string(target,"session_id")?,"block_id":string(target,"block_id")?,"event":{"type":kind,"payload":payload}}),
    )
}
fn key(name: &str) -> Result<Value, Failure> {
    let mut parts = name.split('+').collect::<Vec<_>>();
    let base = parts.pop().unwrap_or("");
    let mut mods = vec![];
    for modifier in ["shift", "ctrl", "alt", "super"] {
        if parts.contains(&modifier) {
            mods.push(modifier);
        }
    }
    if mods.len() != parts.len() {
        return Err(unsupported("unsupported Rex key modifier"));
    }
    let (physical, code) = match base {
        "enter" | "escape" | "tab" | "backspace" | "delete" | "home" | "end" | "page_up"
        | "page_down" => (base.to_owned(), 0),
        "up" | "down" | "left" | "right" => (format!("arrow_{base}"), 0),
        "space" => ("space".into(), 32),
        s if s.len() == 1 && s.as_bytes()[0].is_ascii_lowercase() => {
            (format!("key_{s}"), s.as_bytes()[0] as u32)
        }
        _ => return Err(unsupported("unsupported Rex key name")),
    };
    let text = if code > 0 && !mods.contains(&"ctrl") && !mods.contains(&"super") {
        let text = char::from_u32(code).map(String::from).unwrap_or_default();
        if mods.contains(&"shift") {
            text.to_uppercase()
        } else {
            text
        }
    } else {
        String::new()
    };
    Ok(
        json!({"key":physical,"mods":mods.join("+"),"consumed_mods":"","text":text,"unshifted_codepoint":code,"composing":false,"action":"press"}),
    )
}
#[derive(Serialize, Deserialize)]
struct Intent {
    identity: Identity,
    parent: Option<TerminalId>,
    meta: BTreeMap<String, String>,
    argv: Vec<String>,
    cwd: String,
    key: String,
    session: Option<String>,
    created: Option<TerminalId>,
}
fn spawn(mux: &Rex, spec: &Spawn) -> Result<Terminal, Failure> {
    local(spec.machine.as_deref())?;
    if spec.wait {
        return Err(unsupported("first-turn wait unavailable on Rex"));
    }
    if spec.keep {
        return Err(unsupported("shell recovery unavailable on Rex"));
    }
    if spec.parent.is_some() && !spec.outlive_parent {
        return Err(unsupported("Rex children outlive their parent"));
    }
    if spec.argv.is_empty() {
        return Err(Failure::new(
            "usage",
            "spawn requires direct argv",
            "supply a program and its arguments",
        ));
    }
    let cwd = spec
        .cwd
        .as_deref()
        .map(Path::new)
        .unwrap_or(Path::new("."))
        .canonicalize()
        .map_err(|_| {
            Failure::new(
                "usage",
                "spawn cwd is unavailable on the owner",
                "use an existing searchable directory on the Rex host",
            )
        })?;
    #[cfg(unix)]
    let searchable = {
        use std::os::unix::ffi::OsStrExt;
        let path =
            std::ffi::CString::new(cwd.as_os_str().as_bytes()).map_err(|_| bad("invalid cwd"))?;
        // SAFETY: path is a NUL-terminated buffer alive for this call.
        unsafe { libc::access(path.as_ptr(), libc::X_OK) == 0 }
    };
    #[cfg(windows)]
    let searchable = true;
    if !searchable || !cwd.is_dir() || std::fs::read_dir(&cwd).is_err() {
        return Err(Failure::new(
            "usage",
            "spawn cwd is not accessible",
            "use an existing searchable directory",
        ));
    }
    let deadline = Deadline::new(crate::DAEMON_CALL_TIMEOUT);
    let identity = Identity::read(deadline)?;
    let store = Store::open(deadline)?;
    let path = store.root.join("spawn-intent.json");
    if store.load::<Intent>(&path)?.is_some() {
        return Err(Failure::new(
            "rex_spawn_unresolved",
            "an earlier Rex spawn has an unresolved reply",
            "reconcile mux-meta/spawn-intent.json on the owner before launching another terminal",
        ));
    }
    let token = tempfile::Builder::new()
        .prefix("spawn-")
        .tempfile_in(&store.root)
        .map_err(transport::io_error)?;
    let key = token
        .path()
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| bad("invalid intent token"))?
        .to_owned();
    let mut intent = Intent {
        identity: identity.clone(),
        parent: spec.parent.clone(),
        meta: spec.meta.clone(),
        argv: spec.argv.clone(),
        cwd: cwd.to_string_lossy().into(),
        key,
        session: None,
        created: None,
    };
    store.write(&path, &intent)?;
    let session_path = store.root.join("session.json");
    let saved: Option<(Identity, String)> = store.load(&session_path)?;
    let sid = if let Some((owner, sid)) = saved.filter(|(owner, _)| *owner == identity) {
        let _ = owner;
        sid
    } else {
        let v = transport::mutation(
            "session.create",
            json!({"label":"vega","idempotency_key":format!("{}-session",intent.key)}),
            &identity,
            deadline,
        )
        .map_err(|_| {
            Failure::new(
                "rex_spawn_unresolved",
                "Rex session creation reply is uncertain; the intent is retained",
                "reconcile the owner intent before launching another terminal",
            )
        })?;
        let sid = string(&v, "session_id")?.to_owned();
        store.write(&session_path, &(identity.clone(), sid.clone()))?;
        sid
    };
    intent.session = Some(sid.clone());
    store.write(&path, &intent)?;
    let params = json!({"session_id":sid,"flavor":"com.superlogical.terminal.shell","label":spec.name.as_deref().unwrap_or("shell"),"idempotency_key":intent.key,"options":{"shell":"none","command":spec.argv,"env":spec.env,"cwd":intent.cwd,"exit":{"on_completion":false}}});
    // The server promises only a short window, with no duration in revision 31.
    // Keep an ambiguous intent durable instead of risking a duplicate after an unknown window.
    let v =
        transport::mutation("session.new_block", params, &identity, deadline).map_err(|_| {
            Failure::new(
                "rex_spawn_unresolved",
                "Rex spawn reply is uncertain; the intent is retained",
                "reconcile the owner intent; do not retry with a new idempotency key",
            )
        })?;
    let id = block_id(string(&v, "block_id")?)?;
    intent.created = Some(id.clone());
    let recovery = |f: Failure| {
        Failure::new(
            "rex_spawn_unresolved",
            format!("created {id}; {}", f.message),
            "recover this exact ID from the owner spawn intent before launching again",
        )
    };
    store.write(&path, &intent).map_err(recovery)?;
    // Bind launch identity before returning, even when the child already exited.
    let terminal = Terminal {
        id: id.clone(),
        name: spec.name.clone().unwrap_or_default(),
        state: State::Live,
        agent: None,
        argv: spec.argv.clone(),
        cwd: intent.cwd.clone(),
        launch_cwd: intent.cwd,
        parent: spec.parent.clone(),
        meta: spec.meta.clone(),
        title: String::new(),
        template: None,
        status_ms: None,
        pids: vec![],
        pid: None,
        foreground: None,
        first_message_sent: None,
        keep: false,
    };
    store
        .put(&Record {
            identity: identity.clone(),
            terminal,
            closed: false,
        })
        .map_err(recovery)?;
    store.delete(&path).map_err(recovery)?;
    drop(store);
    mux.get_at(&id, &identity, deadline).map_err(recovery)
}
