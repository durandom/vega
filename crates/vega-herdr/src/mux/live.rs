//! Complete, single-host inventory for cleanup decisions. Never use UI snapshots here.
use super::{Exec, Mux, State, Terminal};
use crate::Failure;
use serde::Serialize;
use std::{path::Path, time::Duration};

#[derive(Debug, Serialize)]
pub struct Live {
    pub id: String,
    pub cwd: Option<String>,
    pub launch_cwd: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// Typed details for in-process callers; not part of the wire contract.
    #[serde(skip)]
    pub terminal: Terminal,
}

#[derive(Debug, Serialize)]
pub struct Inventory {
    pub schema: u32,
    pub at: u64,
    pub host: String,
    pub terminals: Vec<Live>,
}

fn bad(message: impl Into<String>) -> Failure {
    Failure::new(
        "live_inventory",
        message,
        "retain worktrees; restore mux connectivity and retry",
    )
}

fn realpath(path: &str) -> Option<String> {
    if !Path::new(path).is_absolute() {
        return None;
    }
    Path::new(path)
        .canonicalize()
        .ok()?
        .to_str()
        .map(str::to_owned)
}

/// Returns every live terminal on one host, including shells. A failed list is an error;
/// an unreadable directory is a null on its row, never a reason to drop the terminal.
pub fn live(machine: Option<&str>) -> Result<Vec<Live>, Failure> {
    collect(super::current()?, machine)
}

fn collect(mux: &dyn Mux, machine: Option<&str>) -> Result<Vec<Live>, Failure> {
    if let Some(machine) = machine {
        if machine.trim().is_empty() {
            return Err(bad("machine must not be empty"));
        }
        crate::hc::check_direction(machine)?;
    }
    let machine = if !mux.caps().merged_inventory {
        if machine.is_some_and(|m| m != crate::state::post_host()) {
            return Err(Failure::new("mux_unavailable", "cleanup inventory must run on the owning host", "run vega mux live --json on that host; retain this checkout until a complete scan succeeds"));
        }
        None
    } else {
        machine
    };
    let terminals: Vec<_> = mux
        .list_for_cleanup()?
        .into_iter()
        .filter(|t| t.state == State::Live && t.id.machine.as_deref() == machine)
        .collect();
    let paths: Vec<_> = terminals
        .iter()
        .flat_map(|t| [t.cwd.as_str(), t.launch_cwd.as_str()])
        .collect();
    let paths = if let Some(machine) = machine {
        // One call on the owning host: never canonicalize remote paths on this machine.
        let output = mux.exec(Some(machine), &Exec {
            argv: vec!["python3".into(), "-c".into(),
                "import json,os,sys\ndef resolve(p):\n try:\n  return os.path.realpath(p) if os.path.isabs(p) and os.path.exists(p) else None\n except OSError:\n  return None\njson.dump([resolve(p) for p in json.load(sys.stdin)],sys.stdout)".into()],
            stdin: Some(serde_json::to_vec(&paths).expect("paths JSON")),
            timeout: Duration::from_secs(5),
        })?;
        if output.code != Some(0) || output.timed_out || output.truncated || output.signal.is_some()
        {
            return Err(bad("remote realpath inventory failed"));
        }
        let resolved: Vec<Option<String>> = serde_json::from_slice(&output.stdout)
            .map_err(|_| bad("invalid remote realpath output"))?;
        if resolved.len() != paths.len() || resolved.iter().flatten().any(|p| !absolute(p)) {
            return Err(bad("incomplete remote realpath output"));
        }
        resolved
    } else {
        paths.into_iter().map(realpath).collect()
    };
    Ok(terminals
        .into_iter()
        .zip(paths.chunks_exact(2))
        .map(|(t, paths)| {
            let agent = t.agent.as_ref().map(|a| a.kind.clone());
            let session = agent.as_deref().and_then(|kind| {
                crate::state::spawn_of_on(machine, &t.id.record_address(), &t.name, kind)
                    .and_then(|r| r.session)
            });
            Live {
                id: if t.id.backend == super::Backend::Rex {
                    t.id.on_owner(&crate::state::post_host()).to_string()
                } else {
                    t.id.address()
                },
                cwd: paths[0].clone(),
                launch_cwd: paths[1].clone(),
                agent,
                session,
                project: t.meta.get("vega.project").cloned(),
                terminal: t,
            }
        })
        .collect())
}

// The owning machine may use Windows paths while this process runs on Unix.
fn absolute(p: &str) -> bool {
    Path::new(p).is_absolute()
        || p.starts_with("\\\\")
        || (p.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
            && p.as_bytes().get(1) == Some(&b':')
            && p.as_bytes()
                .get(2)
                .is_some_and(|c| matches!(c, b'/' | b'\\')))
}

pub fn print(machine: Option<&str>, json: bool) -> Result<(), Failure> {
    let terminals = live(machine)?;
    let inventory = Inventory {
        schema: 1,
        at: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| bad("system clock precedes Unix epoch"))?
            .as_millis() as u64,
        host: machine
            .map(str::to_owned)
            .unwrap_or_else(crate::state::post_host),
        terminals,
    };
    if json {
        println!("{}", serde_json::to_string(&inventory).expect("live JSON"));
    } else {
        println!(
            "terminals: {} live on {}",
            inventory.terminals.len(),
            inventory.host
        );
        for t in inventory.terminals {
            println!("{}\t{}", t.id, t.cwd.as_deref().unwrap_or("unknown"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cwd_null_is_a_row_and_symlinks_resolve() {
        let dir = tempfile::tempdir().unwrap();
        let canonical = dir.path().canonicalize().unwrap();
        assert_eq!(
            realpath(dir.path().to_str().unwrap()),
            Some(canonical.to_str().unwrap().into())
        );
        assert_eq!(realpath(""), None);
        assert_eq!(realpath("/no/such/vega-live-directory"), None);
        #[cfg(unix)]
        {
            let link = dir.path().join("link");
            std::os::unix::fs::symlink(&canonical, &link).unwrap();
            assert_eq!(
                realpath(link.to_str().unwrap()),
                Some(canonical.to_str().unwrap().into())
            );
        }
        let row = Live {
            id: "t1".into(),
            cwd: None,
            launch_cwd: None,
            agent: None,
            session: None,
            project: None,
            terminal: super::super::hc::terminal(
                &serde_json::json!({"address":"t1", "state":"live"}),
            )
            .unwrap(),
        };
        let value = serde_json::to_value(row).unwrap();
        assert!(value["cwd"].is_null());
        assert_eq!(value["id"], "t1");
    }
}
