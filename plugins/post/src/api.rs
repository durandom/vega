//! Local read-only endpoint. Its own runtime isolates all client I/O from relay loops.
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::io;
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{oneshot, Semaphore};
use tokio_util::codec::{Framed, LinesCodec};
use vega_api::{ApiError, Health, Hello, Reply, Request, MAX_LINE, METHODS, SCHEMA};
use vega_herdr::mux::inventory::Published;

const MAX_CLIENTS: usize = 32;
const CHANGE_GAP: Duration = Duration::from_secs(2);
const HEARTBEAT: Duration = Duration::from_secs(5);
const WRITE_WAIT: Duration = Duration::from_secs(1);

pub struct Server {
    stop: Option<oneshot::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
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
    let cleanup = SocketPath(path.into(), std::fs::metadata(path)?.ino());
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    listener.set_nonblocking(true)?;
    Ok((listener, cleanup))
}

pub fn start(shared: Published) -> io::Result<Server> {
    start_at(
        &vega_api::endpoint()?,
        shared,
        vega_build::version_line!().into(),
        health,
    )
}

fn health() -> (String, Option<u64>, Option<u64>) {
    let (at, took) = crate::loop_budget::api_health();
    (crate::service::api_broker(), at, took)
}

type HealthSource = fn() -> (String, Option<u64>, Option<u64>);

fn start_at(
    path: &Path,
    shared: Published,
    version: String,
    health: HealthSource,
) -> io::Result<Server> {
    let (listener, cleanup) = bind(path)?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let (stop, stopped) = oneshot::channel();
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
                    version,
                    started: Instant::now(),
                    health,
                });
                let mut tasks = tokio::task::JoinSet::new();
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
                            tasks.spawn(async move {
                                let _slot = slot;
                                serve(stream, &state).await;
                            });
                        }
                    }
                }
                tasks.abort_all();
                while tasks.join_next().await.is_some() {}
            });
        })?;
    Ok(Server {
        stop: Some(stop),
        thread: Some(thread),
    })
}

fn allowed_peer(stream: &UnixStream, uid: u32) -> bool {
    stream.peer_cred().is_ok_and(|cred| cred.uid() == uid)
}

struct State {
    shared: Published,
    version: String,
    started: Instant,
    health: HealthSource,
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
    let mut io = Framed::new(stream, LinesCodec::new_with_max_length(MAX_LINE));
    let mut hello = false;
    let mut watch = false;
    let mut last_rev = None;
    let mut last_event = Instant::now();
    let mut last_request = Instant::now();
    let mut partial_since = None;
    let mut tick = tokio::time::interval(Duration::from_millis(100));
    loop {
        tokio::select! {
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
                        serde_json::to_value(Hello { version: state.version.clone(), schema: SCHEMA, methods: METHODS.iter().map(|s| (*s).into()).collect() }).unwrap()
                    }
                    "health" => {
                        let p = state.shared.read();
                        let (broker, last_loop_at_ms, last_loop_ms) = (state.health)();
                        serde_json::to_value(Health {
                            version: state.version.clone(), uptime_ms: state.started.elapsed().as_millis() as u64,
                            broker, mux: if p.connected { "connected" } else { "unavailable" }.into(),
                            inventory_age_ms: p.observed.map(|at| at.elapsed().as_millis() as u64),
                            last_loop_at_ms, last_loop_ms,
                        }).unwrap()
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
                    reply = failure(id, "response_too_large", "inventory exceeds API line limit", "use the inventory file projection");
                }
                if !send(&mut io, reply).await { return; }
            }
            _ = tick.tick() => {
                if !io.read_buffer().is_empty() {
                    let at = partial_since.get_or_insert_with(Instant::now);
                    if at.elapsed() >= Duration::from_secs(5) { return; }
                }
                if !watch {
                    if last_request.elapsed() >= Duration::from_secs(5) { return; }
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
                last_event = Instant::now();
            }
        }
    }
}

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
    fn fixture() -> (tempfile::TempDir, PathBuf, Published, Server) {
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
        let start = Instant::now();
        let mut good = vega_api::Client::connect(&path).unwrap();
        good.call("health", json!({})).unwrap();
        assert!(start.elapsed() < Duration::from_secs(2));
        // A partial request has a total deadline, even when it never ends in a newline.
        let mut pending = Vec::new();
        assert_eq!(slow.read_to_end(&mut pending).unwrap(), 0);
    }

    #[test]
    fn slow_reader_is_disconnected_while_other_clients_work() {
        let (_dir, path, shared, _server) = fixture();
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
        std::thread::sleep(Duration::from_millis(100));
        let start = Instant::now();
        let mut good = vega_api::Client::connect(&path).unwrap();
        good.call("health", json!({})).unwrap();
        assert!(start.elapsed() < Duration::from_secs(2));
        std::thread::sleep(WRITE_WAIT + Duration::from_millis(300));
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

    #[test]
    fn watches_coalesce_changes_and_heartbeat_without_new_producer() {
        let (_dir, path, shared, _server) = fixture();
        // The server starts its gap before the client sees the reply or event, so the
        // client clock may measure slightly less than the gap.
        let slack = Duration::from_millis(250);
        let mut client = vega_api::Client::connect(&path).unwrap();
        client.call("inventory.watch", json!({})).unwrap();
        let start = Instant::now();
        shared.publish(view("second"));
        shared.publish(view("third"));
        let event = client.event().unwrap();
        assert!(start.elapsed() + slack >= CHANGE_GAP);
        assert_eq!(event.event, "inventory.changed");
        assert_eq!(event.sub, 1);
        assert_eq!(event.data["rev"], "third");
        assert_eq!(event.data["schema"], 1);
        let start = Instant::now();
        shared.publish(view("fourth"));
        let next = client.event().unwrap();
        assert!(start.elapsed() + slack >= CHANGE_GAP);
        assert_eq!(next.data["rev"], "fourth");
        let start = Instant::now();
        let beat = client.event().unwrap();
        assert!(start.elapsed() + slack >= HEARTBEAT);
        assert_eq!(beat.event, "heartbeat");
        assert_eq!(beat.sub, 1);
        assert_eq!(beat.data["rev"], next.data["rev"]);
        assert!(beat.data["at"].is_number());
    }

    #[test]
    fn client_limit_releases_slots_and_peer_uid_is_checked() {
        let (_dir, path, _, _server) = fixture();
        let mut clients = Vec::new();
        for _ in 0..MAX_CLIENTS {
            clients.push(vega_api::Client::connect(&path).unwrap());
        }
        assert!(vega_api::Client::connect(&path).is_err());
        drop(clients);
        std::thread::sleep(Duration::from_millis(100));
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
        let (listener, cleanup) = bind(&path).unwrap();
        std::mem::forget(cleanup);
        drop(listener);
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
        let _server = start_at(
            &vega_api::endpoint().unwrap(),
            shared,
            phase.into(),
            healthy,
        )
        .unwrap();
        fs::write(root.join(phase), std::process::id().to_string()).unwrap();
        let until = Instant::now() + Duration::from_secs(20);
        loop {
            assert!(Instant::now() < until, "fixture deadline");
            if root.join("stop").exists() {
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
        struct ChildGuard(Option<std::process::Child>);
        impl Drop for ChildGuard {
            fn drop(&mut self) {
                if let Some(mut child) = self.0.take() {
                    let _ = child.kill();
                    let _ = child.wait();
                }
            }
        }
        let root = tempfile::tempdir().unwrap();
        let child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "api::tests::exec_fixture", "--nocapture"])
            .env_clear()
            .env("HOME", root.path())
            .env("XDG_STATE_HOME", root.path().join("state"))
            .env("XDG_RUNTIME_DIR", root.path().join("run"))
            .env("VEGA_POST_HOST", "api-fixture")
            .env("VEGA_API_EXEC_FIXTURE", root.path())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut child = ChildGuard(Some(child));
        let wait_file = |name| {
            let until = Instant::now() + Duration::from_secs(10);
            while !root.path().join(name).exists() {
                assert!(Instant::now() < until, "waiting for {name}");
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        wait_file("before");
        let path = root.path().join("run/vega/vegad.sock");
        let mut client = vega_api::Client::connect(&path).unwrap();
        let before = client.call("inventory.watch", json!({})).unwrap();
        fs::write(root.path().join("upgrade"), b"").unwrap();
        wait_file("after");
        assert!(
            client.event().is_err(),
            "exec must drop established clients"
        );
        let mut client = vega_api::Client::connect(&path).unwrap();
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
}
