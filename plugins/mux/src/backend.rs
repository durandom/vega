//! Target transport. Explicit addresses and durable records precede caller context.
use super::*;
use serde_json::json;
use vega_herdr::mux::{self, Guard, Lines, Sent, State, Status, Terminal, TerminalId};
use vega_herdr::pane::parse;
pub fn address(target: &str) -> Result<String, Failure> {
    if let Some(id) = TerminalId::parse(target) {
        return Ok(id.with_machine(machine())?.to_string());
    }
    let t = target.strip_prefix("hc:").unwrap_or(target);
    if let Some((host, _)) = t.split_once('/') {
        if machine().is_some_and(|machine| machine != host) {
            return Err(Failure::new("usage", "target and --machine name different machines", "use one machine for the target"));
        }
    }
    Ok(match machine() {
        Some(m) if !t.contains('/') => format!("{m}/{t}"),
        _ => t.into(),
    })
}
pub fn info(target: &str) -> Result<Terminal, Failure> {
    let target = address(target)?;
    if let Some(id) = TerminalId::parse(&target) {
        if let Some(host) = &id.machine { vega_herdr::paused::check(host)?; }
        return mux::current()?.resolve(&id.to_string(), None);
    }
    let (name, host) = target
        .split_once('/')
        .map_or((target.as_str(), None), |(host, name)| (name, Some(host)));
    if let Some(host) = host {
        vega_herdr::paused::check(host)?;
    }
    mux::current()?.resolve(name, host)
}
/// The mux command's existing output schema, enriched with vega policy records.
pub fn agent_view(t: &Terminal) -> Value {
    let kind = t.agent.as_ref().map_or("", |a| a.kind.as_str());
    let pane = t.id.record_address();
    let session =
        vega_herdr::state::spawn_of_on(machine(), &pane, &t.name, kind).and_then(|r| r.session);
    let model = t
        .meta
        .get("vega.model")
        .cloned()
        .or_else(|| tier::explicit_model(&t.argv));
    let parent = t
        .parent
        .as_ref()
        .map(TerminalId::record_address)
        .or_else(|| t.meta.get("vega.parent").cloned());
    json!({"parent":parent,
        "tier_why":t.meta.get("vega.tier-why"),"bead":t.meta.get("vega.bead"),
        "effort":t.meta.get("vega.effort"),"mode":t.meta.get("vega.mode"),
        "tier":t.meta.get("vega.tier"),"model":model,
        "pane_id":pane,"name":t.name,"agent":kind,
        "agent_status":t.agent.as_ref().map(|a| a.status.as_str()),"backend":t.id.backend.to_string(),
        "cwd":t.cwd,"agent_session":{"value":session},
        "completion_seq":t.agent.as_ref().map(|a| a.turn)})
}
pub fn agent(target: &str) -> Result<Value, Failure> {
    Ok(json!({"result":{"agent":agent_view(&info(target)?)}}))
}
pub fn id(target: &str) -> Result<TerminalId, Failure> {
    let id = TerminalId::parse(&address(target)?)
        .map(Ok)
        .unwrap_or_else(|| info(target).map(|t| t.id))?;
    if let Some(host) = &id.machine {
        vega_herdr::paused::check(host)?;
    }
    Ok(id)
}
pub fn own() -> Result<TerminalId, Failure> {
    mux::current()?.own()?.ok_or_else(|| {
        Failure::new(
            "not_in_terminal",
            "no terminal hosts this process",
            "run this from a terminal with its context and process ancestry intact",
        )
    })
}
pub fn read(target: &str, lines: u32) -> Result<String, Failure> {
    mux::current()?.read(
        &id(target)?,
        if lines == 0 {
            Lines::Visible
        } else {
            Lines::Last(lines)
        },
    )
}
pub fn body(text: &str, footer: Footer, remote: bool) -> Result<String, Failure> {
    let caller = own()?;
    let caller_pane = caller.record_address();
    let (origin, reply, host) = reply_origin(&caller_pane, remote);
    let f = footer_text(
        footer,
        &caller_pane,
        &reply,
        host.as_deref(),
        machine().is_some_and(vega_herdr::state::is_inbox_only),
    );
    Ok(format!("{text}\n\n---\n[vega-mux] from {origin}{f}"))
}
pub fn send(target: &str, text: &str, footer: Footer) -> Result<(), Failure> {
    let t = info(target)?;
    let pane = t.id.record_address();
    let caller = own()?;
    let caller_pane = caller.record_address();
    if pane == caller_pane && machine().is_none() {
        return Err(Failure::new(
            "self_send",
            "target is your own terminal",
            "run `vega mux` to list other agents",
        ));
    }
    let remote = machine().is_some() || parse(&pane).is_some_and(|p| p.machine.is_some());
    wait_for_empty_input(&t.id)?;
    let mux = mux::current()?;
    let sent = mux.send(&t.id, &body(text, footer, remote)?, Guard::None)?;
    // vega-rzxt: Codex on Windows ConPTY can keep a long multiline paste in its
    // composer; hc then reports started:false. One Enter submits it.
    if unsubmitted(&sent, &mux.get(&t.id)?) {
        mux.keys(&t.id, &["enter"])?;
    }
    Ok(())
}
/// Never type into a person's unsent draft: hc's own key-count gate is off
/// (vega config unit hc.config, `draft_wait = 0`), so wait until the visible
/// input box is empty, at most `VEGA_MUX_DRAFT_WAIT_MS` (default 60 s). A
/// screen without a known input box (shell, unreadable) goes ahead.
fn wait_for_empty_input(id: &TerminalId) -> Result<(), Failure> {
    let pane = id.record_address();
    let wait = env::var("VEGA_MUX_DRAFT_WAIT_MS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(60_000);
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(wait);
    loop {
        let shown = mux::current()?.read(id, Lines::Visible).ok();
        if !shown.as_deref().is_some_and(holds_draft) {
            return Ok(());
        }
        if std::time::Instant::now() >= deadline {
            return Err(Failure::new(
                "draft_pending",
                format!("{pane} has an unsent draft in its input box"),
                "retry later, or `vega post send` (it waits until the input box is clear)",
            ));
        }
        std::thread::sleep(std::time::Duration::from_millis(1000));
    }
}
fn holds_draft(screen: &str) -> bool {
    use vega_herdr::draft::{draft, Draft};
    matches!(draft(screen), Draft::Text(_) | Draft::Opaque)
}
/// The send did not start a turn and the agent is still idle at that turn.
fn unsubmitted(sent: &Sent, now: &Terminal) -> bool {
    sent.started == Some(false)
        && sent.status != Some(Status::Working)
        && now
            .agent
            .as_ref()
            .is_some_and(|a| a.status != Status::Working && a.turn == sent.turn)
}
pub fn close(target: &str) -> Result<(), Failure> {
    let t = match info(target) {
        Ok(t) => t,
        Err(f) if f.is_not_found() => {
            let receipt = if let Some(id) = TerminalId::parse(&address(target)?) {
                let pane = id.record_address();
                forget(&pane);
                vega_herdr::state::spawn_records().into_iter().find(|r| r.pane == pane)
            } else {
                let backend = mux::current()?.backend().to_string();
                let records: Vec<_> = vega_herdr::state::spawn_records()
                    .into_iter()
                    .filter(|r| r.backend == backend && r.name == target.strip_prefix("hc:").unwrap_or(target))
                    .collect();
                // A stale name can have several occupants; never pick one arbitrarily.
                if let [record] = records.as_slice() {
                    forget(&record.pane);
                    Some(record.clone())
                } else {
                    None
                }
            };
            println!("closed: {target} (already absent)");
            if let Some(mut record) = receipt {
                // Capture an already-exited spawn before its tree is removed,
                // but keep a previous receipt across repeated close calls.
                if record.checkout.is_none() {
                    reopen::receipt::snapshot(&mut record);
                    if record.checkout.is_some() {
                        reopen::save_best_effort(&record);
                    }
                }
                reopen::receipt::print(&record);
            }
            return Ok(());
        }
        Err(f) => return Err(f),
    };
    let pane = t.id.record_address();
    if machine().is_none() && own().is_ok_and(|c| c.record_address() == pane) {
        return Err(Failure::new(
            "self_close",
            "refusing to close your own terminal",
            "close another agent",
        ));
    }
    let receipt = reopen::snapshot(&agent_view(&t));
    let mux = mux::current()?;
    if t.meta
        .get("vega.worktree-placeholder")
        .is_some_and(|p| TerminalId::parse(p).is_some())
    {
        let all = mux.list()?;
        if let Some(shell) = worktree_placeholder(&t, &all) {
            if shell.state == State::Live {
                mux.kill(&shell.id)?;
            }
            mux.remove(&shell.id)?;
        }
    }
    if t.state == State::Live {
        mux.kill(&t.id)?;
    }
    mux.remove(&t.id)?;
    forget(&pane);
    println!("closed: {pane}");
    if let Some(record) = receipt {
        reopen::receipt::print(&record);
    }
    Ok(())
}

// A worktree space starts with a shell created by space.new. Only remove that
// explicitly owned placeholder, and only when nobody else uses its space.
fn worktree_placeholder<'a>(worker: &Terminal, all: &'a [Terminal]) -> Option<&'a Terminal> {
    let pane = worker.id.record_address();
    let space = worker.meta.get("herdr.space")?;
    let id = worker.meta.get("vega.worktree-placeholder")?;
    let shell = all.iter().find(|t| {
        t.id.record_address() == *id
            && t.meta.get("vega.worktree-owner") == Some(&pane)
            && t.meta.get("herdr.space") == Some(space)
    })?;
    if all.iter().any(|t| {
        t.state == State::Live
            && t.meta.get("herdr.space") == Some(space)
            && t.id != worker.id
            && t.id != shell.id
    }) {
        return None;
    }
    let basename = |s: &str| {
        s.rsplit('/')
            .next()
            .unwrap_or(s)
            .trim_start_matches('-')
            .to_string()
    };
    let launch = shell.argv.first().map(|s| basename(s));
    let foreground = shell
        .foreground
        .as_ref()
        .and_then(|p| {
            if p.name.is_empty() {
                p.argv.first().map(String::as_str)
            } else {
                Some(p.name.as_str())
            }
        })
        .map(basename);
    if foreground.is_some() && foreground != launch {
        return None;
    }
    Some(shell)
}

pub fn home(all: bool) -> Result<(), Failure> {
    if machine().is_some() {
        return Err(Failure::new(
            "unsupported_scope",
            "hc home has no machine scope",
            "run `vega mux` on that machine",
        ));
    }
    let mux = mux::current()?;
    let list = mux.list()?;
    let caller = mux.own().ok().flatten().and_then(|id| mux.get(&id).ok());
    let space = caller.as_ref().and_then(|t| t.meta.get("herdr.space"));
    let rows: Vec<_> = list
        .iter()
        .filter(|t| {
            t.state == State::Live
                && (all || t.agent.is_some())
                && (all || space.is_none() || t.meta.get("herdr.space") == space)
        })
        .map(agent_view)
        .collect();
    if rows.is_empty() {
        println!("agents: 0 live agents");
    } else {
        for line in agent_table(&rows.iter().collect::<Vec<_>>()) {
            println!("{line}");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use vega_herdr::mux::{Agent, Program};
    fn terminal(id: &str) -> Terminal {
        Terminal {
            id: TerminalId::parse(id).unwrap(),
            name: String::new(),
            state: State::Live,
            agent: Some(Agent {
                kind: "codex".into(),
                status: Status::Idle,
                turn: 3,
            }),
            argv: vec![],
            cwd: String::new(),
            launch_cwd: String::new(),
            pids: vec![],
            parent: None,
            meta: Default::default(),
            title: String::new(),
            template: None,
            status_ms: None,
            pid: None,
            foreground: None,
            first_message_sent: None,
            keep: false,
        }
    }
    #[test]
    fn an_unstarted_send_to_an_idle_agent_needs_one_enter() {
        let mut idle = terminal("t1");
        let mut sent = Sent {
            started: Some(false),
            status: Some(Status::Done),
            turn: 3,
        };
        assert!(unsubmitted(&sent, &idle));
        let claude =
            |input: &str| format!("transcript\n────────\n❯ {input}\n────────\n  ? for shortcuts\n");
        assert!(holds_draft(&claude("half a sentence")));
        assert!(!holds_draft(&claude("")));
        assert!(!holds_draft("~\n❯ ls\n"), "a shell prompt is no input box");
        sent.started = None;
        assert!(!unsubmitted(&sent, &idle));
        sent.started = Some(false);
        sent.status = Some(Status::Working);
        assert!(!unsubmitted(&sent, &idle));
        sent.status = Some(Status::Done);
        sent.started = Some(true);
        assert!(!unsubmitted(&sent, &idle));
        sent.started = Some(false);
        idle.agent.as_mut().unwrap().status = Status::Working;
        assert!(!unsubmitted(&sent, &idle));
        idle.agent.as_mut().unwrap().status = Status::Idle;
        idle.agent.as_mut().unwrap().turn = 4;
        assert!(!unsubmitted(&sent, &idle));
    }
    #[test]
    fn worktree_cleanup_only_takes_owned_unshared_placeholder() {
        let mut worker = terminal("t8");
        worker.meta.extend([
            ("herdr.space".into(), "sp2".into()),
            ("vega.worktree-placeholder".into(), "t9".into()),
        ]);
        let mut shell = terminal("t9");
        shell.argv = vec!["/bin/zsh".into(), "-l".into()];
        shell.foreground = Some(Program {
            name: "zsh".into(),
            argv: vec!["-zsh".into()],
            pid: None,
        });
        shell.meta.extend([
            ("herdr.space".into(), "sp2".into()),
            ("vega.worktree-owner".into(), "t8".into()),
        ]);
        let mut all = vec![worker.clone(), shell.clone()];
        assert!(worktree_placeholder(&worker, &all).is_some());
        all[1]
            .meta
            .insert("vega.worktree-owner".into(), "other".into());
        assert!(worktree_placeholder(&worker, &all).is_none());
        all[1] = shell;
        let mut other = terminal("t10");
        other.meta.insert("herdr.space".into(), "sp2".into());
        all.push(other);
        assert!(worktree_placeholder(&worker, &all).is_none());
        all.pop();
        all[1].foreground = Some(Program {
            name: String::new(),
            argv: vec!["vim".into()],
            pid: None,
        });
        assert!(worktree_placeholder(&worker, &all).is_none());
    }
}
