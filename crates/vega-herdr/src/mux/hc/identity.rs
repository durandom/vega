//! Caller lookup for commands needing a verified agent identity when a
//! tool shell has lost HC_TERMINAL_ID. Ordinary mux lookups stay cheap.
use super::{Backend, Hc, Mux, State, Terminal, TerminalId};
use crate::Failure;

fn uncertain(reason: &str) -> Failure {
    Failure::new(
        "terminal_identity",
        reason,
        "retry from the original hc terminal with its context intact",
    )
}

/// Caller first, then its parents. Never identify a process by a matching
/// name, session label, a remote PID or a PID shared by two candidates.
fn nearest(ts: &[Terminal], chain: &[u32]) -> Result<Option<(TerminalId, u32)>, Failure> {
    for &pid in chain.iter().filter(|&&p| p > 1) {
        let mut matches = ts.iter().filter(|t| {
            t.id.backend == Backend::Hc
                && t.id.machine.is_none()
                && t.state == State::Live
                && t.pids.contains(&pid)
        });
        if let Some(t) = matches.next() {
            if matches.next().is_some() {
                return Err(uncertain("multiple local terminals match this process"));
            }
            return Ok(Some((t.id.clone(), pid)));
        }
    }
    Ok(None)
}

fn core_name(name: &str) -> bool {
    matches!(
        std::path::Path::new(name)
            .file_name()
            .and_then(|s| s.to_str()),
        Some("hc" | "hc.exe" | "herdr-core" | "herdr-core.exe")
    )
}

fn hosted(chain: &[u32]) -> bool {
    crate::comm_names(chain.iter())
        .iter()
        .any(|(_, name)| core_name(name))
}

pub(super) fn discover(hc: &Hc) -> Result<Option<TerminalId>, Failure> {
    let table = crate::process_table()?;
    let chain = crate::ancestors(&table, std::process::id());
    // Avoid starting an hc client on an ordinary unhosted shell. Hints
    // authorize only a lookup: the PID chain below is still mandatory.
    let agent = [
        "CODEX_THREAD_ID",
        "CLAUDE_CODE_SESSION_ID",
        "PI_SESSION_ID",
        "HC_TERMINAL_SOCKET",
        "HC_SCOPE",
    ]
    .iter()
    .any(|key| std::env::var_os(key).is_some_and(|s| !s.is_empty()));
    let client = std::cell::LazyCell::new(|| {
        crate::container_client(&table, &chain).map(|pid| crate::ancestors(&table, pid))
    });
    if !agent && !hosted(&chain) && !client.as_deref().is_some_and(hosted) {
        return Ok(None);
    }
    let rows = hc.list()?;
    let mut found = nearest(&rows, &chain)?;
    if found.is_none() {
        if let Some(client) = client.as_deref() {
            found = nearest(&rows, client)?;
        }
    }
    let Some((id, pid)) = found else {
        return Ok(None);
    };
    // A terminal can exit between the snapshot and the point of use.
    let fresh = hc.get_within(&id, crate::DAEMON_CALL_TIMEOUT)?;
    if fresh.id != id || fresh.state != State::Live || !fresh.pids.contains(&pid) {
        return Err(uncertain("matching terminal changed during lookup"));
    }
    Ok(Some(id))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn row(id: &str, state: &str, pid: u32) -> Terminal {
        super::super::terminal(&serde_json::json!({"state":state,"address":id,"pid":pid})).unwrap()
    }
    #[test]
    fn core_executable_names_are_only_lookup_hints() {
        for name in ["hc", "herdr-core", "hc.exe", "herdr-core.exe"] {
            assert!(core_name(name));
        }
        assert!(core_name(
            std::path::Path::new("bin")
                .join("herdr-core")
                .to_str()
                .unwrap()
        ));
        assert!(!core_name("hc-other"));
    }

    #[test]
    fn closest_live_local_ancestor_wins_and_ties_are_refused() {
        let mut rows = vec![
            row("peer/t1", "live", 90),
            row("t2", "finished", 90),
            row("t3", "live", 70),
            row("t4", "live", 80),
            row("t5", "live", 1),
        ];
        assert!(nearest(&rows, &[90, 1]).unwrap().is_none());
        let (id, pid) = nearest(&rows, &[90, 80, 70]).unwrap().unwrap();
        assert_eq!((id.address(), pid), ("t4".into(), 80));
        rows.push(row("t6", "live", 80));
        assert_eq!(
            nearest(&rows, &[90, 80, 70]).unwrap_err().code,
            "terminal_identity"
        );
    }
}
