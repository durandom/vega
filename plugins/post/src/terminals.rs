//! Local discovery and guarded automatic pointer transport.
use serde_json::{json, Value};
use vega_herdr::{
    mux::{self, Guard, State, Terminal, TerminalId},
    Failure,
};

/// Internal pane spelling. Canonical addresses and bare IDs share an inbox.
pub fn bare(pane: &str) -> &str {
    if vega_herdr::pane::is_address(pane) {
        pane.strip_prefix("hc:").unwrap_or(pane)
    } else {
        pane
    }
}

/// Only unqualified IDs belong to the connected core. A local snapshot
/// cannot prove closure of a terminal addressed on another machine.
#[cfg(test)]
pub fn is_local_hc(pane: &str) -> bool {
    TerminalId::parse(pane).is_some_and(|id| id.backend == mux::Backend::Hc && id.machine.is_none())
}

/// Any supported full terminal address, including Rex's backend prefix.
pub fn is_terminal(pane: &str) -> bool {
    TerminalId::parse_target(pane).is_some()
}

/// Snapshot authority belongs only to the configured backend and local owner.
pub fn is_local_terminal(pane: &str) -> bool {
    TerminalId::parse(pane).is_some_and(|id| {
        id.machine.is_none()
            && mux::current().is_ok_and(|mux| mux.backend() == id.backend)
    })
}

pub fn automatic_pointers() -> bool {
    mux::current().is_ok_and(|mux| mux.caps().atomic_idle_send)
}

/// Relay/registry projection of typed inventory. These are vega policy fields,
/// not hc wire terminals; preserve the established consumer/output schema.
pub fn agents(terminals: &[Terminal]) -> Vec<Value> {
    terminals
        .iter()
        .filter(|t| t.id.machine.is_none() && t.state == State::Live)
        .map(|t| {
            json!({
                "pane_id": t.id.record_address(), "backend": t.id.backend.to_string(),
                "address": if t.id.backend == mux::Backend::Hc { t.id.to_string() } else { t.id.on_owner(&vega_herdr::state::post_host()).to_string() }, "name": t.name,
                "agent": t.agent.as_ref().map(|a| a.kind.as_str()).unwrap_or(""),
                "labels": t.meta,
                "agent_status": t.agent.as_ref().map(|a| a.status.as_str()).unwrap_or("unknown"),
                "completion_seq": t.agent.as_ref().map(|a| a.turn),
                "parent": t.parent.as_ref().map(TerminalId::record_address),
                "cwd": t.cwd, "launch_shell": t.launch_shell()
            })
        })
        .collect()
}

/// A local name is a lookup query, never an inbox address. A headless
/// terminal has no UI requirement. Merged inventories can also contain
/// identically named remote terminals or finished local ones.
pub fn local_name(name: &str) -> Result<String, Failure> {
    let gone = || {
        Failure::new(
            "pane_gone",
            format!("no live local terminal is named {name}"),
            "run `vega mux` to list local agents and use an explicit terminal ID",
        )
    };
    // Never reinterpret a malformed address or retired pane as a name.
    if name.is_empty() || name.contains([':', '/']) {
        return Err(gone());
    }
    let mut matching = mux::current()?
        .list_within(crate::reach::WAIT)?
        .into_iter()
        .filter(|t| t.id.machine.is_none() && t.state == State::Live && t.name == name);
    let terminal = matching.next().ok_or_else(gone)?;
    if matching.next().is_some() {
        return Err(Failure::new(
            "ambiguous_agent",
            format!("several local agents are named {name}"),
            "use an explicit terminal ID",
        ));
    }
    Ok(terminal.id.record_address())
}

pub fn hc_list() -> Result<Vec<Value>, Failure> {
    let list = mux::current()?.list()?;
    vega_herdr::resume::record_terminals(&list);
    let mut agents = agents(&list);
    // The herdr-app adapter enriches local projects without UI detection.
    crate::ui_adapter::enrich(&mut agents);
    Ok(agents)
}

/// A failed source is not an empty one.
pub struct Inventory {
    pub hc: Result<Vec<Value>, String>,
}

impl Inventory {
    pub fn read() -> Self {
        Self {
            hc: hc_list().map_err(|e| e.message),
        }
    }

    pub fn agents(&self) -> Vec<Value> {
        self.hc.clone().unwrap_or_default()
    }

    /// Do not renew stale agents as fresh, or delete them, on a source outage.
    pub fn checked(&self) -> Result<Vec<Value>, String> {
        self.hc
            .clone()
            .map_err(|why| format!("hc snapshot unavailable: {why}"))
    }
}

/// Seed native local hc lineage so mail/silent supervision works for children
/// started directly with hc too. Explicit vega adoption always wins. Creation
/// is atomic and does not fabricate a new brief at discovery time.
pub fn native_parents(agents: &[Value]) {
    if !mux::current().is_ok_and(|m| m.caps().native_parent) { return; }
    use std::io::Write;
    for a in agents {
        let Some(pane) = a["pane_id"]
            .as_str()
            .filter(|p| vega_herdr::pane::is_hc_id(p))
        else {
            continue;
        };
        let Some(parent) = a["parent"]
            .as_str()
            .filter(|p| vega_herdr::pane::is_hc_id(p))
        else {
            continue;
        };
        if parent == pane {
            continue;
        }
        let Some(path) = vega_herdr::state::state_file_on("parents", None, pane) else {
            continue;
        };
        let Some(dir) = path.parent() else {
            continue;
        };
        if std::fs::create_dir_all(dir).is_err() {
            continue;
        }
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
        {
            let record = json!({"name":vega_herdr::agent_name(a),"parent":parent,
                "host":vega_herdr::state::post_host(),"backend":"hc","source":"hc"});
            let _ = write!(file, "{record}");
        }
    }
}

/// hc enforces blocked refusal even if status changes after our read. Idle
/// has an atomic guard; done and authorized queued mail use plain send until
/// hc offers an atomic free-state guard (vega-0h4c.17). `unknown_ok`: the
/// caller saw no status for long and read the input box as empty
/// (vega-lhc.257), so an `unknown` terminal takes the line too.
pub fn send_hc(pane: &str, text: &str, queued: bool) -> Result<(), Failure> {
    send_hc_with(pane, text, queued, false)
}

pub fn send_hc_with(pane: &str, text: &str, queued: bool, unknown_ok: bool) -> Result<(), Failure> {
    let pane = bare(pane);
    let mux = mux::current()?;
    if !mux.caps().atomic_idle_send {
        return Err(Failure::new(
            "pointer_unavailable",
            "automatic terminal pointers require guarded idle send",
            "mail stays pending; read it with vega post inbox; use vega mux send --now for explicit input",
        ));
    }
    let id = TerminalId::parse(pane).ok_or_else(|| Failure::new(
        "bad_pane", "invalid terminal address", "use a full mux terminal address",
    ))?;
    let t = mux.get(&id)?;
    let status = t
        .agent
        .as_ref()
        .map(|a| a.status.as_str())
        .unwrap_or("unknown");
    if t.state != State::Live {
        return Err(Failure::new(
            "pane_gone",
            "terminal finished",
            "mail stays pending until closure is confirmed",
        ));
    }
    let Some(guard) = send_guard(status, queued, unknown_ok) else {
        return Err(Failure::new(
            "agent_not_idle",
            format!("{pane} is {status}"),
            "wait for an idle or done terminal",
        ));
    };
    mux.send(&id, text, guard)?;
    Ok(())
}

/// The atomic delivery guard for a terminal status, or None to refuse.
fn send_guard(status: &str, queued: bool, unknown_ok: bool) -> Option<Guard> {
    match status {
        "idle" => Some(Guard::IfIdle),
        "done" => Some(Guard::None),
        "working" if queued => Some(Guard::None),
        "unknown" if unknown_ok => Some(Guard::None),
        _ => None,
    }
}

pub fn prompt(pane: &str, text: &str) -> Result<(), Failure> {
    send_hc(pane, text, true)
}

/// The qualified hc machine name is the registry host by convention.
/// No SSH target, hostname heuristic, or persistent alias mapping participates.
pub fn machine_host(pane: &str) -> Option<String> {
    TerminalId::parse_target(pane)?.machine
}

pub fn mail_target(
    pane: &str,
    host: Option<&str>,
    local: &str,
) -> Result<(String, String), Failure> {
    // Legacy prose normalization applied to machine-qualified hc targets.
    let id = TerminalId::parse(pane).or_else(|| {
        TerminalId::parse_target(pane).filter(|id| id.machine.is_some())
    });
    if let Some(id) = id {
        if let Some(machine) = id.machine.as_deref() {
            if machine != vega_herdr::state::host_token(machine)
                || machine != vega_registry::token(machine)
                || host.is_some_and(|h| h != machine)
            {
                return Err(if id.backend == mux::Backend::Hc {
                    Failure::new("machine_host_mismatch",
                        "an hc machine name must equal its registry host; --host cannot remap it",
                        &format!("hc machine rename {machine} <host>; or address an unqualified terminal with --host <host>"))
                } else {
                    Failure::new("machine_host_mismatch",
                        "a mux machine name must equal its registry host; --host cannot remap it",
                        "use the owner's registry machine name")
                });
            }
        }
        let owner = id.machine.clone().or_else(|| host.map(crate::subject_token)).unwrap_or_else(|| local.into());
        let mut local_id = id;
        local_id.machine = None;
        return Ok((local_id.record_address(), owner));
    }
    Ok((
        bare(pane).into(),
        host.map(crate::subject_token)
            .unwrap_or_else(|| local.into()),
    ))
}

pub fn project_display_name(id: &str) -> String {
    // Local IDs carry the common directory; file IDs carry the source path.
    // In either case `.git` names its parent repository, including gate clones.
    let path = if id.starts_with("file:") || id.starts_with("local:") {
        id.splitn(3, ':').nth(2).unwrap_or(id)
    } else {
        id
    };
    let path = std::path::Path::new(path);
    let repo = if path.file_name().is_some_and(|n| n == ".git") {
        path.parent().unwrap_or(path)
    } else {
        path
    };
    repo.file_name()
        .map(|s| s.to_string_lossy().trim_end_matches(".git").to_string())
        .unwrap_or_else(|| id.to_string())
}

#[cfg(test)]
mod tests {
    use super::send_guard;

    #[test]
    fn rex_addresses_never_count_as_local_hc() {
        assert!(super::is_local_hc("hc:t7"));
        assert!(!super::is_local_hc("hc:io/t7"));
        assert!(!super::is_local_hc("rex:block:12345678-1234-1234-1234-123456789abc"));
    }

    #[test]
    fn unknown_terminals_take_a_line_only_when_the_caller_saw_an_empty_box() {
        assert_eq!(send_guard("idle", false, false), Some(Guard::IfIdle));
        assert_eq!(send_guard("done", false, false), Some(Guard::None));
        assert_eq!(send_guard("working", false, false), None);
        assert_eq!(send_guard("working", true, false), Some(Guard::None));
        assert_eq!(send_guard("unknown", true, false), None, "vega-lhc.257");
        assert_eq!(send_guard("unknown", false, true), Some(Guard::None));
        assert_eq!(send_guard("blocked", true, true), None);
    }

    use super::*;
    #[test]
    fn local_hc_snapshot_uses_foreground_cwd_and_layout_doc_shape() {
        let snapshot = json!({"terminals":[
            {"address":"t2","state":"live","cwd":"/home/user","foreground":{"cwd":"/repo"},"status":{"app":"claude-code","state":"idle"},"labels":{"herdr.space":"sp1"}},
            {"address":"t3","state":"live","cwd":"/home/user","status":null,"labels":{"herdr.space":"sp1","vega.harness":"codex"}},
            {"address":"remote/t1","state":"live","cwd":"/remote"}
        ]});
        let typed: Vec<_> = snapshot["terminals"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| mux::hc::terminal(t).unwrap())
            .collect();
        let mut agents = agents(&typed);
        vega_herdr::ui::herdr_app::apply_spaces(
            &mut agents,
            &json!({"version":1,"value":{"spaces":[{"id":"sp1","name":"vega","folder":"/repo","tabs":[]}]}}),
        );
        assert_eq!(agents.len(), 2);
        assert_eq!(agents[0]["cwd"], "/repo");
        assert_eq!(agents[0]["agent"], "claude");
        assert_eq!(agents[1]["agent"], "codex");
        assert_eq!(agents[1]["space_folder"], "/repo");
    }
    #[test]
    fn hc_targets_pasted_from_prose_keep_the_remote_owner() {
        for target in ["io/t7.", "`io/t7`", "(`hc:io/t7`).", "ask `io/t7`."] {
            assert!(is_terminal(target), "{target}");
            assert_eq!(machine_host(target).as_deref(), Some("io"), "{target}");
            assert_eq!(mail_target(target, None, "here").unwrap(), ("t7".into(), "io".into()), "{target}");
            assert_eq!(mail_target(target, Some("io"), "here").unwrap(), ("t7".into(), "io".into()), "{target}");
            assert_eq!(mail_target(target, Some("other"), "here").unwrap_err().code, "machine_host_mismatch");
        }
        for target in ["t7.", "`hc:t7`"] {
            assert_eq!(mail_target(target, None, "here").unwrap(), (target.into(), "here".into()));
        }
    }

    #[test]
    fn qualified_targets_use_the_machine_host_convention() {
        assert_eq!(
            mail_target("hc:io/t7", None, "here").unwrap(),
            ("t7".into(), "io".into())
        );
        assert!(mail_target("hc:io/t7", Some("receiver"), "here").is_err());
        assert_eq!(
            mail_target("hc:io/t7", Some("io"), "here").unwrap(),
            ("t7".into(), "io".into())
        );
        assert_eq!(
            mail_target("hc:t7", None, "here").unwrap(),
            ("t7".into(), "here".into())
        );
    }

    #[test]
    fn a_failed_snapshot_cannot_delete_or_renew_registry_entries() {
        let down = Inventory {
            hc: Err("down".into()),
        };
        assert_eq!(down.checked().unwrap_err(), "hc snapshot unavailable: down");
        assert!(down.agents().is_empty());
        let up = Inventory {
            hc: Ok(vec![json!({"pane_id":"t1","backend":"hc"})]),
        };
        assert_eq!(up.checked().unwrap().len(), 1);
    }
}
