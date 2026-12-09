//! Identity and inventory from hc.
use super::*;
use vega_herdr::hc::{hc_local, own_terminal};
use vega_herdr::pane::parse;

pub fn identity() -> Result<Me, Failure> {
    let terminal = own_terminal()?;
    let a = terminal.agent()?;
    Ok(Me {
        pane: terminal.pane().into(),
        workspace: String::new(),
        agent: str_of(&a, "kind").into(),
        program: str_of(&a, "kind").into(),
        cwd: str_of(&a, "cwd").into(),
    })
}

fn normalize(t: &Value) -> Value {
    let kind = match t["status"]["app"].as_str().unwrap_or("") {
        "claude-code" => "claude",
        k => k,
    };
    serde_json::json!({"pane_id":t["address"], "backend":"hc", "name":t["name"],
        "agent":kind, "agent_status":t["status"]["state"],
        "cwd":t["foreground"]["cwd"].as_str().or(t["cwd"].as_str()).unwrap_or("")})
}

pub fn local() -> Result<Snapshot, Failure> {
    let agents = vega_herdr::hc::terminal_list()?["terminals"]
        .as_array()
        .map(|rows| {
            rows.iter()
                .filter(|t| {
                    t["state"] == "live"
                        && t["address"]
                            .as_str()
                            .is_some_and(vega_herdr::pane::is_hc_id)
                })
                .map(normalize)
                .collect::<Vec<_>>()
        })
        .ok_or_else(|| {
            Failure::new(
                "hc_bad_output",
                "terminal.list has no terminals list",
                "check hc --version",
            )
        })?;
    Ok(Snapshot {
        machine: None,
        agents,
        workspaces: vec![],
        tabs: vec![],
    })
}

/// A remote machine's terminals. hc's own `terminal.list` already carries every connected machine's
/// terminals as `machine/tN`, so one local call answers for all of them.
pub fn remote(machine: &str) -> Result<Snapshot, Failure> {
    let v = vega_herdr::hc::terminal_list()?;
    let prefix = format!("{machine}/");
    let agents = v["terminals"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|t| t["state"] == "live")
        .filter_map(|t| {
            let local = t["address"].as_str()?.strip_prefix(&prefix)?;
            let mut a = normalize(t);
            a["pane_id"] = local.into();
            Some(a)
        })
        .collect();
    Ok(Snapshot {
        machine: Some(machine.to_string()),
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
    let target = target.strip_prefix("hc:").unwrap_or(target);
    let target = match machine {
        Some(m) if !target.contains('/') => format!("{m}/{target}"),
        _ => target.into(),
    };
    let t = hc_local(&["get", &target])?;
    let mut a = normalize(&t);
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
    if let Some(p) = parse(target) {
        if let (Some(a), Some(b)) = (p.machine.as_deref(), machine) {
            if a != b {
                return Err(Failure::new(
                    "usage",
                    "target and --machine name different machines",
                    "use one machine for the target",
                ));
            }
        }
        return Ok((
            format!("hc:{}", p.pane),
            p.machine.or_else(|| machine.map(String::from)),
        ));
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
    parse(pane)?;
    hc_local(&["read", "--lines", "0", pane]).ok()?["text"]
        .as_str()
        .map(String::from)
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
