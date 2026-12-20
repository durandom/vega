//! Cached UI views. Only the worker reads sources; API calls clone memory.
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};
use vega_api::ApiError;
use vega_herdr::notes::{newest, Note, Store};

fn now_ms() -> u64 {
    crate::now_ms() as u64
}

#[path = "read_model_demand.rs"]
mod demand;
use demand::{Demand, Interest, Schedule, Source, BEAT_GAP, FAST_GAP};
#[path = "waiting.rs"]
mod waiting;

#[derive(Default)]
struct Control {
    demand: Demand,
    stopped: bool,
}
#[derive(Clone)]
pub struct Shared {
    snapshot: Arc<Mutex<Value>>,
    metadata: Arc<Mutex<Value>>,
    marks: Arc<Mutex<()>>,
    control: Arc<(Mutex<Control>, Condvar)>,
    epoch: Arc<Instant>,
    waiting: Arc<Mutex<waiting::Waiting>>,
}
impl Default for Shared {
    fn default() -> Self {
        Self {
            snapshot: Default::default(),
            metadata: Default::default(),
            marks: Default::default(),
            control: Default::default(),
            epoch: Arc::new(Instant::now()),
            waiting: Default::default(),
        }
    }
}
impl Shared {
    pub fn snapshot(&self) -> Value {
        let mut snapshot = self.snapshot.lock().unwrap().clone();
        overlay_metadata(&mut snapshot, &self.metadata.lock().unwrap());
        snapshot
    }
    pub(super) fn publish(&self, value: Value) {
        *self.metadata.lock().unwrap() = metadata(&value);
        *self.snapshot.lock().unwrap() = value;
    }
    fn elapsed(&self) -> u64 {
        self.epoch.elapsed().as_millis() as u64
    }
    fn notify(&self) {
        self.control.1.notify_all();
    }
    fn active(&self) -> Option<(Interest, u64)> {
        let mut control = self.control.0.lock().unwrap();
        if control.stopped {
            None
        } else {
            control.demand.active(self.elapsed())
        }
    }
    pub fn toast_reader(&self) -> bool {
        let mut control = self.control.0.lock().unwrap();
        !control.stopped && control.demand.toast_reader(self.elapsed())
    }
    pub fn viewed(&self, params: &Value) -> Result<Value, ApiError> {
        // A focus fact cannot turn on background work or extend a reader lease.
        if self.active().is_none() {
            return Err(error("read_model_unavailable", "viewed requires active read-model demand"));
        }
        let result = self.waiting.lock().unwrap().viewed(params, now_ms());
        self.notify();
        result
    }
    fn next_dismissal(&self) -> Option<waiting::Dismissal> {
        let mut control = self.control.0.lock().unwrap();
        let mut waiting = self.waiting.lock().unwrap();
        if control.stopped || control.demand.active(self.elapsed()).is_none() {
            waiting.reset();
            return None;
        }
        waiting.next()
    }
    fn wait(&self, duration: Duration) -> bool {
        let guard = self.control.0.lock().unwrap();
        if guard.stopped {
            return false;
        }
        let (guard, _) = self.control.1.wait_timeout(guard, duration).unwrap();
        !guard.stopped
    }
    fn wait_active(&self) -> Option<(Interest, u64)> {
        let mut guard = self.control.0.lock().unwrap();
        loop {
            if guard.stopped {
                return None;
            }
            if let Some(active) = guard.demand.active(self.elapsed()) {
                return Some(active);
            }
            REGISTRY_WANTED.store(false, Ordering::Release);
            self.waiting.lock().unwrap().reset();
            guard = self.control.1.wait(guard).unwrap();
        }
    }
    pub fn want(&self, params: &Value) -> Result<Value, ApiError> {
        let (ttl, interest) = self
            .control
            .0
            .lock()
            .unwrap()
            .demand
            .want(self.elapsed(), params)?;
        REGISTRY_WANTED.store(self.active().is_some(), Ordering::Release);
        self.notify();
        Ok(demand::lease_reply(ttl, &interest, now_ms()))
    }
    pub fn request(&self, method: &str, params: &Value) -> Result<Value, ApiError> {
        if method == "project.overview" && params["project"].as_str().is_none_or(|p| p.is_empty()) {
            return Err(error("invalid_params", "project must be a nonempty string"));
        }
        for field in ["project", "host"] {
            if params.get(field).is_some_and(|v| !v.is_string()) {
                return Err(error(
                    "invalid_params",
                    "project and host filters must be strings",
                ));
            }
        }
        // A ready watch is held by its connection, not a trailing read lease.
        // Failed setup still needs a short lease to warm the initial cache.
        if method.ends_with(".watch") {
            if let Ok(value) = self.get(method, params) {
                return Ok(value);
            }
        }
        self.control
            .0
            .lock()
            .unwrap()
            .demand
            .read(self.elapsed(), method, params);
        REGISTRY_WANTED.store(true, Ordering::Release);
        self.notify();
        self.get(method, params)
    }
    pub fn watch(&self, connection: u64, method: &str, params: &Value) {
        self.control
            .0
            .lock()
            .unwrap()
            .demand
            .watch(connection, method, params);
        REGISTRY_WANTED.store(true, Ordering::Release);
        self.notify();
    }
    pub fn connection(&self, id: u64) -> Watching {
        Watching {
            shared: self.clone(),
            id,
        }
    }

    pub fn get(&self, method: &str, params: &Value) -> Result<Value, ApiError> {
        for name in ["project", "host"] {
            if params.get(name).is_some_and(|v| !v.is_string()) {
                return Err(error(
                    "invalid_params",
                    "project and host filters must be strings",
                ));
            }
        }
        let data = self.snapshot();
        if data.is_null() {
            return Err(error("read_model_unavailable", "no UI snapshot yet"));
        }
        let mut result = match method {
            "attention.get" | "attention.watch" => data["attention"].clone(),
            "machines.get" | "machines.watch" => data["machines"].clone(),
            "notes.list" | "notes.watch" => data["notes"].clone(),
            "project.overview" => {
                let project = params["project"]
                    .as_str()
                    .filter(|p| !p.is_empty())
                    .ok_or_else(|| error("invalid_params", "project must be a nonempty string"))?;
                data["projects"].get(project).cloned().ok_or_else(|| {
                    error(
                        "project_unavailable",
                        "project is not observed on this host",
                    )
                })?
            }
            _ => return Err(error("unknown_method", "unknown read method")),
        };
        if let Some(rows) = result["rows"].as_array_mut() {
            rows.retain(|row| {
                ["project", "host"]
                    .iter()
                    .all(|field| params.get(field).is_none_or(|value| row[*field] == *value))
            });
        }
        result["schema"] = json!(1);
        let section = if method.starts_with("attention.") {
            "attention"
        } else if method.starts_with("notes.") {
            "notes"
        } else if method.starts_with("machines.") {
            "machines"
        } else {
            "projects"
        };
        result["rev"] = data[section].get("rev").unwrap_or(&data["rev"]).clone();
        result["age_ms"] = json!(now_ms().saturating_sub(data["at_ms"].as_u64().unwrap_or(0)));
        result["sources"] = data["sources"].clone();
        if let Some(sources) = result["sources"].as_object_mut() {
            for source in sources.values_mut() {
                source["age_ms"] = json!(source["at_ms"]
                    .as_u64()
                    .map(|at| now_ms().saturating_sub(at)));
            }
        }
        if let Some(rows) = result["rows"].as_array_mut() {
            for row in rows {
                if let Some(at) = row["at"].as_u64() {
                    row["age_ms"] = json!(now_ms().saturating_sub(at.saturating_mul(1000)));
                }
            }
        }
        result["stream"] = data["stream"].clone();
        Ok(result)
    }
}
pub struct Watching {
    shared: Shared,
    id: u64,
}
impl Drop for Watching {
    fn drop(&mut self) {
        self.shared
            .control
            .0
            .lock()
            .unwrap()
            .demand
            .disconnect(self.id);
        self.shared.notify();
    }
}

fn error(code: &str, message: &str) -> ApiError {
    ApiError {
        code: code.into(),
        message: message.into(),
        hint: "retry after vegad refreshes; call hello for methods".into(),
    }
}

#[derive(Clone, Default)]
struct Registry {
    entries: BTreeMap<String, Value>,
    at_ms: u64,
}
fn registry() -> &'static Mutex<Registry> {
    static CACHE: OnceLock<Mutex<Registry>> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}
static REGISTRY_WANTED: AtomicBool = AtomicBool::new(false);
pub fn observe_registry(view: &vega_registry::View) {
    if !REGISTRY_WANTED.load(Ordering::Acquire) {
        return;
    }
    *registry().lock().unwrap() = Registry {
        entries: view.entries.clone(),
        at_ms: now_ms(),
    };
}

static SOURCES_READY: AtomicBool = AtomicBool::new(false);
pub fn allow_sources(ready: bool) {
    SOURCES_READY.store(ready, Ordering::Release);
}

pub struct Worker {
    shared: Shared,
    threads: Vec<std::thread::JoinHandle<()>>,
}
impl Drop for Worker {
    fn drop(&mut self) {
        self.shared.control.0.lock().unwrap().stopped = true;
        self.shared.notify();
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
    }
}
pub fn start(
    root: PathBuf,
    shared: Shared,
    inventory: vega_herdr::mux::inventory::Published,
) -> std::io::Result<Worker> {
    start_with_spawner(root, shared, inventory, |name, work| {
        std::thread::Builder::new().name(name.into()).spawn(work)
    })
}

fn start_with_spawner(
    root: PathBuf,
    shared: Shared,
    inventory: vega_herdr::mux::inventory::Published,
    mut spawn: impl FnMut(
        &str,
        Box<dyn FnOnce() + Send>,
    ) -> std::io::Result<std::thread::JoinHandle<()>>,
) -> std::io::Result<Worker> {
    let updates = Arc::new(Mutex::new(None));
    let update = updates.clone();
    let slow_shared = shared.clone();
    let slow = spawn(
        "vegad-ui-sources",
        Box::new(move || {
            let mut cache = Cache::default();
            let mut schedule = Schedule::default();
            let mut sources = worker::DemandedSources {
                shared: slow_shared.clone(),
            };
            while let Some((interest, _)) = slow_shared.wait_active() {
                if SOURCES_READY.load(Ordering::Acquire) {
                    let action = slow_shared.next_dismissal();
                    if let Some(action) = action {
                        let result = action.run();
                        if let Err(error) = &result {
                            crate::log(&format!("waiting reconcile: {error}"));
                        }
                        slow_shared
                            .waiting
                            .lock()
                            .unwrap()
                            .complete(&action, result.is_ok());
                        slow_shared.notify();
                    }
                }
                if SOURCES_READY.load(Ordering::Acquire)
                    && worker::refresh_sources(
                        &mut schedule,
                        slow_shared.elapsed(),
                        Some(&interest),
                        &mut cache,
                        &mut sources,
                    )
                {
                    *update.lock().unwrap() = Some(cache.clone());
                    slow_shared.notify();
                }
                if !slow_shared.wait(Duration::from_secs(1)) {
                    break;
                }
            }
        }),
    )?;
    // Own the first thread before any later fallible setup.
    let mut worker = Worker {
        shared: shared.clone(),
        threads: vec![slow],
    };
    let fast_shared = shared;
    let fast = spawn(
        "vegad-read-model",
        Box::new(move || {
            let mut cache = Cache::default();
            let mut writer = ProjectionWriter::default();
            while let Some((_, until)) = fast_shared.wait_active() {
                let now = fast_shared.elapsed();
                if SOURCES_READY.load(Ordering::Acquire) {
                    if let Some(slow) = updates.lock().unwrap().take() {
                        cache.sources = slow.sources;
                        cache.machines = slow.machines;
                        cache.capacity = slow.capacity;
                        cache.ci = slow.ci;
                        cache.sync = slow.sync;
                        cache.beads = slow.beads;
                        cache.remote_notes = slow.remote_notes;
                    }
                    let mut output = Files {
                        root: &root,
                        shared: &fast_shared,
                    };
                    let result = writer.tick(
                        Some(until.saturating_sub(now)),
                        now,
                        now_ms(),
                        || {
                            let reg = registry().lock().unwrap().clone();
                            let mut data = cache.snapshot(&root, &reg);
                            if let Some(terminals) = fast_shared
                                .active()
                                .and_then(|_| waiting::terminals(&inventory))
                            {
                                fast_shared.waiting.lock().unwrap().tick(
                                    &mut data,
                                    &terminals,
                                    now_ms(),
                                );
                                data["attention"]["rev"] = json!(revision(&data["attention"]));
                                data["rev"] = json!(revision(&data));
                                fast_shared.notify();
                            }
                            data
                        },
                        &mut output,
                    );
                    if let Err(e) = result {
                        crate::log(&format!("UI projection: {e}"));
                    }
                }
                let delay = if SOURCES_READY.load(Ordering::Acquire) {
                    writer.wait_ms(now)
                } else {
                    FAST_GAP
                };
                if !fast_shared.wait(Duration::from_millis(delay)) {
                    break;
                }
            }
        }),
    )?;
    worker.threads.insert(0, fast);
    Ok(worker)
}
fn read(path: &Path) -> Result<Value, String> {
    use std::io::Read;
    let mut body = Vec::new();
    fs::File::open(path)
        .and_then(|f| f.take(vega_api::MAX_LINE as u64 + 1).read_to_end(&mut body))
        .map_err(|e| e.to_string())?;
    if body.len() > vega_api::MAX_LINE {
        return Err("source exceeds UI size limit".into());
    }
    serde_json::from_slice(&body).map_err(|e| e.to_string())
}
pub(crate) fn write_projection(path: &Path, snapshot: &Value) -> std::io::Result<()> {
    let body = serde_json::to_vec(snapshot)?;
    if body.len() > vega_api::MAX_LINE {
        return Err(std::io::Error::other("UI projection exceeds 1 MiB"));
    }
    fs::create_dir_all(path.parent().unwrap())?;
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, body)?;
    vega_herdr::platform::replace(tmp, path)
}
#[derive(Clone, Default)]
struct Cache {
    sources: BTreeMap<String, Value>,
    machines: Vec<Value>,
    capacity: Value,
    ci: Value,
    sync: Value,
    beads: BTreeMap<String, Value>,
    remote_notes: Vec<Note>,
    attention: BTreeMap<String, Value>,
}
impl Cache {
    fn refresh(&mut self, due: &[Source], sources: &mut impl Sources) {
        for source in due {
            let name = source.name();
            let previous = self.sources.get(&name).cloned();
            let started = Instant::now();
            let value = sources.read(source);
            let mut observed =
                json!({"at_ms":now_ms(),"elapsed_ms":started.elapsed().as_millis() as u64});
            match value {
                Ok(value) => match source {
                    Source::Machines => {
                        self.machines = value.as_array().cloned().unwrap_or_default()
                    }
                    Source::Notes => {
                        self.remote_notes = value
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(Note::from_json)
                            .collect()
                    }
                    Source::Capacity => {
                        if let Some(error) = value["source_error"].as_str() {
                            observed["error"] = json!(error);
                        }
                        self.capacity = value;
                    }
                    Source::Ci => self.ci = value,
                    Source::Sync => self.sync = value,
                    Source::Beads(project) => {
                        self.beads.insert(project.clone(), value);
                    }
                },
                Err(error) => {
                    // After cutover never present an older success as current SQL health.
                    if !crate::bdsync::enabled() {
                        match source {
                            Source::Sync => self.sync = Value::Null,
                            Source::Beads(project) => {
                                self.beads.remove(project);
                            }
                            _ => {}
                        }
                    }
                    observed["error"] = json!(error);
                }
            }
            if !observed["error"].is_null() {
                observed["attempt_at_ms"] = observed["at_ms"].clone();
                observed["at_ms"] = previous.map(|p| p["at_ms"].clone()).unwrap_or(Value::Null);
            }
            self.sources.insert(name, observed);
        }
    }
    fn snapshot(&mut self, root: &Path, reg: &Registry) -> Value {
        let now = now_ms();
        let host = vega_registry::token(&vega_herdr::state::post_host());
        let mut errors = Vec::new();
        let mut received = BTreeMap::new();
        scan_badges(&root.join("badges/v2"), "", now, &mut received, &mut errors);
        let remote = root.join("badges/remote");
        if let Ok(dirs) = fs::read_dir(&remote) {
            for dir in dirs.flatten().filter(|e| e.path().is_dir()) {
                scan_badges(
                    &dir.path(),
                    &dir.file_name().to_string_lossy(),
                    now,
                    &mut received,
                    &mut errors,
                );
            }
        }
        if let Ok(status) = read(&remote.join("errors.json")) {
            if now / 1000 <= status["at"].as_u64().unwrap_or(0) + 60 {
                if let Some(rows) = status["errors"].as_object() {
                    for (source, message) in rows {
                        errors.push(json!({"source":source,"message":message}));
                    }
                }
            }
        }
        let failed: BTreeSet<_> = errors.iter().filter_map(|e| e["source"].as_str()).collect();
        for (k, r) in &self.attention {
            if failed.contains(if r["machine"] == "" {
                "local"
            } else {
                r["machine"].as_str().unwrap_or("")
            }) {
                received.entry(k.clone()).or_insert_with(|| r.clone());
            }
        }
        received.retain(|_, r| now / 1000 <= r["at"].as_u64().unwrap_or(0) + 60);
        for row in received.values_mut() {
            if row["machine"] == "" {
                row["host"] = json!(host);
            }
        }
        self.attention = received;
        let keys = read(&root.join("keychains.json")).unwrap_or(json!({"rows":[]}));
        let paused = vega_herdr::paused::list();
        let theme = vega_herdr::theme::symbols();
        let mut machines = self.machines.clone();
        if !machines.iter().any(|m| m["name"] == host) {
            machines.push(json!({"name":host,"state":"connected"}));
        }
        for row in &mut machines {
            let name = row["name"].as_str().unwrap_or("").to_owned();
            row["label"] = json!(theme.host_label(&name));
            row["paused"] = json!(paused.contains(&name));
            if paused.contains(&name) {
                row["state"] = json!("paused");
            }
            row["mux_backend"] = json!("hc");
            row["vegad"] = json!(if name == host
                || reg
                    .entries
                    .get(&vega_registry::beat_key(&name))
                    .is_some_and(|b| now / 1000 <= b["at"].as_u64().unwrap_or(0) + 60)
            {
                "running"
            } else {
                "unknown"
            });
            row["keychain"] = keys["rows"]
                .as_array()
                .and_then(|rows| rows.iter().find(|r| r["host"] == name))
                .cloned()
                .unwrap_or(json!({"state":"unknown"}));
            let keychain_at = row["keychain"]["at"].as_u64().unwrap_or(0);
            if now / 1000 > keychain_at.saturating_add(180)
                || now / 1000 > keys["at"].as_u64().unwrap_or(0).saturating_add(180)
            {
                row["keychain"]["state"] = json!("unknown");
                row["keychain"]["agent"] = json!({"state":"unknown"});
            }
        }
        let store = Store {
            dir: root.join("notes"),
        };
        let mut notes = store.list();
        notes.extend(self.remote_notes.iter().filter(|n| n.host != host).cloned());
        let known: BTreeSet<_> = notes.iter().map(|n| (n.host.clone(), n.id)).collect();
        notes.extend(
            reg.entries
                .iter()
                .filter(|(k, _)| vega_registry::is_note(k))
                .filter_map(|(_, v)| Note::from_json(v))
                .filter(|n| n.host != host && !known.contains(&(n.host.clone(), n.id))),
        );
        notes.sort_by_key(|n| std::cmp::Reverse(n.id));
        let seen = store.seen();
        let note_rows: Vec<_> = notes
            .iter()
            .filter(|n| !seen.is_cleared(n))
            .map(|n| {
                let mut row = n.to_json();
                row["unread"] = json!(seen.is_unread(n));
                row
            })
            .collect();
        let registry_error = (reg.at_ms == 0 || now.saturating_sub(reg.at_ms) > 60_000)
            .then_some("registry unavailable or stale");
        let projects: BTreeSet<_> = self
            .attention
            .values()
            .filter_map(|r| r["project"].as_str().map(String::from))
            .chain(
                self.sync
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|r| r["project"].as_str().map(String::from)),
            )
            .chain(
                reg.entries
                    .iter()
                    .filter(|(k, _)| k.contains(".uac."))
                    .filter_map(|(_, v)| v["project"].as_str().map(String::from)),
            )
            .collect();
        let mut overview = BTreeMap::new();
        for project in projects {
            let asks: Vec<_> = notes.iter().filter(|n| n.kind == "ask" && n.resolved.is_none() && n.project.as_deref() == Some(&project)).map(|n| json!({"id":format!("{}={}",n.host,n.id),"host":n.host,"level":n.level,"project":n.project,"pane":n.pane,"line":n.title,"bead":n.bead,"cmd":n.cmd,"acknowledged":n.acked})).collect();
            let watches: Vec<_> = self
                .ci
                .as_array()
                .into_iter()
                .flatten()
                .filter(|r| r["project"] == project)
                .cloned()
                .collect();
            let sync: Vec<_> = self
                .sync
                .as_array()
                .into_iter()
                .flatten()
                .filter(|r| r["project"] == project)
                .cloned()
                .collect();
            let agents: Vec<_> = reg
                .entries
                .iter()
                .filter(|(k, v)| {
                    (k.contains(".agent.") || k.contains(".uac."))
                        && (v["project"] == project || v["labels"]["vega.project-id"] == project)
                })
                .map(|(key, v)| {
                    let mut row = v.clone();
                    row["host"] = json!(key.split('.').next().unwrap_or(""));
                    row
                })
                .collect();
            let local = self
                .attention
                .values()
                .any(|r| r["project"] == project && r["machine"] == "")
                || !sync.is_empty();
            overview.insert(project.clone(), json!({"project":project,"host":host,"local":local,"asks":asks,"registry_error":registry_error,"ci":if local {json!(watches)} else {Value::Null},"capacity":if local {self.capacity.clone()} else {Value::Null},"sync":sync,"uac":agents,"beads":if local {self.beads.get(&project).cloned()} else {None},"sources":self.sources}));
        }
        let rows: Vec<_> = self.attention.values().cloned().collect();
        let (loop_at, loop_ms) = crate::loop_budget::api_health();
        let mut data = json!({"health":{"broker":crate::service::api_broker(),"last_loop_at_ms":loop_at,"last_loop_ms":loop_ms},"schema":1,"attention":{"rows":rows,"errors":errors},"machines":{"rows":machines,"keychains":keys},"projects":overview,"notes":{"rows":note_rows,"registry_error":registry_error},"sources":self.sources,"registry_at_ms":reg.at_ms});
        for section in ["attention", "notes", "machines"] {
            let material = if section == "machines" {
                json!([data[section], data["sources"]["machines"]["error"]])
            } else { data[section].clone() };
            data[section]["rev"] = json!(revision(&material));
        }
        // Stable across daemon replacement, and independent of sample times.
        data["rev"] = json!(revision(&data));
        data["at_ms"] = json!(now);
        data["stream"] = json!(root.join("ui/state.json"));
        data
    }
}
pub(super) fn revision(value: &Value) -> String {
    use std::hash::{Hash, Hasher};
    let mut material = value.clone();
    strip_times(&mut material);
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    material.to_string().hash(&mut hash);
    format!("{:016x}", hash.finish())
}
fn strip_times(v: &mut Value) {
    match v {
        Value::Object(o) => {
            for name in [
                "at",
                "at_ms",
                "elapsed_ms",
                "registry_at_ms",
                "attempt_at_ms",
                "sample_age",
                "observed_at",
                "polled",
                "resets_in",
                "runs_out_in",
                "last_loop_at_ms",
                "last_loop_ms",
            ] {
                o.remove(name);
            }
            for v in o.values_mut() {
                strip_times(v);
            }
        }
        Value::Array(a) => {
            for v in a {
                strip_times(v);
            }
        }
        _ => (),
    }
}
fn scan_badges(
    dir: &Path,
    machine: &str,
    now: u64,
    rows: &mut BTreeMap<String, Value>,
    errors: &mut Vec<Value>,
) {
    let entries = match fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
        Err(e) => {
            errors.push(json!({"source":if machine.is_empty() {"local"} else {machine},"message":e.to_string()}));
            return;
        }
    };
    for entry in entries
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|e| e == "json"))
    {
        match read(&entry.path()) {
            Ok(mut row) if row["schema"] == 2 && row["project"].is_string() && row["at"].is_u64() => {
                let at = row["at"].as_u64().unwrap();
                if now / 1000 > at + 60 || at > now / 1000 + 30 { continue; }
                row["machine"] = json!(machine); row["host"] = json!(if machine.is_empty() {"local"} else {machine});
                if !machine.is_empty() { if let Some(panes) = row["waiting_panes"].as_array_mut() { for pane in panes { if let Some(id) = pane["pane"].as_str() { if let Some(id) = vega_herdr::mux::TerminalId::parse(id) { pane["pane"] = json!(id.on_owner(machine).to_string()); } } } } }
                rows.insert(format!("{machine}/{}",row["project"].as_str().unwrap()),row);
            }
            _ => errors.push(json!({"source":if machine.is_empty() {"local"} else {machine},"message":"invalid badge snapshot"})),
        }
    }
}
fn capacity() -> Value {
    let sample = vega_herdr::capacity::read();
    let ledger = vega_herdr::resets::read();
    let empty = Default::default();
    let now = vega_herdr::capacity::now();
    let rows: Vec<_> = sample.as_ref().map(|s| vega_herdr::capacity::windows(s,now)).unwrap_or_default().into_iter().map(|w| {
        let h = if w.binding {w.headroom.covered_by(ledger.as_ref().unwrap_or(&empty),now)} else {w.headroom};
        json!({"provider":h.provider,"account_id":h.account_id,"credits":h.credits,"on_credits":w.binding && h.on_credits(),"window":h.window,"scope":h.scope.text(),"left_percent":h.left,"used_percent":100.0-h.left,"binding":w.binding,"resets_in":h.resets_in,"runs_out_in":h.out_in,"sample_age":h.age,"stale":h.stale(),"override":h.cover,"warns":w.binding && h.warns()})
    }).collect();
    json!({"windows":rows,"source_error":sample.err(),"ledger_error":ledger.err()})
}
fn ci() -> Value {
    let mut targets: Vec<(vega_ci_watch::Target, Vec<String>)> = Vec::new();
    for w in vega_ci_watch::store::watches() {
        if let Some((_, panes)) = targets.iter_mut().find(|(t, _)| t.same_watch(&w.target)) {
            panes.push(w.pane);
        } else {
            targets.push((w.target, vec![w.pane]));
        }
    }
    json!(targets.iter().map(|(t,panes)| { let s = vega_ci_watch::store::load_state(t).filter(|s| s.target.as_ref().is_some_and(|cached| cached.same_watch(t))); json!({"project":format!("{}/{}",t.host,t.repo),"target":t.label(),"watchers":panes,"state":s.as_ref().map(|s| if s.ended.is_some() {"ended"} else if s.error.is_some() {"error"} else {"active"}).unwrap_or("unpolled"),"head":s.as_ref().and_then(|s| s.head.as_deref()),"polled":s.as_ref().map(|s| s.polled),"error":s.as_ref().and_then(|s| s.error.as_deref()),"verdict":s.as_ref().filter(|s| s.polled>0).map(|s| s.summary().verdict.as_str()).unwrap_or("unpolled"),"failed_checks":s.as_ref().map(|s| s.checks().into_iter().filter(|c| c.bucket == vega_ci_watch::Bucket::Fail).map(|c| c.name).collect::<Vec<_>>()).unwrap_or_default()}) }).collect::<Vec<_>>())
}

pub fn mark(root: &Path, shared: &Shared, method: &str, params: &Value) -> Result<Value, ApiError> {
    let _guard = shared.marks.lock().unwrap();
    let upto = if let Some(value) = params.get("upto") {
        serde_json::from_value::<BTreeMap<String, u64>>(value.clone())
            .map_err(|_| error("invalid_params", "upto must map hosts to note IDs"))?
    } else {
        let notes = shared.snapshot()["notes"]["rows"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Note::from_json)
            .collect::<Vec<_>>();
        newest(&notes)
    };
    Store {
        dir: root.join("notes"),
    }
    .mark(&upto, method == "notes.clear")
    .map_err(|_| error("write_failed", "cannot write note watermarks"))?;
    Ok(json!({"upto":upto,"cleared":method == "notes.clear"}))
}

#[cfg(test)]
#[path = "read_model_test.rs"]
mod tests;

#[path = "read_model_worker.rs"]
mod worker;
use worker::{metadata, overlay_metadata, Files, ProjectionWriter, Sources};
