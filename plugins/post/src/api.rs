//! Local endpoint. Its own runtime isolates all client I/O from relay loops.
use crate::ui_registry::{self, Connection, Registry};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::io;
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{mpsc, oneshot, Semaphore};
use tokio_util::codec::{Framed, LinesCodec};
use vega_api::{ApiError, Health, Hello, Reply, Request, MAX_LINE, METHODS, SCHEMA};
use vega_herdr::mux::inventory::Published;

mod attachment;
#[cfg(test)]
#[path = "api_attachment_test.rs"]
mod attachment_tests;
#[cfg(test)]
#[path = "steering/api_test.rs"]
mod steering_tests;

const MAX_CLIENTS: usize = 32;
const CHANGE_GAP: Duration = Duration::from_secs(2);
const HEARTBEAT: Duration = Duration::from_secs(5);
const WRITE_WAIT: Duration = Duration::from_secs(1);
const START_RETRY_WINDOW: Duration = Duration::from_secs(3);
const START_RETRY_GAP: Duration = Duration::from_millis(100);
const RECOVERY_GAP: Duration = Duration::from_secs(30);

/// Kept inside the relay lock's lifetime, including identity/broker waits.
pub struct Maintained {
    task: tokio::task::JoinHandle<()>,
    ticks: Arc<std::sync::OnceLock<mpsc::Sender<()>>>,
}
impl Drop for Maintained {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Maintained {
    /// Never queue more than one sample or block the registry loop.
    pub fn sample_input(&self) {
        if let Some(ticks) = self.ticks.get() {
            let _ = ticks.try_send(());
        }
    }

    /// Cancellation must finish before the relay releases its lock.
    pub async fn stop(mut self) {
        self.task.abort();
        let _ = (&mut self.task).await;
    }
}

pub async fn maintain(shared: Published) -> Maintained {
    // Finish the bounded first attempt before synchronous identity preparation.
    let initial = start(shared.clone()).await;
    let ticks = Arc::new(std::sync::OnceLock::new());
    let connected = ticks.clone();
    let task = tokio::spawn(async move {
        let server = recover(
            initial,
            || start(shared.clone()),
            |error| match error {
                Some(error) => {
                    crate::log(&format!("API unavailable: {error}; retrying every 30 s"))
                }
                None => crate::log("API available again"),
            },
        )
        .await;
        if cfg!(target_os = "macos") {
            let _ = connected.set(server.ticks.clone());
        }
        std::future::pending::<()>().await;
    });
    Maintained { task, ticks }
}

async fn recover<T, F: std::future::Future<Output = io::Result<T>>>(
    mut result: io::Result<T>,
    mut attempt: impl FnMut() -> F,
    mut report: impl FnMut(Option<&io::Error>),
) -> T {
    let mut reported = false;
    loop {
        match result {
            Ok(server) => {
                if reported {
                    report(None);
                }
                return server;
            }
            Err(error) => {
                if !reported {
                    report(Some(&error));
                    reported = true;
                }
                tokio::time::sleep(RECOVERY_GAP).await;
            }
        }
        result = attempt().await;
    }
}

async fn retry_start<T>(mut attempt: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    let until = tokio::time::Instant::now() + START_RETRY_WINDOW;
    loop {
        match attempt() {
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::AddrInUse | io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
                ) && tokio::time::Instant::now() < until =>
            {
                tokio::time::sleep_until(
                    (tokio::time::Instant::now() + START_RETRY_GAP).min(until),
                )
                .await;
            }
            result => return result,
        }
    }
}

pub struct Server {
    ticks: mpsc::Sender<()>,
    stop: Option<oneshot::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
    #[cfg(test)]
    disconnected: std::sync::mpsc::Receiver<()>,
    #[cfg(test)]
    listener_fd: std::os::fd::RawFd,
    _model_worker: Option<crate::read_model::Worker>,
}
impl Drop for Server {
    fn drop(&mut self) {
        self.stop.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[derive(Debug)]
struct SocketPath(PathBuf, u64);
impl Drop for SocketPath {
    fn drop(&mut self) {
        if std::fs::symlink_metadata(&self.0).is_ok_and(|m| m.ino() == self.1) {
            let _ = std::fs::remove_file(&self.0);
        }
    }
}

/// Must be called after acquiring the relay lock. A live listener is never replaced.
fn bind(path: &Path) -> io::Result<(std::os::unix::net::UnixListener, SocketPath)> {
    let dir = path
        .parent()
        .ok_or_else(|| io::Error::other("API path has no parent"))?;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    let meta = std::fs::symlink_metadata(dir)?;
    // SAFETY: geteuid has no preconditions.
    let uid = unsafe { libc::geteuid() };
    if !meta.is_dir() || meta.uid() != uid {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "API directory must belong to this user",
        ));
    }
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    match std::fs::symlink_metadata(path) {
        Ok(m) => {
            if !m.file_type().is_socket() || m.uid() != uid {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "API path is not our socket",
                ));
            }
            let probe = socket2::Socket::new(socket2::Domain::UNIX, socket2::Type::STREAM, None)?;
            match probe.connect_timeout(&socket2::SockAddr::unix(path)?, Duration::from_millis(250))
            {
                Ok(_) => {
                    // The relay lock serializes starters. Across self-exec a
                    // pre-exec child can still hold our old listener, despite
                    // CLOEXEC. A successful connect is that inherited listener
                    // or a real foreign listener. Wait for either; never unlink
                    // a socket that accepts connections, even after retries.
                    return Err(io::Error::new(
                        io::ErrorKind::AddrInUse,
                        "vegad API already listening",
                    ))
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::ConnectionRefused | io::ErrorKind::NotFound
                    ) =>
                {
                    std::fs::remove_file(path)?;
                }
                Err(e) => return Err(e),
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => (),
        Err(e) => return Err(e),
    }
    let listener = std::os::unix::net::UnixListener::bind(path)?;
    // std creates this fd with CLOEXEC; Tokio's from_std takes the same fd.
    // The socket2 socket above is only a probe, never the API listener.
    let cleanup = SocketPath(path.into(), std::fs::metadata(path)?.ino());
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    listener.set_nonblocking(true)?;
    Ok((listener, cleanup))
}

pub async fn start(shared: Published) -> io::Result<Server> {
    crate::service::write_api("starting");
    let result = retry_start(|| {
        let result = start_once(shared.clone());
        if let Err(error) = &result {
            crate::service::write_api(&format!("unavailable: {error}"));
        }
        result
    })
    .await;
    if result.is_ok() {
        crate::service::write_api("ready");
    }
    result
}

fn start_once(shared: Published) -> io::Result<Server> {
    let model = crate::read_model::Shared::default();
    let root = crate::service::state_dir().map_err(|e| io::Error::other(e.message))?;
    let mut server = start_model_server(
        &vega_api::endpoint()?,
        shared.clone(),
        vega_build::version_line!().into(),
        health,
        true,
        model.clone(),
        root.clone(),
    )?;
    server._model_worker = Some(crate::read_model::start(root, model, shared)?);
    Ok(server)
}

fn health() -> (String, Option<u64>, Option<u64>) {
    let (at, took) = crate::loop_budget::api_health();
    (crate::service::api_broker(), at, took)
}

type HealthSource = fn() -> (String, Option<u64>, Option<u64>);

#[cfg(test)]
fn start_server(
    path: &Path,
    shared: Published,
    version: String,
    health: HealthSource,
    adapter: bool,
) -> io::Result<Server> {
    start_model_server(path, shared, version, health, adapter, Default::default(), path.parent().unwrap().into())
}

pub(super) fn start_model_server(
    path: &Path, shared: Published, version: String, health: HealthSource, adapter: bool,
    model: crate::read_model::Shared, model_root: PathBuf,
) -> io::Result<Server> {
    let host = crate::host();
    let (listener, cleanup) = bind(path)?;
    #[cfg(test)]
    let listener_fd = std::os::fd::AsRawFd::as_raw_fd(&listener);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let (stop, stopped) = oneshot::channel();
    #[cfg(test)]
    let (disconnect, disconnected) = std::sync::mpsc::channel();
    let (ticks, mut samples) = mpsc::channel(1);
    let thread = std::thread::Builder::new()
        .name("vegad-api".into())
        .spawn(move || {
            let _cleanup = cleanup;
            runtime.block_on(async move {
                let Ok(listener) = UnixListener::from_std(listener) else {
                    return;
                };
                let slots = Arc::new(Semaphore::new(MAX_CLIENTS));
                let state = Arc::new(State {
                    shared,
                    model: model.clone(),
                    model_root: model_root.clone(),
                    version,
                    host,
                    started: Instant::now(),
                    health,
                    uis: Arc::new(Registry::new(adapter, model, model_root)),
                    next_connection: AtomicU64::new(1),
                });
                let mut tasks = tokio::task::JoinSet::new();
                if cfg!(target_os = "macos") {
                    let uis = state.uis.clone();
                    // Serial on this server's blocking pool. Dropping Server
                    // joins its runtime, including any sample still writing.
                    tasks.spawn(async move {
                        let mut reported = false;
                        while samples.recv().await.is_some() {
                            let uis = uis.clone();
                            let task = tokio::task::spawn_blocking(move || uis.sample_desktop());
                            let failure = match task.await {
                                Ok(Ok(())) => None,
                                Ok(Err(e)) => Some(e.to_string()),
                                Err(e) => Some(e.to_string()),
                            };
                            if let Some(message) = failure.as_ref().filter(|_| !reported) {
                                crate::log(&format!("human: desktop sample failed: {message}"));
                            }
                            reported = failure.is_some();
                        }
                    });
                }
                tokio::pin!(stopped);
                loop {
                    tokio::select! {
                        _ = &mut stopped => break,
                        Some(_) = tasks.join_next(), if !tasks.is_empty() => (),
                        accepted = listener.accept() => {
                            let Ok((stream, _)) = accepted else { break };
                            let Ok(slot) = slots.clone().try_acquire_owned() else { continue };
                            // SAFETY: geteuid has no preconditions.
                            if !allowed_peer(&stream, unsafe { libc::geteuid() }) { continue; }
                            let state = state.clone();
                            #[cfg(test)]
                            let disconnect = disconnect.clone();
                            tasks.spawn(async move {
                                serve(stream, &state).await;
                                drop(slot);
                                #[cfg(test)]
                                let _ = disconnect.send(());
                            });
                        }
                    }
                }
                tasks.abort_all();
                while tasks.join_next().await.is_some() {}
            });
        })?;
    Ok(Server {
        ticks,
        stop: Some(stop),
        thread: Some(thread),
        #[cfg(test)]
        disconnected,
        #[cfg(test)]
        listener_fd,
        _model_worker: None,
    })
}

fn allowed_peer(stream: &UnixStream, uid: u32) -> bool {
    stream.peer_cred().is_ok_and(|cred| cred.uid() == uid)
}

struct State {
    shared: Published,
    model: crate::read_model::Shared,
    model_root: PathBuf,
    version: String,
    host: String,
    started: Instant,
    health: HealthSource,
    uis: Arc<Registry>,
    next_connection: AtomicU64,
}

impl State {
    fn health_watch_snapshot(&self) -> Value {
        let mut value = self.health_snapshot();
        value["rev"] = json!(crate::read_model::revision(&health_revision(&value)));
        value
    }
    fn health_snapshot(&self) -> Value {
        let p = self.shared.read();
        let (broker, last_loop_at_ms, last_loop_ms) = (self.health)();
        serde_json::to_value(Health {
            version: self.version.clone(),
            uptime_ms: self.started.elapsed().as_millis() as u64,
            broker,
            mux: if p.connected { "connected" } else { "unavailable" }.into(),
            inventory_age_ms: p.observed.map(|at| at.elapsed().as_millis() as u64),
            last_loop_at_ms,
            last_loop_ms,
        }).unwrap()
    }
}

// Only status and observation availability are material. Clocks and loop
// timings change continuously and must not turn a watch into a polling feed.
fn health_revision(value: &Value) -> Value {
    json!([value["version"], value["broker"], value["mux"],
        !value["inventory_age_ms"].is_null(), !value["last_loop_at_ms"].is_null()])
}

fn watch_event(method: &str) -> (&'static str, u64) {
    match method {
        "attention.watch" => ("attention.changed", 3),
        "notes.watch" => ("notes.changed", 4),
        "machines.watch" => ("machines.changed", 5),
        "health.watch" => ("health.changed", 6),
        _ => unreachable!("known watch"),
    }
}

fn failure(id: Value, code: &str, message: &str, hint: &str) -> Value {
    serde_json::to_value(Reply::Error {
        id,
        error: ApiError {
            code: code.into(),
            message: message.into(),
            hint: hint.into(),
        },
    })
    .expect("API error")
}

async fn send(io: &mut Framed<UnixStream, LinesCodec>, value: Value) -> bool {
    let line = value.to_string();
    line.len() <= MAX_LINE
        && matches!(
            tokio::time::timeout(WRITE_WAIT, io.send(line)).await,
            Ok(Ok(()))
        )
}

async fn serve(stream: UnixStream, state: &State) {
    use tokio::time::Instant;
    let mut io = Framed::new(stream, LinesCodec::new_with_max_length(MAX_LINE));
    let connection = Connection {
        id: state.next_connection.fetch_add(1, Ordering::Relaxed),
        registry: state.uis.clone(),
    };
    let _watching = state.model.connection(connection.id);
    let (ui_sender, mut ui_commands) = mpsc::channel::<ui_registry::Command>(16);
    let mut registered = false;
    let mut pending = BTreeMap::<u64, ui_registry::Command>::new();
    let mut next_ui_request = 0u64;
    let mut requests = tokio::task::JoinSet::new();
    let mut hello = false;
    let mut watch = false;
    let mut model_watches = BTreeMap::<String, (Value, Value)>::new();
    let mut model_cursor = 0usize;
    let mut prefer_inventory = false;
    let mut last_rev = None;
    let mut last_event = Instant::now();
    let mut last_request = Instant::now();
    let mut partial_since = None;
    let mut tick = tokio::time::interval(Duration::from_millis(100));
    loop {
        tokio::select! {
            Some(Ok((id, result))) = requests.join_next(), if !requests.is_empty() => {
                let reply = match result {
                    Ok(result) => json!({"id":id,"result":result}),
                    Err(error) => json!({"id":id,"error":error}),
                };
                if !send(&mut io, reply).await { return; }
            }
            Some(command) = ui_commands.recv(), if registered => {
                if command.reply.is_closed() { continue; }
                pending.retain(|_, command| !command.reply.is_closed());
                if pending.len() >= 16 { continue; }
                next_ui_request += 1;
                let mut data = command.params.clone();
                data["request"] = next_ui_request.into();
                let event = json!({"event":command.method,"sub":2,"data":data});
                pending.insert(next_ui_request, command);
                if !send(&mut io, event).await { return; }
            }
            request = io.next() => {
                let line = match request {
                    Some(Ok(line)) => line,
                    Some(Err(_)) => {
                        let _ = send(&mut io, failure(Value::Null, "invalid_request", "invalid or oversized JSON line", "send one JSON object of at most 1 MiB per line")).await;
                        return;
                    }
                    None => return,
                };
                last_request = Instant::now();
                partial_since = None;
                let parsed = serde_json::from_str::<Request>(&line);
                let request = match parsed {
                    Ok(r) if (r.id.is_string() || r.id.is_number()) && r.params.is_object() => r,
                    _ => {
                        let id = serde_json::from_str::<Value>(&line).ok().and_then(|v| v.get("id").cloned()).unwrap_or_default();
                        if !send(&mut io, failure(id, "invalid_request", "expected id, method and object params", r#"send {"id":1,"method":"hello","params":{}}"#)).await { return; }
                        continue;
                    }
                };
                let id = request.id;
                if !hello && request.method != "hello" {
                    if !send(&mut io, failure(id, "hello_required", "first request must be hello", "call hello before other methods")).await { return; }
                    continue;
                }
                let result = match request.method.as_str() {
                    "hello" => {
                        hello = true;
                        serde_json::to_value(Hello { version: state.version.clone(), schema: SCHEMA, host: Some(state.host.clone()), methods: METHODS.iter().map(|s| (*s).into()).collect() }).unwrap()
                    }
                    "terminal.attach" => {
                        if registered || watch || !model_watches.is_empty() || !requests.is_empty() {
                            if !send(&mut io, failure(id, "invalid_request", "terminal attachment needs a dedicated connection", "open a fresh connection and send hello")).await { return; }
                            continue;
                        }
                        attachment::serve(&mut io, &state.host, id, request.params).await;
                        return;
                    }
                    "terminal.input" | "terminal.resize" | "terminal.detach" => {
                        if !send(&mut io, failure(id, "not_attached", "connection has no terminal", "use terminal.attach on a fresh connection")).await { return; }
                        continue;
                    }
                    "ui.register" => {
                        match state.uis.register(connection.id, request.params, ui_sender.clone()) {
                            Ok(value) => { registered = true; pending.clear(); value },
                            Err(error) => {
                                if !send(&mut io, json!({"id":id,"error":error})).await { return; }
                                continue;
                            }
                        }
                    }
                    "ui.event" => {
                        let params = &request.params;
                        if params["event"] == "viewed" {
                            let result = if params.get("request").is_some() {
                                Err(ui_registry::invalid("viewed cannot acknowledge a UI request"))
                            } else { state.model.viewed(params) };
                            let reply = match result {
                                Ok(value) => json!({"id":id,"result":value}),
                                Err(error) => json!({"id":id,"error":error}),
                            };
                            if !send(&mut io, reply).await { return; }
                            continue;
                        }
                        let validation = if let Some(number) = params.get("request") {
                            match number.as_u64().and_then(|n| pending.get(&n)) {
                                Some(command) if params["event"] == "done" && command.method != "ui.place"
                                    || params["event"] == "placed" && command.method == "ui.place" && params["terminal"] == command.params["terminal"]
                                    || params.get("error").is_some() && params["event"] == "done" => Ok(()),
                                _ => Err(ui_registry::invalid("request must name a pending event on this connection; place requires placed with the same terminal")),
                            }
                        } else { Ok(()) };
                        let result = match validation {
                            Ok(()) => state.uis.event(connection.id, params).await,
                            Err(error) => Err(error),
                        };
                        match result {
                            Ok(value) => {
                                if let Some(command) = params["request"].as_u64().and_then(|n| pending.remove(&n)) {
                                    let result = if let Some(error) = params.get("error") {
                                        serde_json::from_value::<ApiError>(error.clone()).map_or_else(|_| Err(ui_registry::invalid("invalid UI error")), Err)
                                    } else { Ok(params.clone()) };
                                    let _ = command.reply.send(result);
                                }
                                value
                            }
                            Err(error) => {
                                if !send(&mut io, json!({"id":id,"error":error})).await { return; }
                                continue;
                            }
                        }
                    }
                    "ui.toast" | "ui.focus" | "ui.place" | "ui.owner_tab" => {
                        if requests.len() >= 16 {
                            if !send(&mut io, json!({"id":id,"error":ui_registry::unavailable()})).await { return; }
                        } else {
                            let registry = state.uis.clone();
                            requests.spawn(async move { (id, registry.route(request.method, request.params).await) });
                        }
                        continue;
                    }
                    "delivery.probe" => {
                        if requests.len() >= 16 {
                            if !send(&mut io, failure(id, "busy", "too many requests", "retry later")).await { return; }
                        } else {
                            requests.spawn(async move { (id, crate::delivery_probe::run().await) });
                        }
                        continue;
                    }
                    "health" => state.health_snapshot(),
                    "health.watch" => {
                        let value = state.health_watch_snapshot();
                        model_watches.insert(request.method.clone(), (json!({}), value["rev"].clone()));
                        last_event = Instant::now();
                        json!({"sub":6,"snapshot":value})
                    }
                    "ui.want" => {
                        match state.model.want(&request.params) {
                            Ok(mut value) => {value["stream"]=json!(state.model_root.join("ui/state.json"));value},
                            Err(error) => {if !send(&mut io,json!({"id":id,"error":error})).await {return;} continue;}
                        }
                    }
                    "ui.toast.ack" => {
                        if requests.len() >= 16 {
                            if !send(&mut io, failure(id, "busy", "too many requests", "retry later")).await { return; }
                        } else {
                            let registry = state.uis.clone();
                            requests.spawn(async move {
                                let result = tokio::task::spawn_blocking(move || registry.toast_ack(&request.params)).await
                                    .unwrap_or_else(|_| Err(ui_registry::unavailable()));
                                (id, result)
                            });
                        }
                        continue;
                    }
                    "steering.get" | "steering.preview" | "steering.apply" | "steering.dispatch" | "steering.ack" | "steering.guard" | "steering.stop" | "steering.reset" => {
                        if requests.len() >= 16 {
                            if !send(&mut io, failure(id, "busy", "too many requests", "retry later")).await { return; }
                        } else {
                            requests.spawn(async move {
                                let result = tokio::task::spawn_blocking(move || crate::steering::request(&request.method, &request.params)).await
                                    .unwrap_or_else(|_| Err(ApiError {code:"steering_unavailable".into(),message:"read worker failed".into(),hint:"retry".into()}));
                                (id, result)
                            });
                        }
                        continue;
                    }
                    "notes.read" | "notes.clear" => {
                        if requests.len() >= 16 {
                            if !send(&mut io, failure(id, "busy", "too many requests", "retry later")).await { return; }
                        } else {
                            let root = state.model_root.clone(); let model = state.model.clone();
                            requests.spawn(async move {
                                let result = tokio::task::spawn_blocking(move || crate::read_model::mark(&root, &model, &request.method, &request.params)).await
                                    .unwrap_or_else(|_| Err(ApiError {code:"write_failed".into(),message:"note worker failed".into(),hint:"retry".into()}));
                                (id, result)
                            });
                        }
                        continue;
                    }
                    "attention.get" | "attention.watch" | "machines.get" | "machines.watch" | "project.overview" | "notes.list" | "notes.watch" => {
                        match state.model.request(&request.method, &request.params) {
                            Ok(value) => {
                                if request.method.ends_with(".watch") {
                                    let (_, sub) = watch_event(&request.method);
                                    state.model.watch(connection.id,&request.method,&request.params);
                                    model_watches.insert(request.method.clone(), (request.params.clone(), value["rev"].clone()));
                                    last_event = Instant::now(); json!({"sub":sub,"snapshot":value})
                                } else { value }
                            }
                            Err(error) => { if !send(&mut io, json!({"id":id,"error":error})).await { return; } continue; }
                        }
                    }
                    "inventory.get" | "inventory.watch" => {
                        let p = state.shared.read();
                        let Some(snapshot) = p.snapshot else {
                            if !send(&mut io, failure(id, "inventory_unavailable", "no inventory snapshot yet", "retry after the mux connects")).await { return; }
                            continue;
                        };
                        if request.method == "inventory.watch" {
                            watch = true;
                            last_rev = Some(snapshot.rev.clone());
                            last_event = Instant::now();
                            json!({"sub": 1, "snapshot": &*snapshot})
                        } else { json!(&*snapshot) }
                    }
                    _ => {
                        if !send(&mut io, failure(id, "unknown_method", "unknown API method", "call hello for the method list")).await { return; }
                        continue;
                    }
                };
                let mut reply = json!({"id": id, "result": result});
                if reply.to_string().len() > MAX_LINE {
                    watch = false;
                    model_watches.remove(&request.method);
                    reply = failure(id, "response_too_large", "response exceeds API line limit", "narrow the project or host filter");
                }
                if !send(&mut io, reply).await { return; }
            }
            _ = tick.tick() => {
                if !io.read_buffer().is_empty() {
                    let at = partial_since.get_or_insert_with(Instant::now);
                    if at.elapsed() >= Duration::from_secs(5) { return; }
                }
                pending.retain(|_, command| !command.reply.is_closed());
                if !watch && !registered && model_watches.is_empty() {
                    if requests.is_empty() && last_request.elapsed() >= Duration::from_secs(5) { return; }
                    continue;
                }
                let inventory_waiting = watch && state.shared.read().snapshot.as_ref().is_some_and(|s| Some(&s.rev) != last_rev.as_ref());
                if !model_watches.is_empty() && last_event.elapsed() >= CHANGE_GAP && !(prefer_inventory && inventory_waiting) {
                    let methods: Vec<_> = model_watches.keys().cloned().collect();
                    let mut sent = false;
                    for offset in 0..methods.len() {
                        let index = (model_cursor + offset) % methods.len();
                        let method = &methods[index];
                        let (params, revision) = model_watches.get_mut(method).unwrap();
                        let (value, next_revision) = if method == "health.watch" {
                            let value = state.health_watch_snapshot();
                            let revision = value["rev"].clone();
                            (value, revision)
                        } else {
                            let Ok(value) = state.model.get(method, params) else { continue };
                            let revision = value["rev"].clone();
                            (value, revision)
                        };
                        if next_revision == *revision { continue; }
                        *revision = next_revision;
                        let (event, sub) = watch_event(method);
                        if !send(&mut io, json!({"event":event,"sub":sub,"data":value})).await {return;}
                        model_cursor = (index + 1) % methods.len();
                        prefer_inventory = true;
                        sent = true;
                        break; // One event per connection per interval, fairly across subscriptions.
                    }
                    if sent { last_event = Instant::now(); continue; }
                }
                if (registered || !model_watches.is_empty()) && !watch {
                    if last_event.elapsed() >= HEARTBEAT {
                        if !send(&mut io, json!({"event":"heartbeat","sub":if registered {2} else {watch_event(model_watches.keys().next().unwrap()).1},"data":{"at":crate::now_ms()}})).await { return; }
                        last_event = Instant::now();
                    }
                    continue;
                }
                let p = state.shared.read();
                let changed = p.snapshot.as_ref().is_some_and(|s| Some(&s.rev) != last_rev.as_ref());
                let event = if changed && last_event.elapsed() >= CHANGE_GAP {
                    let snapshot = p.snapshot.unwrap();
                    last_rev = Some(snapshot.rev.clone());
                    json!({"event": "inventory.changed", "sub": 1, "data": &*snapshot})
                } else if last_event.elapsed() >= HEARTBEAT {
                    json!({"event": "heartbeat", "sub": 1, "data": {"rev": last_rev, "at": crate::now_ms()}})
                } else { continue };
                if !send(&mut io, event).await { return; }
                prefer_inventory = false;
                last_event = Instant::now();
            }
        }
    }
}

#[cfg(test)]
fn start_at(
    path: &Path,
    shared: Published,
    version: String,
    health: HealthSource,
) -> io::Result<Server> {
    start_server(path, shared, version, health, false)
}

#[cfg(test)]
#[path = "notify_ui_tests.rs"]
mod notify_ui_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::os::unix::net::UnixStream as BlockingStream;
    use std::process::{Command, Stdio};
    use vega_herdr::mux::inventory::Snapshot;

    fn view(rev: &str) -> Snapshot {
        Snapshot {
            schema: 1,
            at: 123,
            rev: rev.into(),
            stream: None,
            terminals: vec![],
        }
    }
    fn healthy() -> (String, Option<u64>, Option<u64>) {
        ("local".into(), Some(123), Some(4))
    }
    pub(super) fn fixture() -> (tempfile::TempDir, PathBuf, Published, Server) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("vega/vegad.sock");
        let shared = Published::default();
        shared.publish(view("first"));
        let server = start_at(&path, shared.clone(), "fixture".into(), healthy).unwrap();
        (dir, path, shared, server)
    }
    fn raw(path: &Path) -> BufReader<BlockingStream> {
        let stream = BlockingStream::connect(path).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(8)))
            .unwrap();
        BufReader::new(stream)
    }
    fn request(io: &mut BufReader<BlockingStream>, value: Value) -> Value {
        writeln!(io.get_mut(), "{value}").unwrap();
        let mut line = String::new();
        io.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap()
    }

    #[test]
    fn steering_errors_keep_the_connection_usable() {
        let (_dir, path, _, _server) = fixture();
        let mut client = vega_api::Client::connect(&path).unwrap();
        for params in [json!({"project":"missing/steering-fixture"}), json!({"project":"p","bead":""}), json!({"project":"p","unknown":true})] {
            let error = client.call("steering.get", params).unwrap_err();
            assert_eq!(error.get_ref().unwrap().downcast_ref::<ApiError>().unwrap().code, "steering_unavailable");
            assert!(client.call("health", json!({})).unwrap().is_object());
        }
    }

    #[test]
    fn steering_mutations_reject_bad_requests_without_disconnect() {
        let (_dir,path,_,_server)=fixture();
        let mut client=vega_api::Client::connect(&path).unwrap();
        for (method,params) in [
            ("steering.preview",json!({"project":"p","bead":"a","action":"go","unknown":true})),
            ("steering.preview",json!({"project":"p","bead":"","action":"hold"})),
            ("steering.apply",json!({"project":"p","preview":""})),
            ("steering.apply",json!({"project":"p","preview":"id","bead":"a"})),
        ] {
            let error=client.call(method,params).unwrap_err();
            assert_eq!(error.get_ref().unwrap().downcast_ref::<ApiError>().unwrap().code,"steering_unavailable");
            assert!(client.call("health",json!({})).unwrap().is_object());
        }
    }

    #[test]
    fn two_clients_schemas_errors_and_private_socket() {
        let (_dir, path, _shared, server) = fixture();
        assert_eq!(
            fs::metadata(path.parent().unwrap()).unwrap().mode() & 0o777,
            0o700
        );
        assert_eq!(fs::metadata(&path).unwrap().mode() & 0o777, 0o600);
        assert_eq!(bind(&path).unwrap_err().kind(), io::ErrorKind::AddrInUse);
        let mut a = vega_api::Client::connect(&path).unwrap();
        let mut b = vega_api::Client::connect(&path).unwrap();
        let hello: Hello = serde_json::from_value(a.call("hello", json!({})).unwrap()).unwrap();
        assert_eq!(hello.schema, SCHEMA);
        assert_eq!(hello.methods.len(), METHODS.len());
        let health: Health = serde_json::from_value(b.call("health", json!({})).unwrap()).unwrap();
        assert_eq!(health.last_loop_ms, Some(4));
        assert!(health.inventory_age_ms.is_none());
        let inventory = a.call("inventory.get", json!({})).unwrap();
        assert_eq!(inventory["schema"], 1);
        assert!(inventory["rev"].is_string());
        assert!(inventory["terminals"].is_array());
        assert!(inventory["at"].is_number());
        assert!(inventory.get("stream").is_some());
        let subscription = b.call("inventory.watch", json!({})).unwrap();
        assert_eq!(subscription["snapshot"], inventory);
        assert_eq!(subscription["sub"], 1);
        let mut raw = raw(&path);
        let reply: Reply =
            serde_json::from_value(request(&mut raw, json!({"id": 8, "method": "health"})))
                .unwrap();
        assert!(matches!(reply, Reply::Error { error, id } if id == 8 && !error.hint.is_empty()));
        request(&mut raw, json!({"id": 9, "method": "hello"}));
        for value in [
            json!({"id": 10, "method": "missing"}),
            json!({"id": 11, "method": "health", "params": []}),
        ] {
            let reply: Reply = serde_json::from_value(request(&mut raw, value)).unwrap();
            assert!(
                matches!(reply, Reply::Error { error, .. } if !error.code.is_empty() && !error.message.is_empty() && !error.hint.is_empty())
            );
        }
        drop(server);
        assert!(!path.exists());
    }

    #[test]
    fn health_and_errors_are_available_before_the_first_inventory() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("vega/vegad.sock");
        let _server = start_at(&path, Published::default(), "fixture".into(), || {
            ("starting".into(), None, None)
        })
        .unwrap();
        let mut client = vega_api::Client::connect(&path).unwrap();
        let health: Health =
            serde_json::from_value(client.call("health", json!({})).unwrap()).unwrap();
        assert!(health.inventory_age_ms.is_none());
        assert!(health.last_loop_at_ms.is_none());
        assert!(health.last_loop_ms.is_none());
        for method in ["inventory.get", "inventory.watch"] {
            let error = client.call(method, json!({})).unwrap_err();
            let error = error.get_ref().unwrap().downcast_ref::<ApiError>().unwrap();
            assert!(!error.code.is_empty());
            assert!(!error.message.is_empty());
            assert!(!error.hint.is_empty());
        }
    }

    #[test]
    fn oversized_and_partial_lines_do_not_block_other_clients() {
        let (_dir, path, _, _server) = fixture();
        let mut slow = raw(&path);
        slow.get_mut().write_all(b"{\"id\":").unwrap();
        let mut oversized = raw(&path);
        oversized
            .get_mut()
            .write_all(&vec![b'x'; MAX_LINE + 1])
            .unwrap();
        let mut line = String::new();
        oversized.read_line(&mut line).unwrap();
        assert!(matches!(
            serde_json::from_str::<Reply>(&line).unwrap(),
            Reply::Error { .. }
        ));
        let mut good = vega_api::Client::connect(&path).unwrap();
        good.call("health", json!({})).unwrap();
        // A partial request has a total deadline, even when it never ends in a newline.
        let mut pending = Vec::new();
        assert_eq!(slow.read_to_end(&mut pending).unwrap(), 0);
    }

    #[test]
    fn slow_reader_is_disconnected_while_other_clients_work() {
        let (_dir, path, shared, server) = fixture();
        let mut large = view("large");
        let mut terminal =
            vega_herdr::mux::hc::terminal(&json!({"address": "t1", "state": "live"})).unwrap();
        terminal.title = "x".repeat(256 * 1024);
        large.terminals.push(terminal);
        shared.publish(large);
        let mut slow = raw(&path);
        socket2::SockRef::from(slow.get_ref())
            .set_recv_buffer_size(4096)
            .unwrap();
        request(&mut slow, json!({"id": 1, "method": "hello"}));
        for id in 2..40 {
            // The server may already have dropped the stalled reader (Linux: ECONNRESET).
            if writeln!(
                slow.get_mut(),
                "{}",
                json!({"id": id, "method": "inventory.get"})
            )
            .is_err()
            {
                break;
            }
        }
        let mut good = vega_api::Client::connect(&path).unwrap();
        good.call("health", json!({})).unwrap();
        // Wait for the peer to close without draining its receive buffer. Draining
        // early would release backpressure and change the behavior being tested.
        server.disconnected.recv_timeout(Duration::from_secs(8)).unwrap();
        let mut bytes = vec![];
        let result = slow.read_to_end(&mut bytes);
        assert!(
            result.is_ok() || result.is_err_and(|e| e.kind() == io::ErrorKind::ConnectionReset)
        );
        assert!(
            bytes.len() < 38 * 256 * 1024,
            "bounded writes must disconnect the stalled reader"
        );
        good.call("health", json!({})).unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn watches_coalesce_changes_and_heartbeat_without_new_producer() {
        let shared = Published::default();
        shared.publish(view("first"));
        let state = Arc::new(State {
            shared: shared.clone(),
            model: Default::default(),
            model_root: PathBuf::new(),
            version: "fixture".into(),
            host: "fixture".into(),
            started: Instant::now(),
            health: healthy,
            uis: Arc::new(Registry::new(false, Default::default(), PathBuf::new())),
            next_connection: AtomicU64::new(1),
        });
        let (client, server) = UnixStream::pair().unwrap();
        let task = tokio::spawn(async move { serve(server, &state).await });
        let mut client = Framed::new(client, LinesCodec::new());
        for (id, method) in [(1, "hello"), (2, "inventory.watch")] {
            client.send(json!({"id":id,"method":method}).to_string()).await.unwrap();
            let reply: Value = serde_json::from_str(&client.next().await.unwrap().unwrap()).unwrap();
            assert_eq!(reply["id"], id);
        }
        // Both producer updates happen on the server's runtime without yielding.
        // All timing assertions use that same paused clock, before reading frames.
        shared.publish(view("second"));
        shared.publish(view("third"));
        assert!(tokio::time::timeout(CHANGE_GAP - Duration::from_millis(100), client.next()).await.is_err());
        let event: Value = serde_json::from_str(&client.next().await.unwrap().unwrap()).unwrap();
        assert_eq!(event["event"], "inventory.changed");
        assert_eq!(event["sub"], 1);
        assert_eq!(event["data"]["rev"], "third");
        assert_eq!(event["data"]["schema"], 1);
        shared.publish(view("fourth"));
        assert!(tokio::time::timeout(CHANGE_GAP - Duration::from_millis(100), client.next()).await.is_err());
        let next: Value = serde_json::from_str(&client.next().await.unwrap().unwrap()).unwrap();
        assert_eq!(next["event"], "inventory.changed");
        assert_eq!(next["data"]["rev"], "fourth");
        assert!(tokio::time::timeout(HEARTBEAT - Duration::from_millis(100), client.next()).await.is_err());
        let beat: Value = serde_json::from_str(&client.next().await.unwrap().unwrap()).unwrap();
        assert_eq!(beat["event"], "heartbeat");
        assert_eq!(beat["sub"], 1);
        assert_eq!(beat["data"]["rev"], next["data"]["rev"]);
        assert!(beat["data"]["at"].is_number());
        drop(client);
        task.await.unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn machine_and_health_watches_coalesce_share_budget_and_ignore_clocks() {
        static STATUS: AtomicU64 = AtomicU64::new(0);
        static CALLS: AtomicU64 = AtomicU64::new(0);
        fn source() -> (String, Option<u64>, Option<u64>) {
            let calls = CALLS.fetch_add(1, Ordering::Relaxed);
            (format!("state-{}", STATUS.load(Ordering::Relaxed)), Some(calls), Some(calls))
        }
        let model = crate::read_model::Shared::default();
        let data = |rev| json!({"rev":rev,"at_ms":crate::now_ms(),"machines":{"rev":rev,"rows":[{"name":"fixture","paused":rev == 3}]}});
        model.publish(data(1));
        let state = Arc::new(State {
            shared: Published::default(), model: model.clone(), model_root: PathBuf::new(),
            version: "fixture".into(), host: "fixture".into(), started: Instant::now(), health: source,
            uis: Arc::new(Registry::new(false, model.clone(), PathBuf::new())),
            next_connection: AtomicU64::new(1),
        });
        let (client, server) = UnixStream::pair().unwrap();
        let task = tokio::spawn(async move { serve(server, &state).await });
        let mut client = Framed::new(client, LinesCodec::new());
        client.send(json!({"id":1,"method":"hello"}).to_string()).await.unwrap();
        let hello: Value = serde_json::from_str(&client.next().await.unwrap().unwrap()).unwrap();
        assert_eq!(hello["result"]["host"], "fixture");
        tokio::time::advance(Duration::from_secs(3)).await;
        tokio::task::yield_now().await;
        assert_eq!(CALLS.load(Ordering::Relaxed), 0, "no health producer without a watcher");
        for (id, method, sub) in [(2, "health.watch", 6), (3, "machines.watch", 5)] {
            client.send(json!({"id":id,"method":method}).to_string()).await.unwrap();
            let reply: Value = serde_json::from_str(&client.next().await.unwrap().unwrap()).unwrap();
            assert_eq!(reply["result"]["sub"], sub);
            assert!(!reply["result"]["snapshot"]["rev"].is_null());
        }
        STATUS.store(1, Ordering::Relaxed);
        model.publish(data(2));
        STATUS.store(2, Ordering::Relaxed);
        model.publish(data(3));
        let mut events = std::collections::BTreeSet::new();
        for _ in 0..2 {
            assert!(tokio::time::timeout(CHANGE_GAP - Duration::from_millis(100), client.next()).await.is_err());
            let event: Value = serde_json::from_str(&client.next().await.unwrap().unwrap()).unwrap();
            match event["event"].as_str().unwrap() {
                "health.changed" => {
                    assert_eq!(event["sub"], 6);
                    assert_eq!(event["data"]["broker"], "state-2");
                }
                "machines.changed" => {
                    assert_eq!(event["sub"], 5);
                    assert_eq!(event["data"]["rev"], 3);
                    assert_eq!(event["data"]["rows"][0]["paused"], true);
                }
                other => panic!("unexpected event {other}"),
            }
            events.insert(event["event"].as_str().unwrap().to_owned());
        }
        assert_eq!(events.len(), 2);
        // Refresh clocks with the same material machine revision. Loop sample
        // clocks also change on every source call, but neither emits a change.
        model.publish(data(3));
        assert!(tokio::time::timeout(HEARTBEAT - Duration::from_millis(100), client.next()).await.is_err());
        let event: Value = serde_json::from_str(&client.next().await.unwrap().unwrap()).unwrap();
        assert_eq!(event["event"], "heartbeat");
        drop(client);
        task.await.unwrap();
        let calls = CALLS.load(Ordering::Relaxed);
        tokio::time::advance(Duration::from_secs(60)).await;
        assert_eq!(CALLS.load(Ordering::Relaxed), calls);
    }

    #[test]
    fn client_limit_releases_slots_and_peer_uid_is_checked() {
        let (_dir, path, _, server) = fixture();
        let mut clients = Vec::new();
        for _ in 0..MAX_CLIENTS {
            let mut client = vega_api::Client::connect(&path).unwrap();
            client.call("inventory.watch", json!({})).unwrap();
            clients.push(client);
        }
        assert!(vega_api::Client::connect(&path).is_err());
        drop(clients);
        for _ in 0..MAX_CLIENTS {
            server.disconnected.recv_timeout(Duration::from_secs(8)).unwrap();
        }
        assert!(vega_api::Client::connect(&path).is_ok());
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        let (a, _b) = BlockingStream::pair().unwrap();
        a.set_nonblocking(true).unwrap();
        let stream = UnixStream::from_std(a).unwrap();
        // SAFETY: geteuid has no preconditions.
        let uid = unsafe { libc::geteuid() };
        assert!(allowed_peer(&stream, uid));
        assert!(!allowed_peer(&stream, uid.wrapping_add(1)));
    }

    #[test]
    fn stale_socket_is_replaced_but_files_and_symlinks_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("vega/vegad.sock");
        fs::create_dir(path.parent().unwrap()).unwrap();
        // Never listen: a concurrent process spawn can inherit a listener until
        // exec, keeping it alive after drop and making the stale probe succeed.
        // A bound-only socket refuses connections even while inherited.
        let socket = socket2::Socket::new(socket2::Domain::UNIX, socket2::Type::STREAM, None)
            .unwrap();
        socket.bind(&socket2::SockAddr::unix(&path).unwrap()).unwrap();
        drop(socket);
        let (listener, cleanup) = bind(&path).unwrap();
        drop(listener);
        drop(cleanup);
        fs::write(&path, b"keep").unwrap();
        assert!(bind(&path).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"keep");
        fs::remove_file(&path).unwrap();
        std::os::unix::fs::symlink(dir.path(), &path).unwrap();
        assert!(bind(&path).is_err());
    }

    #[test]
    fn listener_and_probe_are_close_on_exec_including_tokio_conversion() {
        use std::os::fd::AsRawFd;
        fn cloexec(fd: std::os::fd::RawFd) {
            // SAFETY: F_GETFD only reads flags on these owned open fds.
            let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
            assert!(flags >= 0);
            assert_ne!(flags & libc::FD_CLOEXEC, 0);
        }
        let dir = tempfile::tempdir().unwrap();
        let (listener, _cleanup) = bind(&dir.path().join("vegad.sock")).unwrap();
        cloexec(listener.as_raw_fd());
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        let listener = UnixListener::from_std(listener).unwrap();
        cloexec(listener.as_raw_fd());
        let probe =
            socket2::Socket::new(socket2::Domain::UNIX, socket2::Type::STREAM, None).unwrap();
        cloexec(probe.as_raw_fd());
    }

    #[tokio::test]
    async fn desktop_ticks_coalesce_without_waiting_for_the_api_or_the_sampler() {
        let api = Maintained {
            task: tokio::spawn(std::future::pending::<()>()),
            ticks: Default::default(),
        };
        api.sample_input(); // Recovery has not established the endpoint yet.
        let (sender, mut receiver) = mpsc::channel(1);
        api.ticks.set(sender).unwrap();
        api.sample_input();
        api.sample_input();
        assert_eq!(receiver.try_recv(), Ok(()));
        assert_eq!(receiver.try_recv(), Err(mpsc::error::TryRecvError::Empty));
        api.sample_input();
        assert_eq!(receiver.try_recv(), Ok(()));
        drop(receiver);
        api.sample_input();
        api.stop().await;
    }

    #[tokio::test(start_paused = true)]
    async fn startup_retries_report_foreign_listener_without_unlinking_it() {
        let (_dir, path, _, _foreign) = fixture();
        let inode = fs::metadata(&path).unwrap().ino();
        let started = tokio::time::Instant::now();
        let error = retry_start(|| start_at(&path, Published::default(), "new".into(), healthy))
            .await
            .err()
            .expect("foreign listener must refuse startup");
        assert_eq!(error.kind(), io::ErrorKind::AddrInUse);
        assert_eq!(tokio::time::Instant::now() - started, START_RETRY_WINDOW);
        assert_eq!(fs::metadata(&path).unwrap().ino(), inode);
        let mut client = vega_api::Client::connect(&path).unwrap();
        assert_eq!(
            client.call("hello", json!({})).unwrap()["version"],
            "fixture"
        );
        client.call("health", json!({})).unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn startup_recovers_after_slow_retry_and_reports_only_once() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("vegad.sock");
        let mut unavailable = 0;
        let mut recovered = 0;
        let mut attempts = 0;
        let started = tokio::time::Instant::now();
        let mut attempt = || {
            attempts += 1;
            // Model two full busy windows without dropping a live fixture:
            // another test's concurrent fork could inherit that fixture and
            // outlive this test's accelerated clock.
            let busy = attempts < 3;
            let path = &path;
            retry_start(move || {
                if busy {
                    Err(io::Error::new(io::ErrorKind::AddrInUse, "fixture busy"))
                } else {
                    start_at(path, Published::default(), "recovered".into(), healthy)
                }
            })
        };
        let initial = attempt().await;
        let server = recover(
            initial,
            attempt,
            |error| {
                if error.is_some() {
                    unavailable += 1;
                } else {
                    recovered += 1;
                }
            },
        )
        .await;
        assert_eq!((unavailable, recovered, attempts), (1, 1, 3));
        assert_eq!(
            tokio::time::Instant::now() - started,
            2 * (START_RETRY_WINDOW + RECOVERY_GAP)
        );
        let mut client = vega_api::Client::connect(&path).unwrap();
        assert_eq!(
            client.call("hello", json!({})).unwrap()["version"],
            "recovered"
        );
        client.call("health", json!({})).unwrap();
        drop(server);
    }

    #[test]
    fn maintained_shutdown_finishes_before_releasing_the_relay_lock() {
        let root = tempfile::tempdir().unwrap();
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "api::tests::shutdown_fixture", "--nocapture"])
            .env_clear()
            .env("HOME", root.path())
            .env("XDG_CONFIG_HOME", root.path().join("config"))
            .env("XDG_STATE_HOME", root.path().join("state"))
            .env("XDG_RUNTIME_DIR", root.path().join("run"))
            .env("XDG_CACHE_HOME", root.path().join("cache"))
            .env("HC_SESSION", root.path().join("scratch-core"))
            .env("VEGA_POST_HOST", "shutdown-fixture")
            .env("VEGA_API_SHUTDOWN_FIXTURE", root.path())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[test]
    fn shutdown_fixture() {
        let Some(root) = std::env::var_os("VEGA_API_SHUTDOWN_FIXTURE").map(PathBuf::from) else {
            return;
        };
        let lock = crate::service::lock(false).unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let api = runtime.block_on(maintain(Published::default()));
        // Ensure the successful Server belongs to the maintenance task.
        runtime.block_on(tokio::task::yield_now());
        let endpoint = vega_api::endpoint().unwrap();
        let mut client = raw(&endpoint);
        request(&mut client, json!({"id":0,"method":"hello"}));
        let reply: Reply = serde_json::from_value(request(
            &mut client,
            json!({"id":1,"method":"health","params":{}}),
        ))
        .unwrap();
        assert!(matches!(reply, Reply::Success { .. }), "{reply:?}");
        runtime.block_on(api.stop());
        // The runtime remains alive, just as at relay return. Requesting abort
        // alone leaves the Server alive here on a current-thread runtime.
        assert!(!endpoint.exists(), "API socket survived completed shutdown");
        let mut line = String::new();
        match client.read_line(&mut line) {
            Ok(0) => (),
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::ConnectionReset | io::ErrorKind::BrokenPipe
                ) =>
            {}
            other => panic!("API connection survived shutdown: {other:?}"),
        }
        let contender = fs::File::options()
            .read(true)
            .write(true)
            .open(root.join("state/vega/post-relay-shutdown-fixture.lock"))
            .unwrap();
        assert!(matches!(
            contender.try_lock(),
            Err(fs::TryLockError::WouldBlock)
        ));
        drop(lock);
        contender.try_lock().unwrap();
    }

    // A controlled helper deliberately retains a duplicate across its exec.
    // No Rust code runs between fork and exec, only the fcntl in pre_exec.
    #[test]
    fn listener_holder_fixture() {
        use std::os::fd::FromRawFd;
        let Some(root) = std::env::var_os("VEGA_API_LISTENER_HOLDER") else {
            return;
        };
        let root = PathBuf::from(root);
        let fd = std::env::var("VEGA_API_LISTENER_FD")
            .unwrap()
            .parse()
            .unwrap();
        // SAFETY: the isolated parent transferred ownership of this fd at exec.
        let listener = unsafe { std::os::unix::net::UnixListener::from_raw_fd(fd) };
        fs::write(root.join("holder-ready"), b"").unwrap();
        let until = Instant::now() + Duration::from_secs(20);
        while !root.join("release-holder").exists() {
            assert!(Instant::now() < until, "holder release deadline");
            let state = fs::read_to_string(root.join("state/vega/post-relay-api-fixture.api.json"))
                .unwrap_or_default();
            if state.contains("unavailable:") {
                fs::write(root.join("retrying"), b"").unwrap();
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        drop(listener);
    }

    // This child uses the real service lock and reexec function, in scratch XDG dirs.
    #[test]
    fn exec_fixture() {
        let Some(root) = std::env::var_os("VEGA_API_EXEC_FIXTURE") else {
            return;
        };
        let root = PathBuf::from(root);
        let lock = crate::service::lock(false).unwrap();
        let phase = if root.join("upgrade").exists() {
            "after"
        } else {
            "before"
        };
        let shared = Published::default();
        shared.publish(view(phase));
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        // Use the relay's recovery path too, so a loaded test host may release
        // the helper after the fast retry window without losing the endpoint.
        let server = runtime.block_on(async {
            let initial = start(shared.clone()).await;
            recover(initial, || start(shared.clone()), |_| {}).await
        });
        if phase == "before" && std::env::var_os("VEGA_API_HOLD_LISTENER").is_some() {
            use std::os::unix::process::CommandExt;
            let fd = server.listener_fd;
            let mut command = Command::new(std::env::current_exe().unwrap());
            command
                .args([
                    "--exact",
                    "api::tests::listener_holder_fixture",
                    "--nocapture",
                ])
                .env_clear()
                .env("HOME", &root)
                .env("XDG_STATE_HOME", root.join("state"))
                .env("XDG_CONFIG_HOME", root.join("config"))
                .env("XDG_RUNTIME_DIR", root.join("run"))
                .env("VEGA_API_LISTENER_HOLDER", &root)
                .env("VEGA_API_LISTENER_FD", fd.to_string())
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            // SAFETY: fcntl is async-signal-safe. This clears only the child's
            // descriptor flag; the daemon listener itself remains CLOEXEC.
            unsafe {
                command.pre_exec(move || {
                    if libc::fcntl(fd, libc::F_SETFD, 0) < 0 {
                        return Err(io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
            #[expect(
                clippy::zombie_processes,
                reason = "the new image reaps this helper with waitpid after exec"
            )]
            let child = command.spawn().unwrap();
            fs::write(root.join("holder-pid"), child.id().to_string()).unwrap();
            let until = Instant::now() + Duration::from_secs(10);
            while !root.join("holder-ready").exists() {
                assert!(Instant::now() < until, "holder readiness deadline");
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        // Existence must mean the complete readiness record is readable.
        let ready = root.join("ready.tmp");
        fs::write(&ready, std::process::id().to_string()).unwrap();
        fs::rename(ready, root.join(phase)).unwrap();
        let until = Instant::now() + Duration::from_secs(20);
        loop {
            assert!(Instant::now() < until, "fixture deadline");
            if root.join("stop").exists() {
                if let Ok(pid) = fs::read_to_string(root.join("holder-pid")) {
                    let pid: libc::pid_t = pid.parse().unwrap();
                    // SAFETY: wait only for the scratch child this process spawned before exec.
                    assert_eq!(unsafe { libc::waitpid(pid, std::ptr::null_mut(), 0) }, pid);
                }
                return;
            }
            if phase == "before" && root.join("upgrade").exists() {
                panic!(
                    "{}",
                    crate::service::reexec(&lock, &std::env::current_exe().unwrap())
                );
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn reconnect_after_real_self_exec_keeps_pid_and_gets_snapshot() {
        self_exec(false);
    }

    #[test]
    fn startup_recovers_inherited_listener_after_real_self_exec() {
        self_exec(true);
    }

    fn self_exec(hold_listener: bool) {
        struct ChildGuard(Option<std::process::Child>, PathBuf);
        impl Drop for ChildGuard {
            fn drop(&mut self) {
                let _ = fs::write(self.1.join("release-holder"), b"");
                if let Some(mut child) = self.0.take() {
                    let _ = child.kill();
                    let _ = child.wait();
                }
            }
        }
        let root = tempfile::tempdir().unwrap();
        // Concurrent Cargo runs may replace their output while this child execs.
        let executable = root.path().join("exec-fixture");
        fs::copy(std::env::current_exe().unwrap(), &executable).unwrap();
        let mut command = Command::new(executable);
        command.env_clear();
        if hold_listener {
            command.env("VEGA_API_HOLD_LISTENER", "1");
        }
        let child = command
            .args(["--exact", "api::tests::exec_fixture", "--nocapture"])
            .env("HOME", root.path())
            .env("XDG_STATE_HOME", root.path().join("state"))
            .env("XDG_CONFIG_HOME", root.path().join("config"))
            .env("XDG_RUNTIME_DIR", root.path().join("run"))
            .env("VEGA_POST_HOST", "api-fixture")
            .env("VEGA_API_EXEC_FIXTURE", root.path())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut child = ChildGuard(Some(child), root.path().into());
        let mut wait_file = |name| {
            let until = Instant::now() + Duration::from_secs(if name == "after" { 45 } else { 10 });
            while !root.path().join(name).exists() {
                let exited = child.0.as_mut().unwrap().try_wait().unwrap().is_some();
                if exited || Instant::now() >= until {
                    let mut process = child.0.take().unwrap();
                    let _ = process.kill();
                    let output = process.wait_with_output().unwrap();
                    panic!(
                        "waiting for {name}: {}: {}",
                        output.status,
                        String::from_utf8_lossy(&output.stderr)
                    );
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        wait_file("before");
        let path = root.path().join("run/vega/vegad.sock");
        let mut client = vega_api::Client::connect(&path).unwrap();
        let before = client.call("inventory.watch", json!({})).unwrap();
        let inode = fs::metadata(&path).unwrap().ino();
        fs::write(root.path().join("upgrade"), b"").unwrap();
        if hold_listener {
            wait_file("retrying");
            assert_eq!(fs::metadata(&path).unwrap().ino(), inode);
            assert!(
                BlockingStream::connect(&path).is_ok(),
                "helper still holds the listener"
            );
            fs::write(root.path().join("release-holder"), b"").unwrap();
        }
        wait_file("after");
        // Events already queued before exec are legal. Drain them through EOF.
        let until = Instant::now() + Duration::from_secs(8);
        while client.event().is_ok() {
            assert!(Instant::now() < until, "exec must drop established clients");
        }
        let mut client = vega_api::Client::connect(&path).unwrap();
        client.call("hello", json!({})).unwrap();
        client.call("health", json!({})).unwrap();
        let after = client.call("inventory.watch", json!({})).unwrap();
        assert_ne!(before["snapshot"]["rev"], after["snapshot"]["rev"]);
        assert_eq!(
            fs::read(root.path().join("before")).unwrap(),
            fs::read(root.path().join("after")).unwrap()
        );
        assert_eq!(
            fs::read_to_string(root.path().join("after")).unwrap(),
            child.0.as_ref().unwrap().id().to_string()
        );
        fs::write(root.path().join("stop"), b"").unwrap();
        let output = child.0.take().unwrap().wait_with_output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn ui(path: &Path, kind: &str, at: u64) -> vega_api::Client {
        let mut client = vega_api::Client::connect(path).unwrap();
        client
            .call(
                "ui.register",
                json!({"kind":kind,"host":"fixture","can":["focus","place","toast"]}),
            )
            .unwrap();
        client
            .call("ui.event", json!({"event":"human","at":at}))
            .unwrap();
        client
    }

    #[test]
    fn builtin_adapter_uses_existing_terminals_and_enriches_spaces() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir_all(root.join("bin")).unwrap();
        fs::create_dir_all(root.join("config/herdr-app")).unwrap();
        fs::create_dir_all(root.join("config/vega")).unwrap();
        fs::write(root.join("config/vega/paused-machines"), "asleep\n").unwrap();
        let _app =
            std::os::unix::net::UnixListener::bind(root.join("config/herdr-app/herdr-app.sock"))
                .unwrap();
        let hc = include_str!("../../mux/tests/fixtures/hc.py").replace(" method=request['method']", " method=request['method']\n if method=='doc.get':\n  emit({'version':1,'value':{'spaces':[{'id':'s1','folder':'/repo','name':'fixture'}]}});sys.exit(0)");
        let app = include_str!("../../mux/tests/fixtures/app.py").replace("# Real space.new", "snapshot=json.loads((root/'app-ls.json').read_text())\nsnapshot['spaces'].append({'id':'s2','active':False,'tabs':[]})\n(root/'app-ls.json').write_text(json.dumps(snapshot))\n# Real space.new");
        for (name, source) in [("hc", hc.as_str()), ("herdr-app", app.as_str())] {
            fs::write(root.join("bin").join(name), source).unwrap();
            fs::set_permissions(
                root.join("bin").join(name),
                fs::Permissions::from_mode(0o755),
            )
            .unwrap();
        }
        fs::write(
            root.join("app-ls.json"),
            json!({"spaces":[{"id":"s1","active":true,"tabs":[]}]}).to_string(),
        )
        .unwrap();
        fs::write(root.join("terminals.json"), json!({"t8":{"address":"t8","state":"live","name":"worker","argv":["codex"],"cwd":"/repo","labels":{},"created_ms":0,"screen":"","cols":80,"rows":24}}).to_string()).unwrap();
        let out = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "api::tests::adapter_fixture", "--nocapture"])
            .env_clear()
            .env("HOME", root)
            .env("XDG_CONFIG_HOME", root.join("config"))
            .env("XDG_STATE_HOME", root.join("state"))
            .env("XDG_RUNTIME_DIR", root.join("run"))
            .env("HC_SESSION", "ui-fixture")
            .env("TEST_PARENT_PID", std::process::id().to_string())
            .env("VEGA_UI_FIXTURE", "1")
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", root.join("bin").display()),
            )
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        let terminals: Value =
            serde_json::from_slice(&fs::read(root.join("terminals.json")).unwrap()).unwrap();
        assert_eq!(terminals["t8"]["labels"]["herdr.space"], "s2");
        assert!(fs::read_to_string(root.join("app-calls"))
            .unwrap()
            .contains("agent.focus --terminal t8"));
    }

    #[test]
    fn adapter_fixture() {
        if std::env::var_os("VEGA_UI_FIXTURE").is_none() {
            return;
        }
        let path = vega_api::endpoint().unwrap();
        let _server =
            start_server(&path, Published::default(), "fixture".into(), healthy, true).unwrap();
        let mut client = vega_api::Client::connect(&path).unwrap();
        client.call("ui.focus", json!({"terminal":"t8"})).unwrap();
        let placed = client.call("ui.owner_tab", json!({"terminal":"t8"})).unwrap();
        assert_eq!(placed["where"]["herdr.space"], "vega:sp:t8");
        assert_eq!(placed["where"]["herdr.tab"], "adopt:tb:t8");
        let result = client
            .call(
                "ui.place",
                json!({"terminal":"t8","hint":{"kind":"tab","parent":"t7"}}),
            )
            .unwrap();
        assert_eq!(result["where"]["herdr.space"], "s1");
        for (terminal, code) in [("t8", "not_standalone"), ("asleep/t9", "machine_paused")] {
            let error = client.call("ui.owner_tab", json!({"terminal":terminal})).unwrap_err();
            assert_eq!(error.get_ref().unwrap().downcast_ref::<ApiError>().unwrap().code, code);
        }
        let result = client
            .call(
                "ui.place",
                json!({"terminal":"t8","hint":{"kind":"space","name":"worktree","parent":"t7"}}),
            )
            .unwrap();
        assert_eq!(result["where"]["herdr.space"], "s2");
        assert_eq!(result["where"]["herdr.tab"], "tb2");
        let terminals: Value = serde_json::from_slice(
            &fs::read(PathBuf::from(std::env::var_os("HOME").unwrap()).join("terminals.json"))
                .unwrap(),
        )
        .unwrap();
        assert!(
            terminals.get("t0").is_none(),
            "confirmed adoption removes the placeholder"
        );
        assert!(client
            .call("ui.toast", json!({"title":"not supported"}))
            .is_err());
        let mut agents = vec![json!({"labels":{"herdr.space":"s1"}})];
        crate::ui_adapter::enrich(&mut agents);
        assert_eq!(agents[0]["space_folder"], "/repo");
        assert_eq!(agents[0]["space_name"], "fixture");
        fs::remove_file(
            std::env::var_os("XDG_CONFIG_HOME")
                .map(PathBuf::from)
                .unwrap()
                .join("herdr-app/herdr-app.sock"),
        )
        .unwrap();
        let error = client
            .call("ui.focus", json!({"terminal":"t8"}))
            .unwrap_err();
        assert_eq!(
            error
                .get_ref()
                .unwrap()
                .downcast_ref::<ApiError>()
                .unwrap()
                .code,
            "ui_unavailable"
        );
    }
    fn ui_command(client: &mut vega_api::Client) -> vega_api::Event {
        loop {
            let event = client.event().unwrap();
            if event.event != "heartbeat" {
                return event;
            }
        }
    }
    fn acknowledge(client: &mut vega_api::Client, expected: &str) -> Value {
        let event = ui_command(client);
        assert_eq!(event.event, expected);
        let mut params = json!({"event":"done","request":event.data["request"]});
        if expected == "ui.place" {
            params["event"] = "placed".into();
            params["terminal"] = event.data["terminal"].clone();
            params["where"] = json!({"tab":"fixture"});
        }
        client.call("ui.event", params).unwrap();
        event.data
    }

    #[test]
    fn projection_toast_lease_and_ack_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("vegad.sock");
        let model = crate::read_model::Shared::default();
        let _server = start_model_server(&path, Published::default(), "fixture".into(), healthy,
            true, model, dir.path().into()).unwrap();
        let mut reader = vega_api::Client::connect(&path).unwrap();
        assert!(reader.call("hello", json!({})).unwrap()["methods"].as_array().unwrap().iter().any(|m| m == "ui.toast.ack"));
        reader.call("ui.want", json!({"client":"status","ttl_s":120,"toast":true})).unwrap();
        let target = path.clone();
        let caller = std::thread::spawn(move || {
            vega_herdr::ui::api::toast_at(&target, "fixture", "please review")
        });
        let limit = Instant::now() + Duration::from_secs(3);
        let id = loop {
            let rows = fs::read(dir.path().join("ui/toasts.json")).ok()
                .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok());
            if let Some(id) = rows.as_ref().and_then(|v| v["toasts"][0]["id"].as_str()) { break id.to_owned(); }
            assert!(Instant::now() < limit, "toast was not projected");
            std::thread::sleep(Duration::from_millis(5));
        };
        assert!(!caller.is_finished());
        assert_eq!(reader.call("ui.toast.ack", json!({"ids":[id]})).unwrap()["acknowledged"], 1);
        caller.join().unwrap().unwrap();
        assert_eq!(reader.call("ui.toast.ack", json!({"ids":[id]})).unwrap()["acknowledged"], 0);
        reader.call("ui.want", json!({"client":"status","ttl_s":0})).unwrap();
        assert!(vega_herdr::ui::api::toast_at(&path, "fixture", "no reader").is_err());
        assert!(!dir.path().join("ui/state.json").exists(), "toasts must not rewrite the large model");
    }

    #[test]
    fn human_events_persist_without_registration_and_validate_timestamps() {
        let (_dir, path, _, _server) = fixture();
        let file = path.parent().unwrap().join("uber/human.json");
        let at = crate::now_ms().saturating_sub(2000);
        // Each call can use a fresh connection, as `vega api call` does.
        for timestamp in [at, at - 1000, at] {
            vega_api::Client::connect(&path).unwrap()
                .call("ui.event", json!({"event":"human","at":timestamp})).unwrap();
            assert_eq!(vega_registry::uber_engaged::read_at(&file), Some((at / 1000) as i64));
        }
        let mut caller = vega_api::Client::connect(&path).unwrap();
        for params in [
            json!({"event":"human"}),
            json!({"event":"human","at":-1}),
            json!({"event":"human","at":"now"}),
            json!({"event":"human","at":1.5}),
            json!({"event":"human","at":crate::now_ms()+60_000}),
            json!({"event":"human","at":u64::MAX}),
            json!({"event":"human","at":at,"request":1}),
            json!({"event":"placed","terminal":"t7","where":{}}),
            json!({"event":"done"}),
        ] {
            let error = caller.call("ui.event", params).unwrap_err();
            assert_eq!(error.get_ref().unwrap().downcast_ref::<ApiError>().unwrap().code, "invalid_params");
        }
        assert_eq!(vega_registry::uber_engaged::read_at(&file), Some((at / 1000) as i64));
        assert!(caller.call("ui.focus", json!({"terminal":"t7"})).is_err());
    }

    #[test]
    fn registered_uis_select_latest_human_and_broadcast_toasts() {
        let (_dir, path, _, _server) = fixture();
        let mut a = ui(&path, "first", 20_100);
        let mut b = ui(&path, "second", 10_100);
        // This fixture has two registered UIs and no native adapter.
        // Neither generic UI may receive an owner_tab request.
        let error = vega_api::Client::connect(&path).unwrap()
            .call("ui.owner_tab", json!({"terminal":"t7"}))
            .unwrap_err();
        assert_eq!(error.get_ref().unwrap().downcast_ref::<ApiError>().unwrap().code, "ui_unavailable");
        // A stale event cannot move a UI's last input time backwards.
        a.call("ui.event", json!({"event":"human","at":1000})).unwrap();
        let target = path.clone();
        let focus = std::thread::spawn(move || {
            vega_api::Client::connect(&target)
                .unwrap()
                .call("ui.focus", json!({"terminal":"t7"}))
                .unwrap()
        });
        assert_eq!(acknowledge(&mut a, "ui.focus")["terminal"], "t7");
        focus.join().unwrap();
        b.call("ui.event", json!({"event":"human","at":30_100}))
            .unwrap();
        // Anonymous host input does not steal registered UI selection.
        vega_api::Client::connect(&path).unwrap()
            .call("ui.event", json!({"event":"human","at":40_000})).unwrap();
        assert_eq!(vega_registry::uber_engaged::read_at(&path.parent().unwrap().join("uber/human.json")), Some(40));
        let target = path.clone();
        let place = std::thread::spawn(move || {
            vega_api::Client::connect(&target)
                .unwrap()
                .call("ui.place", json!({"terminal":"t8","hint":{"kind":"tab"}}))
                .unwrap()
        });
        assert_eq!(acknowledge(&mut b, "ui.place")["terminal"], "t8");
        assert_eq!(place.join().unwrap()["where"]["tab"], "fixture");
        let toast = std::thread::spawn(move || {
            vega_api::Client::connect(&path)
                .unwrap()
                .call("ui.toast", json!({"title":"hello","body":"both screens"}))
                .unwrap()
        });
        assert_eq!(acknowledge(&mut a, "ui.toast")["title"], "hello");
        assert_eq!(acknowledge(&mut b, "ui.toast")["body"], "both screens");
        toast.join().unwrap();
    }

    #[test]
    fn no_ui_and_disconnect_mid_request_are_unavailable() {
        let (_dir, path, _, _server) = fixture();
        let mut caller = vega_api::Client::connect(&path).unwrap();
        for (method, params) in [
            ("ui.focus", json!({"terminal":"t7"})),
            ("ui.place", json!({"terminal":"t7","hint":{}})),
            ("ui.toast", json!({"title":"hello"})),
        ] {
            let e = caller.call(method, params).unwrap_err();
            assert_eq!(
                e.get_ref()
                    .unwrap()
                    .downcast_ref::<ApiError>()
                    .unwrap()
                    .code,
                "ui_unavailable"
            );
        }
        let mut screen = ui(&path, "disconnect", 1);
        let target = path.clone();
        let pending = std::thread::spawn(move || {
            vega_api::Client::connect(&target)
                .unwrap()
                .call("ui.focus", json!({"terminal":"t7"}))
        });
        assert_eq!(ui_command(&mut screen).event, "ui.focus");
        drop(screen);
        let error = pending.join().unwrap().unwrap_err();
        assert_eq!(
            error
                .get_ref()
                .unwrap()
                .downcast_ref::<ApiError>()
                .unwrap()
                .code,
            "ui_unavailable"
        );
        // A one-shot input event persists host input without resurrecting a UI.
        assert!(caller
            .call("ui.event", json!({"event":"human","at":5}))
            .is_ok());
        assert!(caller.call("ui.focus", json!({"terminal":"t7"})).is_err());
    }

    #[test]
    fn slow_ui_has_a_deadline_without_blocking_health_or_other_uis() {
        let (_dir, path, _, _server) = fixture();
        let mut slow = ui(&path, "slow", 1);
        let target = path.clone();
        let pending = std::thread::spawn(move || {
            vega_api::Client::connect(&target)
                .unwrap()
                .call("ui.place", json!({"terminal":"t7","hint":{}}))
        });
        let event = ui_command(&mut slow);
        assert_eq!(event.event, "ui.place");
        let mut health = vega_api::Client::connect(&path).unwrap();
        assert!(health.call("health", json!({})).unwrap().is_object());
        // A foreign connection cannot acknowledge this request.
        let mut other = ui(&path, "other", 2);
        assert!(other
            .call(
                "ui.event",
                json!({"event":"placed","request":event.data["request"],"terminal":"t7","where":{}})
            )
            .is_err());
        let error = pending.join().unwrap().unwrap_err();
        assert_eq!(
            error
                .get_ref()
                .unwrap()
                .downcast_ref::<ApiError>()
                .unwrap()
                .code,
            "ui_unavailable"
        );
        assert!(health.call("health", json!({})).is_ok());
    }
}
