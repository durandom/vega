//! `vega mux next`: focus the agent that has waited longest for the Slayer,
//! on any host (docs/design/mux-next.md, vega-lhc.145).
//!
//! The queue is vegad's waiting ledger (vega_herdr::waiting): this host's
//! from its file, the other hosts' from the registry. herdr-app focuses the
//! terminal, also one on a saved machine.

use std::time::Duration;

use serde_json::Value;
use vega_herdr::mux::{self, Machine, State, TerminalId};
use vega_herdr::pane;
use vega_herdr::waiting::{self, Candidate};
use vega_herdr::{agent_name, Failure};

/// Statuses `--status` accepts.
pub const STATUSES: [&str; 2] = ["done", "blocked"];

/// Other hosts' waiters from the registry, and the stderr warning when it is
/// unreadable. An inbox-only host skips the read by design: no warning.
fn registry_waiting(
    read: Result<vega_registry::View, String>,
) -> (Vec<waiting::Candidate>, Option<String>) {
    match read {
        Ok(view) => (view.waiting(), None),
        Err(why) if why == vega_registry::INBOX_ONLY_OFF => (Vec::new(), None),
        Err(why) => (
            Vec::new(),
            Some(format!("warning: registry: {why}; this host's agents only")),
        ),
    }
}

pub fn run(statuses: &[String]) -> Result<(), Failure> {
    let mut agents: Vec<Value> = Vec::new();
    let mux = mux::current()?;
    if let Ok(list) = mux.list() {
        agents.extend(
            list.iter()
                .filter(|t| t.state == State::Live && t.id.machine.is_none())
                .map(crate::backend::agent_view),
        );
    }
    let (registry, warning) =
        registry_waiting(vega_registry::read_blocking_cli(Duration::from_secs(3)));
    if let Some(w) = warning {
        eprintln!("{w}");
    }
    let (here, mut all) = candidates(&waiting::read(), &agents, registry);
    // A waiter with a pre-hc pane id is a stale row: never focused.
    all.retain(|c| pane::parse(&c.pane).is_some());
    let Some(c) = waiting::pick(&all, statuses) else {
        let what = statuses.join(" or ");
        println!("none: no {what} agent waits");
        return Ok(());
    };
    let age = age(now_ms().saturating_sub(c.since) / 1000);
    // Unnamed agents read `-`.
    let label = match c.name.as_str() {
        "" | "-" => &c.pane,
        n => n,
    };
    let target = if c.host == here {
        c.pane.clone()
    } else {
        let machines = mux.machines()?;
        let m = machine_for(&c.host, &machines).ok_or_else(|| {
            Failure::new(
                "unknown_machine",
                "waiting host has no saved machine",
                "configure the machine before focusing it",
            )
        })?;
        format!("{m}/{}", c.pane)
    };
    let id = TerminalId::parse(&target).expect("validated waiting terminal");
    vega_herdr::ui::api::focus(&id)?;
    let _ = vega_herdr::ui::api::toast(label, &format!("{} on {} for {age}", c.status, c.host));
    println!(
        "focused {} ({label}) on {}: {} for {age}",
        c.pane, c.host, c.status
    );
    Ok(())
}
/// Merge local waiters with other hosts' registry entries using mail identity.
fn candidates(
    ledger: &waiting::Ledger,
    agents: &[Value],
    registry: Vec<Candidate>,
) -> (String, Vec<Candidate>) {
    let here = vega_herdr::state::post_host();
    let registry_host = vega_registry::token(&here);
    let mut all = local_candidates(&here, ledger, agents);
    all.extend(registry.into_iter().filter(|c| c.host != registry_host));
    (here, all)
}

/// This host's waiting panes that hc still lists, named as hc names
/// them. Without an agent list (hc away) the ledger stands as it is.
fn local_candidates(host: &str, ledger: &waiting::Ledger, agents: &[Value]) -> Vec<Candidate> {
    ledger
        .panes
        .iter()
        .filter_map(|(p, w)| {
            let agent = agents.iter().find(|a| a["pane_id"] == p.as_str());
            if agent.is_none() && !agents.is_empty() {
                return None;
            }
            Some(Candidate {
                host: host.into(),
                pane: p.clone(),
                name: agent.map(agent_name).unwrap_or_default().into(),
                status: w.status.clone(),
                since: w.since,
            })
        })
        .collect()
}

/// The saved machine label of registry host `host`: a label or ssh target
/// (without `user@` and `:port`) whose token is the host's.
fn machine_for(host: &str, machines: &[Machine]) -> Option<String> {
    let same = |s: &str| vega_registry::token(&s.to_lowercase()) == host;
    machines
        .iter()
        .find(|m| same(&m.name))
        .or_else(|| {
            machines.iter().find(|m| {
                let t = m.target.trim_start_matches("ssh://");
                let t = t.rsplit('@').next().unwrap_or(t);
                same(t.split(':').next().unwrap_or(t))
            })
        })
        .map(|m| m.name.clone())
}

fn now_ms() -> i64 {
    vega_herdr::notes::now_ms() as i64
}

/// `45s`, `25m`, `2h05m`, `3d`.
fn age(secs: i64) -> String {
    let secs = secs.max(0);
    match secs {
        0..60 => format!("{secs}s"),
        60..3600 => format!("{}m", secs / 60),
        3600..172800 => format!("{}h{:02}m", secs / 3600, secs % 3600 / 60),
        _ => format!("{}d", secs / 86400),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn machines_match_by_label_then_ssh_target() {
        let m: Vec<Machine> = [
            ("ganymede", "ganymede"),
            ("io", "io-wsl"),
            ("Build box", "ssh://me@titan:2222"),
        ]
        .into_iter()
        .map(|(name, target)| Machine {
            default_core_id: None,
            name: name.into(),
            target: target.into(),
            host: String::new(),
            via: false,
            state: String::new(),
        })
        .collect();
        assert_eq!(machine_for("ganymede", &m).as_deref(), Some("ganymede"));
        assert_eq!(machine_for("io", &m).as_deref(), Some("io"));
        assert_eq!(machine_for("io-wsl", &m).as_deref(), Some("io"));
        assert_eq!(machine_for("titan", &m).as_deref(), Some("Build box"));
        assert_eq!(machine_for("deimos", &m), None);
        assert_eq!(machine_for("io", &[]), None);
    }

    #[test]
    fn inbox_only_host_skips_the_registry_without_a_warning() {
        let (w, warning) = registry_waiting(Err(vega_registry::INBOX_ONLY_OFF.to_string()));
        assert!(w.is_empty() && warning.is_none());
        let (w, warning) = registry_waiting(Err("registry read timed out".into()));
        assert!(w.is_empty());
        assert_eq!(
            warning.unwrap(),
            "warning: registry: registry read timed out; this host's agents only"
        );
    }

    #[test]
    fn pinned_host_keeps_own_registry_waiters_local() {
        const TEST: &str = "VEGA_NEXT_PINNED_HOST_TEST";
        if std::env::var_os(TEST).is_none() {
            let home = tempfile::tempdir().unwrap();
            let state = home.path().join(".local/state/vega");
            std::fs::create_dir_all(&state).unwrap();
            std::fs::write(
                state.join("vegad.env"),
                "VEGA_POST_HOST=mux:pinned-fixture\n",
            )
            .unwrap();
            let out = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "next::tests::pinned_host_keeps_own_registry_waiters_local",
                    "--nocapture",
                ])
                .env(TEST, "1")
                .env("HOME", home.path())
                .env_remove("XDG_STATE_HOME")
                .env_remove("VEGA_POST_HOST")
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            return;
        }
        let mut ledger = waiting::Ledger::default();
        ledger.status("w1:p1", "done", 5);
        let own = Candidate {
            host: "mux_pinned-fixture".into(),
            pane: "w1:p1".into(),
            name: "registry copy".into(),
            status: "done".into(),
            since: 1,
        };
        let remote = Candidate {
            host: "another-host".into(),
            pane: "w2:p1".into(),
            name: "remote".into(),
            status: "done".into(),
            since: 10,
        };
        let (here, all) = candidates(&ledger, &[], vec![own, remote]);
        assert_eq!(here, "mux:pinned-fixture");
        assert_eq!(all.len(), 2, "own registry duplicate must be excluded");
        let picked = waiting::pick(&all, &["done".into()]).unwrap();
        assert_eq!(
            picked.host, here,
            "the oldest local waiter must focus locally"
        );
        assert_eq!(picked.pane, "w1:p1");
        assert_eq!(
            picked.since, 5,
            "use the local ledger, not its registry copy"
        );
        assert_eq!(all[1].host, "another-host");
    }

    #[test]
    fn local_candidates_follow_hc_and_carry_names() {
        let mut l = waiting::Ledger::default();
        l.status("w1:p1", "done", 5);
        l.status("w1:p2", "blocked", 6);
        let agents = [json!({"pane_id": "w1:p1", "agent": "claude", "name": "fix"})];
        let c = local_candidates("proteus", &l, &agents);
        assert_eq!(c.len(), 1);
        assert_eq!(
            (c[0].host.as_str(), c[0].pane.as_str(), c[0].since),
            ("proteus", "w1:p1", 5)
        );
        assert_eq!(c[0].name, agent_name(&agents[0]));
        // hc away: the ledger stands.
        assert_eq!(local_candidates("proteus", &l, &[]).len(), 2);
    }

    #[test]
    fn ages_read_short() {
        assert_eq!(age(-3), "0s");
        assert_eq!(age(59), "59s");
        assert_eq!(age(125), "2m");
        assert_eq!(age(3700), "1h01m");
        assert_eq!(age(200_000), "2d");
    }
}
