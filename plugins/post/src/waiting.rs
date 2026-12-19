//! Waiting episodes belong to vegad. The UI supplies only the focus fact.
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::time::Duration;
use vega_herdr::mux::{inventory::Published, Exec, Terminal, TerminalId};

type Key = (String, String, String);
#[derive(Default)]
struct Episode {
    initial_seen: Option<f64>,
    initial_turn: Option<u64>,
    viewed: Option<f64>,
    busy: bool,
    cleared: bool,
    failed: bool,
    generation: u64,
}
pub(super) struct Dismissal {
    key: Key,
    generation: u64,
}
#[derive(Default)]
pub(super) struct Waiting {
    episodes: BTreeMap<Key, Episode>,
    focused: BTreeMap<String, u64>,
    pending: VecDeque<Dismissal>,
    generation: u64,
}
impl Waiting {
    pub fn reset(&mut self) {
        self.episodes.clear();
        self.focused.clear();
        self.pending.clear();
    }
    pub fn viewed(&mut self, params: &Value, now: u64) -> Result<Value, vega_api::ApiError> {
        let terminal = params["terminal"]
            .as_str()
            .and_then(TerminalId::parse)
            .ok_or_else(|| crate::ui_registry::invalid("viewed requires a mux terminal address"))?;
        let at = params["at"]
            .as_u64()
            .filter(|at| *at <= now.saturating_add(30_000))
            .ok_or_else(|| {
                crate::ui_registry::invalid(
                    "viewed requires at as Unix milliseconds, at most 30 s ahead",
                )
            })?;
        if now.saturating_sub(at) <= 15_000 && self.focused.len() < 128 {
            self.focused.insert(terminal.local_on(&vega_herdr::state::post_host()).record_address(), at);
        }
        Ok(json!({"ok":true}))
    }

    // Called only by the demanded fast worker. No mux calls or process starts.
    pub fn tick(&mut self, data: &mut Value, terminals: &[Terminal], now: u64) {
        let all: BTreeMap<_, _> = terminals
            .iter()
            .filter(|t| !t.meta.contains_key("vega.window"))
            .map(|t| (t.id.local_on(&vega_herdr::state::post_host()).record_address(), t))
            .collect();
        let mut active = BTreeSet::new();
        for row in data["attention"]["rows"]
            .as_array_mut()
            .into_iter()
            .flatten()
        {
            if now / 1000 > row["at"].as_u64().unwrap_or(0).saturating_add(60) {
                continue;
            }
            let project = row["project"].as_str().unwrap_or("").to_owned();
            let machine = row["machine"].as_str().unwrap_or("").to_owned();
            let mut cleared = 0;
            if let Some(panes) = row["waiting_panes"].as_array_mut() {
                panes.retain(|w| {
                    let Some(pane) = w["pane"].as_str() else {
                        return true;
                    };
                    let key = (project.clone(), machine.clone(), pane.to_owned());
                    let address = pane.strip_prefix("hc:").unwrap_or(pane);
                    let term = all.get(address);
                    // The badge can arrive before labels. The strict inbox-only
                    // relay carries only display fields, so also check the role.
                    if w["uac"] == true
                        || term.is_some_and(|t| t.meta.get("vega.role").is_some_and(|v| v == "uac"))
                    {
                        return true;
                    }
                    active.insert(key.clone());
                    let seen = term
                        .and_then(|t| t.meta.get("herdr.seen"))
                        .and_then(|s| {
                            if s.trim().is_empty() {
                                Some(0.0)
                            } else {
                                s.trim().parse::<f64>().ok()
                            }
                        })
                        .filter(|s| s.is_finite());
                    let turn = term.and_then(|t| t.agent.as_ref()).map(|a| a.turn);
                    let e = self.episodes.entry(key.clone()).or_insert_with(|| {
                        self.generation += 1;
                        Episode {
                            initial_seen: seen,
                            initial_turn: turn,
                            generation: self.generation,
                            ..Default::default()
                        }
                    });
                    if e.cleared {
                        cleared += 1;
                        return false;
                    }
                    if e.busy
                        || term.is_none()
                        || !matches!(w["attention"].as_str(), Some("silent" | "asking"))
                    {
                        return true;
                    }
                    e.initial_turn = e.initial_turn.or(turn);
                    if let (Some(seen), Some(turn), Some(initial)) = (seen, turn, e.initial_turn) {
                        let focused = self
                            .focused
                            .get(address)
                            .is_some_and(|at| now.saturating_sub(*at) <= 15_000);
                        if e.viewed.is_none()
                            && seen >= initial as f64
                            && (focused && seen >= turn as f64
                                || e.initial_seen.is_none_or(|old| seen > old))
                        {
                            e.viewed = Some(seen);
                        }
                    }
                    if turn
                        .zip(e.viewed)
                        .is_some_and(|(turn, viewed)| turn as f64 > viewed)
                        && !e.failed
                    {
                        e.busy = true;
                        self.pending.push_back(Dismissal {
                            key,
                            generation: e.generation,
                        });
                    }
                    true
                });
            }
            if cleared > 0 {
                row["waiting"] =
                    json!(row["waiting"].as_u64().unwrap_or(0).saturating_sub(cleared));
            }
        }
        self.episodes.retain(|key, _| active.contains(key));
        self.pending.retain(|a| {
            self.episodes
                .get(&a.key)
                .is_some_and(|e| e.generation == a.generation)
        });
        self.focused.clear();
    }
    pub fn next(&mut self) -> Option<Dismissal> {
        self.pending.pop_front()
    }
    pub fn complete(&mut self, action: &Dismissal, ok: bool) {
        if let Some(e) = self
            .episodes
            .get_mut(&action.key)
            .filter(|e| e.generation == action.generation)
        {
            e.busy = false;
            e.cleared = ok;
            e.failed = !ok;
        }
    }
}

impl Dismissal {
    pub fn run(&self) -> Result<(), String> {
        let (_, machine, pane) = &self.key;
        if machine.is_empty() {
            // Same parent-record resolution and mutation as `vega mux dismiss`.
            let want = pane.strip_prefix("hc:").unwrap_or(pane);
            let children = vega_herdr::state::children();
            let hits: Vec<_> = children
                .iter()
                .filter(|c| c.pane.strip_prefix("hc:").unwrap_or(&c.pane) == want)
                .collect();
            let [child] = hits.as_slice() else {
                return Err("waiting pane has no unique parent record".into());
            };
            vega_herdr::state::dismiss(child.machine.as_deref(), &child.pane);
            return Ok(());
        }
        // An action on a mirrored badge belongs on the parent record's host.
        // Only a selected dismissal starts this bounded remote command.
        let target = pane
            .strip_prefix(&format!("hc:{machine}/"))
            .map(|p| format!("hc:{p}"))
            .unwrap_or_else(|| pane.clone());
        let result = vega_herdr::mux::current()
            .and_then(|mux| {
                mux.exec(
                    Some(machine),
                    &Exec {
                        argv: vec!["vega".into(), "mux".into(), "dismiss".into(), target],
                        timeout: Duration::from_secs(4),
                        ..Default::default()
                    },
                )
            })
            .map_err(|e| e.message)?;
        if result.code == Some(0) && result.signal.is_none() && !result.timed_out {
            Ok(())
        } else {
            Err("remote waiting dismiss failed; use explicit dismiss to retry".into())
        }
    }
}

pub(super) fn terminals(inventory: &Published) -> Option<Vec<Terminal>> {
    let view = inventory.read();
    if !view.connected
        || view
            .observed
            .is_none_or(|at| at.elapsed() > Duration::from_secs(15))
    {
        return None;
    }
    view.snapshot.map(|snapshot| snapshot.terminals.clone())
}

#[cfg(test)]
#[path = "waiting_test.rs"]
mod tests;
