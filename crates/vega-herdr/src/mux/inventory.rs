//! UI read contract: the CLI snapshot and vegad's atomic, event-driven snapshots.
use super::{Event, State, Terminal, TerminalId};
use crate::{platform, Failure};
use serde::Serialize;
use std::{
    collections::BTreeMap,
    fs,
    hash::{Hash, Hasher},
    path::{Path, PathBuf},
    sync::{mpsc, Arc, RwLock},
    time::{Duration, Instant},
};

/// Material changes are written at most this often; spinner frames are not material.
const MIN_WRITE_GAP: Duration = Duration::from_secs(2);
/// The tiny revision file is refreshed this often so readers can tell a live worker.
const HEARTBEAT: Duration = Duration::from_secs(5);

#[derive(Serialize)]
pub struct Snapshot {
    pub schema: u32,
    pub at: u64,
    /// Changes only on a material change; readers compare it instead of the terminals.
    pub rev: String,
    pub stream: Option<PathBuf>,
    pub terminals: Vec<Terminal>,
}

/// The one producer shares its last published view with local API readers.
#[derive(Clone, Default)]
pub struct Published(Arc<RwLock<Publication>>);

#[derive(Clone, Default)]
pub struct Publication {
    pub snapshot: Option<Arc<Snapshot>>,
    pub observed: Option<Instant>,
    pub connected: bool,
}

impl Published {
    pub fn read(&self) -> Publication {
        self.0.read().expect("inventory publication").clone()
    }

    fn observe(&self, connected: bool) {
        let mut p = self.0.write().expect("inventory publication");
        p.connected = connected;
        if connected {
            p.observed = Some(Instant::now());
        }
    }

    /// Replaces the view from the inventory producer; never performs client I/O.
    pub fn publish(&self, view: Snapshot) {
        self.0.write().expect("inventory publication").snapshot = Some(Arc::new(view));
    }
}

pub fn path() -> Option<PathBuf> {
    platform::state_home().map(|p| p.join("vega/mux/inventory.json"))
}

/// `{rev, at}` of the last published snapshot, rewritten on every heartbeat.
pub fn rev_path(inventory: &Path) -> PathBuf {
    inventory.with_file_name("inventory.rev")
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

/// New Rex publications carry the owner; hc keeps its established snapshot spelling.
fn qualified(mut terminals: Vec<Terminal>) -> Vec<Terminal> {
    let owner = crate::state::post_host();
    for t in &mut terminals {
        if t.id.backend == super::Backend::Rex {
            t.id = t.id.on_owner(&owner);
            if let Some(parent) = &mut t.parent {
                *parent = parent.on_owner(&owner);
            }
        }
    }
    terminals
}

pub fn snapshot(terminals: Vec<Terminal>) -> Snapshot {
    let terminals = qualified(terminals);
    Snapshot {
        schema: 1,
        at: now_ms(),
        rev: format!("{:016x}", material_key(&terminals)),
        stream: path(),
        terminals,
    }
}

/// Agent harnesses animate their title with spinner glyphs; a frame is no change.
fn steady_title(title: &str) -> &str {
    title.trim_start_matches(|c: char| {
        ('\u{2800}'..='\u{28ff}').contains(&c)
            || "✳✶✻✽✢·*◐◓◑◒◴◷◶◵|/\\-".contains(c)
            || c.is_whitespace()
    })
}

/// A stable key over everything a reader shows, except volatile title frames.
fn material_key(terminals: &[Terminal]) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for t in terminals {
        let mut t = t.clone();
        t.title = steady_title(&t.title).to_owned();
        serde_json::to_string(&t).unwrap_or_default().hash(&mut h);
    }
    h.finish()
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

/// The terminals, and whether a full snapshot has arrived since the last reset.
#[derive(Default)]
struct Inventory(BTreeMap<TerminalId, Terminal>, bool);

/// Decides when vegad rewrites the snapshot: only on a material change, at most
/// every MIN_WRITE_GAP, with a cheap revision heartbeat in between.
#[derive(Default)]
struct Writer {
    shared: Published,
    published: Option<u64>,
    last_write: Option<Instant>,
    last_beat: Option<Instant>,
    statusline: super::statusline::Projector,
    last_statusline_write: Option<Instant>,
}
impl Writer {
    /// How long until a pending change may be written; None when nothing is pending.
    fn due(&self, key: u64, now: Instant) -> Option<Duration> {
        (self.published != Some(key)).then(|| {
            self.last_write
                .map_or(Duration::ZERO, |w| MIN_WRITE_GAP.saturating_sub(now - w))
        })
    }
    fn statusline_due(
        &self,
        next: &BTreeMap<String, super::statusline::TerminalFacts>,
        now: Instant,
    ) -> Option<Duration> {
        self.statusline.changed(next).then(|| {
            self.last_statusline_write
                .map_or(Duration::ZERO, |w| MIN_WRITE_GAP.saturating_sub(now - w))
        })
    }
    /// Writes what is due; returns how long the caller may wait for the next event.
    fn tick(&mut self, inventory: &Inventory, path: &Path, now: Instant) -> Duration {
        if !inventory.1 {
            // Never publish a partial inventory before the first snapshot.
            return MIN_WRITE_GAP;
        }
        self.shared.observe(true);
        let terminals = qualified(inventory.terminals());
        let owner = crate::state::post_host();
        let sl_terminals = super::statusline::build_terminals(
            &terminals,
            &owner,
            &super::statusline::current_overlay(),
        );
        if self.statusline_due(&sl_terminals, now) == Some(Duration::ZERO) {
            let sl_path = super::statusline::sibling_of_inventory(path);
            if self
                .statusline
                .write_if_changed(&sl_path, sl_terminals.clone())
            {
                self.last_statusline_write = Some(now);
            }
        }
        let key = material_key(&terminals);
        match self.due(key, now) {
            Some(d) if d.is_zero() => {
                if let Ok(view) = publish(path, terminals, key) {
                    self.shared.publish(view);
                    self.published = Some(key);
                    self.last_write = Some(now);
                    self.last_beat = Some(now);
                }
            }
            _ if self.last_beat.is_none_or(|b| now - b >= HEARTBEAT) => {
                if let Some(rev) = self.published {
                    let _ = write_rev(path, rev);
                }
                self.last_beat = Some(now);
            }
            _ => (),
        }
        let beat = self
            .last_beat
            .map_or(HEARTBEAT, |b| HEARTBEAT.saturating_sub(now - b));
        let inv_wait = self.due(key, now).map_or(beat, |d| d.min(beat));
        self.statusline_due(&sl_terminals, now)
            .map_or(inv_wait, |d| d.min(inv_wait))
            .max(Duration::from_millis(50))
    }
}

/// Writes the snapshot, then its revision file.
fn publish(
    path: &Path,
    terminals: Vec<Terminal>,
    key: u64,
) -> Result<Snapshot, Box<dyn std::error::Error>> {
    let view = Snapshot {
        schema: 1,
        at: now_ms(),
        rev: format!("{key:016x}"),
        stream: Some(path.to_owned()),
        terminals,
    };
    fs::create_dir_all(path.parent().expect("inventory directory"))?;
    let tmp = path.with_extension(format!("tmp-{}", std::process::id()));
    fs::write(&tmp, serde_json::to_vec(&view)?)?;
    platform::replace(&tmp, path)?;
    write_rev(path, key)?;
    Ok(view)
}

fn write_rev(inventory: &Path, rev: u64) -> std::io::Result<()> {
    let path = rev_path(inventory);
    let tmp = path.with_file_name(format!("inventory.rev.tmp-{}", std::process::id()));
    fs::write(
        &tmp,
        format!("{{\"rev\":\"{rev:016x}\",\"at\":{}}}", now_ms()),
    )?;
    platform::replace(&tmp, &path)
}

impl Inventory {
    fn terminals(&self) -> Vec<Terminal> {
        self.0.values().cloned().collect()
    }
    fn apply(&mut self, event: Event) -> bool {
        match event {
            Event::Snapshot(ts) => {
                self.0 = ts.into_iter().map(|t| (t.id.clone(), t)).collect();
                self.1 = true;
            }
            Event::Created(t) | Event::Changed(t) | Event::Finished(t) => {
                self.0.insert(t.id.clone(), t);
            }
            Event::Removed(id) => {
                self.0.remove(&id);
            }
            Event::Missed => {
                self.0.clear();
                self.1 = false;
                return false;
            }
            Event::Heartbeat => (),
        }
        true
    }
}

/// The relay owns this lifetime. No UI detection or native_sidebar policy lives here.
pub fn start() -> mpsc::Sender<()> {
    start_shared(Published::default())
}

pub fn start_shared(shared: Published) -> mpsc::Sender<()> {
    let (lifetime, stop) = mpsc::channel();
    std::thread::spawn(move || {
        let Some(path) = path() else { return };
        let mut inventory = Inventory::default();
        let mut writer = Writer {
            shared: shared.clone(),
            ..Default::default()
        };
        loop {
            if stop.try_recv() != Err(mpsc::TryRecvError::Empty) {
                break;
            }
            let Ok(mux) = super::current() else {
                break;
            };
            if let Ok(mut events) = mux.events() {
                let mut wait = Duration::ZERO;
                loop {
                    if stop.try_recv() != Err(mpsc::TryRecvError::Empty) {
                        return;
                    }
                    match events.next(wait.min(Duration::from_secs(2))) {
                        Ok(Some(event)) => {
                            if !inventory.apply(event) {
                                break;
                            }
                        }
                        Ok(None) => (),
                        _ => break,
                    }
                    wait = writer.tick(&inventory, &path, Instant::now());
                }
            }
            shared.observe(false);
            // A disconnected stream cannot keep stale terminals alive forever. Retry
            // through list and reconnect; transport calls are bounded by the relay.
            if let Ok(ts) = mux.list() {
                inventory.apply(Event::Snapshot(ts));
                writer.tick(&inventory, &path, Instant::now());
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
) -> Result<Terminal, Failure> {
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
    Ok(terminal)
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
    fn titled(address: &str, title: &str) -> Terminal {
        let mut t = terminal(address);
        t.title = title.into();
        t
    }

    #[test]
    fn spinner_frames_are_not_material_but_real_title_changes_are() {
        let a = material_key(&[titled("t1", "⠹ Fix the build")]);
        assert_eq!(a, material_key(&[titled("t1", "⠼ Fix the build")]));
        assert_eq!(a, material_key(&[titled("t1", "✳ Fix the build")]));
        assert_ne!(a, material_key(&[titled("t1", "⠼ Fix the tests")]));
        assert_eq!(steady_title("- a-b"), "a-b");
    }

    #[test]
    fn writer_skips_spinner_frames_debounces_changes_and_beats_cheaply() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mux/inventory.json");
        let rev = rev_path(&path);
        let modified = |p: &Path| fs::metadata(p).unwrap().modified().unwrap();
        let mut inventory = Inventory::default();
        let mut writer = Writer::default();
        let t0 = Instant::now();

        // No publish before the first full snapshot.
        writer.tick(&inventory, &path, t0);
        assert!(!path.exists());

        inventory.apply(Event::Snapshot(vec![titled("t1", "⠹ Fix the build")]));
        writer.tick(&inventory, &path, t0);
        let first = fs::read_to_string(&path).unwrap();
        let written = modified(&path);
        let v: serde_json::Value = serde_json::from_str(&first).unwrap();
        let r: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&rev).unwrap()).unwrap();
        assert_eq!(v["rev"], r["rev"]);
        assert_eq!(
            serde_json::to_value(&*writer.shared.read().snapshot.unwrap()).unwrap(),
            v
        );
        assert!(writer.shared.read().connected);
        assert!(writer.shared.read().observed.is_some());

        // A spinner frame is no write, even after the gap.
        inventory.apply(Event::Changed(titled("t1", "⠼ Fix the build")));
        writer.tick(&inventory, &path, t0 + Duration::from_secs(3));
        assert_eq!(fs::read_to_string(&path).unwrap(), first);
        assert_eq!(
            serde_json::to_value(&*writer.shared.read().snapshot.unwrap()).unwrap(),
            v
        );

        // A material change waits for the gap, then is written once.
        let t1 = t0 + Duration::from_secs(3);
        inventory.apply(Event::Created(titled("t2", "shell")));
        writer.last_write = Some(t1);
        let wait = writer.tick(&inventory, &path, t1 + Duration::from_millis(500));
        assert_eq!(fs::read_to_string(&path).unwrap(), first, "debounced");
        assert_eq!(wait, Duration::from_millis(1500));
        writer.tick(&inventory, &path, t1 + MIN_WRITE_GAP);
        let second: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(second["terminals"].as_array().unwrap().len(), 2);
        assert_ne!(second["rev"], v["rev"]);
        let sl: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(dir.path().join("statusline.json")).unwrap())
                .unwrap();
        assert_eq!(sl["schema"], 1);
        assert_eq!(sl["terminals"].as_object().unwrap().len(), 2);

        // The heartbeat refreshes only the tiny revision file.
        let full = modified(&path);
        assert!(full >= written);
        let beat_rev = fs::read_to_string(&rev).unwrap();
        std::thread::sleep(Duration::from_millis(20));
        writer.tick(&inventory, &path, t1 + MIN_WRITE_GAP + HEARTBEAT);
        assert_eq!(
            modified(&path),
            full,
            "heartbeat must not rewrite the snapshot"
        );
        let beat: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&rev).unwrap()).unwrap();
        assert_eq!(beat["rev"], second["rev"]);
        assert_ne!(fs::read_to_string(&rev).unwrap(), beat_rev, "at advances");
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
