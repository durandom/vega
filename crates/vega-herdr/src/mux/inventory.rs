//! UI read contract: the CLI snapshot and vegad's atomic, event-driven snapshots.
use super::{Event, State, Terminal, TerminalId};
use crate::{platform, Failure};
use serde::Serialize;
use std::{collections::BTreeMap, fs, path::PathBuf, sync::mpsc, time::Duration};

#[derive(Serialize)]
pub struct Snapshot {
    pub schema: u32,
    pub at: u64,
    pub stream: Option<PathBuf>,
    pub terminals: Vec<Terminal>,
}

pub fn path() -> Option<PathBuf> {
    platform::state_home().map(|p| p.join("vega/mux/inventory.json"))
}

pub fn snapshot(terminals: Vec<Terminal>) -> Snapshot {
    Snapshot {
        schema: 1,
        at: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64,
        stream: path(),
        terminals,
    }
}

pub fn print(json: bool) -> Result<(), Failure> {
    let view = snapshot(super::current()?.list()?);
    if json {
        println!("{}", serde_json::to_string(&view).expect("inventory JSON"));
    } else {
        println!("terminals: {}", view.terminals.len());
        for t in view.terminals {
            println!(
                "{}\t{}\t{}",
                t.id,
                if t.state == State::Live {
                    "live"
                } else {
                    "finished"
                },
                t.name
            );
        }
    }
    Ok(())
}

#[derive(Default)]
struct Inventory(BTreeMap<TerminalId, Terminal>);
impl Inventory {
    fn apply(&mut self, event: Event) -> bool {
        match event {
            Event::Snapshot(ts) => self.0 = ts.into_iter().map(|t| (t.id.clone(), t)).collect(),
            Event::Created(t) | Event::Changed(t) | Event::Finished(t) => {
                self.0.insert(t.id.clone(), t);
            }
            Event::Removed(id) => {
                self.0.remove(&id);
            }
            Event::Missed => {
                self.0.clear();
                return false;
            }
            Event::Heartbeat => (),
        }
        true
    }
    fn publish(&self) -> Result<(), Box<dyn std::error::Error>> {
        let view = snapshot(self.0.values().cloned().collect());
        let path = view.stream.as_ref().ok_or("no state home")?;
        fs::create_dir_all(path.parent().expect("inventory directory"))?;
        let tmp = path.with_extension(format!("tmp-{}", std::process::id()));
        fs::write(&tmp, serde_json::to_vec(&view)?)?;
        platform::replace(&tmp, path)?;
        Ok(())
    }
}

/// The relay owns this lifetime. No UI detection or native_sidebar policy lives here.
pub fn start() -> mpsc::Sender<()> {
    let (lifetime, stop) = mpsc::channel();
    std::thread::spawn(move || {
        let mut inventory = Inventory::default();
        loop {
            if stop.try_recv() != Err(mpsc::TryRecvError::Empty) {
                break;
            }
            let Ok(mux) = super::current() else {
                break;
            };
            if let Ok(mut events) = mux.events() {
                loop {
                    if stop.try_recv() != Err(mpsc::TryRecvError::Empty) {
                        return;
                    }
                    match events.next(Duration::from_secs(2)) {
                        Ok(Some(event)) => {
                            if !inventory.apply(event) {
                                break;
                            }
                            let _ = inventory.publish();
                        }
                        Ok(None) => continue,
                        _ => break,
                    }
                }
            }
            // A disconnected stream cannot keep stale terminals alive forever. Retry
            // through list and reconnect; transport calls are bounded by the relay.
            if let Ok(ts) = mux.list() {
                inventory.apply(Event::Snapshot(ts));
                let _ = inventory.publish();
            }
            if stop.recv_timeout(Duration::from_secs(3)) != Err(mpsc::RecvTimeoutError::Timeout) {
                break;
            }
        }
    });
    lifetime
}

pub fn run(
    json: bool,
    keep: bool,
    name: Option<String>,
    cwd: Option<String>,
    meta: Vec<String>,
    argv: Vec<String>,
    machine: Option<String>,
) -> Result<(), Failure> {
    let mut metadata = BTreeMap::new();
    for item in meta {
        let (key, value) = item
            .split_once('=')
            .filter(|(k, _)| !k.is_empty())
            .ok_or_else(|| {
                Failure::new(
                    "usage",
                    "metadata must be KEY=VALUE",
                    "use --meta vega.window=console",
                )
            })?;
        metadata.insert(key.to_owned(), value.to_owned());
    }
    if let Some(machine) = &machine {
        crate::paused::check(machine)?;
    }
    let terminal = super::current()?.spawn(&super::Spawn {
        name,
        cwd,
        argv,
        meta: metadata,
        keep,
        machine,
        ..Default::default()
    })?;
    if json {
        println!(
            "{}",
            serde_json::to_string(&terminal).expect("terminal JSON")
        );
    } else {
        println!("terminal: {}", terminal.id);
    }
    Ok(())
}

pub fn kill(target: &str) -> Result<(), Failure> {
    let mux = super::current()?;
    let t = mux.resolve(target, None)?;
    mux.kill(&t.id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn terminal(address: &str) -> Terminal {
        super::super::hc::terminal(&json!({"address":address,"state":"live"})).unwrap()
    }
    #[test]
    fn complete_inventory_preserves_remote_and_finished_terminals_and_resets_after_missed() {
        let mut inventory = Inventory::default();
        inventory.apply(Event::Snapshot(vec![terminal("t1"), terminal("io/t1")]));
        let mut t = terminal("io/t1");
        t.meta.insert("vega.project-id".into(), "my/project".into());
        t.parent = Some(terminal("io/t2").id);
        t.state = State::Finished { exit_code: Some(0) };
        inventory.apply(Event::Finished(t.clone()));
        assert_eq!(inventory.0.get(&t.id), Some(&t));
        inventory.apply(Event::Removed(terminal("t1").id));
        assert_eq!(inventory.0.len(), 1);
        assert!(!inventory.apply(Event::Missed));
        assert!(inventory.0.is_empty());
        inventory.apply(Event::Snapshot(vec![terminal("t3")]));
        let value = serde_json::to_value(snapshot(inventory.0.into_values().collect())).unwrap();
        assert_eq!(value["schema"], 1);
        assert_eq!(value["terminals"][0]["id"]["id"], "t3");
        assert!(value["terminals"][0].get("labels").is_none());
    }
}
