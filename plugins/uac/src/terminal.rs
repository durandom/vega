//! Identity and inventory from the multiplexer.
use super::*;
use vega_herdr::mux::{self, Lines, State, Terminal};

pub fn identity() -> Result<Me, Failure> {
    let mux = mux::current()?;
    let id = mux.own()?.ok_or_else(|| {
        Failure::new(
            "not_in_terminal",
            "no terminal hosts this process",
            "run this from a terminal with its context and process ancestry intact",
        )
    })?;
    let t = mux.get(&id)?;
    let kind = t.agent.as_ref().map(|a| a.kind.as_str()).unwrap_or("");
    Ok(Me {
        pane: id.record_address(),
        workspace: String::new(),
        agent: kind.into(),
        program: kind.into(),
        cwd: t.cwd,
    })
}

/// The existing UAC output schema, projected from the typed terminal contract.
fn agent_row(t: &Terminal) -> Value {
    serde_json::json!({"pane_id":t.id.record_address(), "backend":t.id.backend.to_string(), "name":t.name,
        "agent":t.agent.as_ref().map(|a| a.kind.as_str()).unwrap_or(""),
        "agent_status":t.agent.as_ref().map(|a| a.status.as_str()), "cwd":t.cwd})
}

pub fn local() -> Result<Snapshot, Failure> {
    let agents = mux::current()?
        .list()?
        .iter()
        .filter(|t| t.state == State::Live && t.id.machine.is_none())
        .map(agent_row)
        .collect();
    Ok(Snapshot {
        machine: None,
        agents,
        workspaces: vec![],
        tabs: vec![],
    })
}

pub fn remote(machine: &str) -> Result<Snapshot, Failure> {
    let agents = mux::current()?
        .list()?
        .iter()
        .filter(|t| t.state == State::Live && t.id.machine.as_deref() == Some(machine))
        .map(|t| {
            let mut row = agent_row(t);
            row["pane_id"] = t.id.id.clone().into();
            row
        })
        .collect();
    Ok(Snapshot {
        machine: Some(machine.into()),
        agents,
        workspaces: vec![],
        tabs: vec![],
    })
}

pub fn agent(target: &str, machine: Option<&str>) -> Result<Value, Failure> {
    if target.starts_with("herdr:") {
        return Err(Failure::new(
            "usage",
            "herdr TUI targets are no longer supported",
            "use an hc target such as hc:t7, or the agent's name",
        ));
    }
    // UAC also accepts the legacy backend-prefixed name form.
    let target = target.strip_prefix("hc:").unwrap_or(target);
    let t = mux::current()?.resolve(target, machine)?;
    let mut a = agent_row(&t);
    // State records use the selected machine plus its local pane ID.
    if machine.is_some() {
        if let Some((_, pane)) = str_of(&a, "pane_id").rsplit_once('/') {
            a["pane_id"] = pane.to_string().into();
        }
    }
    Ok(a)
}

/// Keep remote identity separate from the local pane key in lineage state.
pub fn scope(target: &str, machine: Option<&str>) -> Result<(String, Option<String>), Failure> {
    if let Some(id) = mux::TerminalId::parse_target(target) {
        let id = id.with_machine(machine)?;
        let owner = id.machine.clone();
        let mut local = id;
        local.machine = None;
        let pane = local.to_string();
        return Ok((pane, owner));
    }
    if target.contains('/') {
        return Err(Failure::new(
            "usage",
            "a qualified target must contain a terminal ID, not a name",
            "use hc:<machine>/t7 or <name> --machine <machine>",
        ));
    }
    Ok((target.into(), machine.map(String::from)))
}

pub fn screen(pane: &str) -> Option<String> {
    let id = mux::TerminalId::parse(pane)?;
    mux::current().ok()?.read(&id, Lines::Visible).ok()
}

/// Fresh registry publications supply remote hc agents absent from the local terminal list.
pub fn add_registry_hc(snapshots: &mut Vec<Snapshot>, view: Option<&vega_registry::View>) {
    let Some(view) = view else {
        return;
    };
    let local = vega_registry::token(&st::post_host().to_lowercase());
    for (host, a) in view.agents() {
        if host == local || a["backend"] != "hc" || a["schema"] != 2 {
            continue;
        }
        let Some(pane) = a["pane"].as_str().filter(|p| vega_herdr::pane::is_hc_id(p)) else {
            continue;
        };
        let index = snapshots.iter().position(|s| {
            s.machine
                .as_deref()
                .is_some_and(|m| vega_registry::token(&m.to_lowercase()) == host)
        });
        let index = index.unwrap_or_else(|| {
            snapshots.push(Snapshot {
                machine: Some(host.clone()),
                agents: vec![],
                workspaces: vec![],
                tabs: vec![],
            });
            snapshots.len() - 1
        });
        let snapshot = &mut snapshots[index];
        if snapshot
            .agents
            .iter()
            .any(|existing| existing["pane_id"] == pane)
        {
            continue;
        }
        snapshot.agents.push(serde_json::json!({
            "pane_id":pane,"backend":"hc","name":a["name"],
            "agent":a["kind"],"agent_status":a["status"],"cwd":a["cwd"]
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scope_keeps_lenient_hc_targets_and_separate_owner() {
        for target in ["io/t7.", "`io/t7`", "(`hc:io/t7`).", "ask `io/t7`."] {
            assert_eq!(
                scope(target, None).unwrap(),
                ("hc:t7".into(), Some("io".into())),
                "{target}"
            );
            assert_eq!(scope(target, Some("other")).unwrap_err().code, "usage");
        }
    }

    #[test]
    fn fresh_registry_hc_agents_reach_remote_project_inventory() {
        use serde_json::json;
        use vega_registry::{agent_key, beat_key, View};
        let mut view = View::default();
        view.entries
            .insert(beat_key("io"), json!({"at":unix_now()}));
        view.entries.insert(beat_key("stale"), json!({"at":0}));
        let a = json!({"schema":2,"backend":"hc","pane":"t9","name":"remote-worker","kind":"codex","status":"idle","project":"github.com/example/project","cwd":"/remote/never/local"});
        for host in ["io", "stale"] {
            view.entries.insert(agent_key(host, "t9"), a.clone());
        }
        let mut snapshots = vec![Snapshot {
            machine: Some("io".into()),
            agents: vec![],
            workspaces: vec![],
            tabs: vec![],
        }];
        add_registry_hc(&mut snapshots, Some(&view));
        add_registry_hc(&mut snapshots, Some(&view));
        assert_eq!(snapshots.len(), 1);
        let snapshot = &snapshots[0];
        assert_eq!(snapshot.agents.len(), 1);
        let agent = &snapshot.agents[0];
        assert_eq!(agent["pane_id"], "t9");
        assert_eq!(agent["agent"], "codex");
        assert!(remote_in_project(
            Some(&view),
            "io",
            str_of(agent, "pane_id"),
            "github.com/example/project"
        ));
        assert!(!remote_in_project(
            Some(&view),
            "io",
            "t9",
            "github.com/example/other"
        ));
        assert_eq!(agent["cwd"], "/remote/never/local");
        let mut hc_only = vec![];
        add_registry_hc(&mut hc_only, Some(&view));
        assert_eq!(hc_only.len(), 1);
        assert_eq!(hc_only[0].machine.as_deref(), Some("io"));
    }
}
