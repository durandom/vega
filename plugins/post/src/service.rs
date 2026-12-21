//! vegad's lifecycle (docs/design/vegad.md, Lifecycle): `vega post relay
//! start|stop|status|install|uninstall`, the lock that keeps one relay per
//! host, and the in-place upgrade (the relay execs a replaced binary).
//!
//! vegad runs detached in its own session and outlives its starter. The
//! herdr-app vega mod runs the idempotent starter (`relay start`) on its host
//! and, via `hc exec`, on connected hc machines. A login service also runs
//! the idempotent starter. Installation only configures the next login.

use std::env;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::fs::MetadataExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use vega_herdr::{collapse_home, Failure};

use crate::host;

const LABEL: &str = "vega.post-relay";
const UNIT: &str = "vega-post-relay.service";
const LOGIN_LABEL: &str = "vega.vegad-start";
const LOGIN_UNIT: &str = "vega-vegad-start.service";
/// Env vegad keeps from the installing shell, if set there (`vegad.env`).
/// `DOLT_REMOTE_USER` is the beads sync's remote user (no secret; the password stays with the
/// dolt server).
const PINNED_ENV: [&str; 4] = [
    "VEGA_NATS_URL",
    "VEGA_NATS_NKEY",
    "VEGA_POST_HOST",
    "DOLT_REMOTE_USER",
];
/// Env of the starting terminal that vegad must not inherit.
fn terminal_env(key: &str) -> bool {
    key == vega_herdr::steering::ENV
        || key.starts_with("VEGA_PLUGIN_")
        || key == "VEGA_INTERNAL_PLUGIN_STACK"
        || key.starts_with("HC_")
        || key.starts_with("REX_")
        || key.starts_with("HERDR_")
        || matches!(
            key,
            "TERM"
                | "TERM_PROGRAM"
                | "TERM_SESSION_ID"
                | "TMUX"
                | "TMUX_PANE"
                | "STY"
                | "WINDOWID"
                | "VEGA_PANE"
                | "VEGA_PARENT"
        )
}

/// The lock's fd, passed across exec by an upgrading vegad.
const LOCK_FD_ENV: &str = "VEGA_RELAY_LOCK_FD";
/// The log moves to `.log.1` above this size when vegad starts.
const LOG_MAX: u64 = 10 * 1024 * 1024;
/// A handoff older than this is from an earlier vegad: ignored.
const HANDOFF_MAX_AGE_MS: u64 = 60_000;

fn absolute_env(name: &str) -> Option<PathBuf> {
    env::var_os(name).map(PathBuf::from).filter(|p| p.is_absolute())
}

fn home() -> Result<PathBuf, Failure> {
    absolute_env("HOME")
        .ok_or_else(|| Failure::new("no_home", "HOME must be an absolute path", "run from a login shell"))
}

pub fn state_dir() -> Result<PathBuf, Failure> {
    Ok(
        match absolute_env("XDG_STATE_HOME") {
            Some(s) => s,
            None => home()?.join(".local/state"),
        }
        .join("vega"),
    )
}

fn io_err(path: &Path, e: std::io::Error) -> Failure {
    Failure::new(
        "service_io",
        format!("{}: {e}", collapse_home(&path.display().to_string())),
        "check the directory permissions",
    )
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

// ---------------------------------------------------------------- lock

/// Held for the relay's lifetime: one relay per host on this machine. Two
/// relays would each type a pointer for the same mail.
pub struct RelayLock {
    file: File,
}

fn lock_path() -> Result<PathBuf, Failure> {
    Ok(state_dir()?.join(format!("post-relay-{}.lock", host())))
}

/// Takes the lock. `wait`: block until a running relay exits (a unit's
/// mode, so a manual relay is taken over without a restart loop); otherwise
/// fail. An upgrading vegad hands its lock over across exec instead.
pub fn lock(wait: bool) -> Result<RelayLock, Failure> {
    let path = lock_path()?;
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| io_err(dir, e))?;
    }
    if let Some(lock) = inherited_lock(&path) {
        return Ok(lock);
    }
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)
        .map_err(|e| io_err(&path, e))?;
    match file.try_lock() {
        Ok(()) => {}
        Err(fs::TryLockError::WouldBlock) => {
            let holder = holder_pid(&path).unwrap_or_else(|| "?".into());
            if !wait {
                return Err(Failure::new(
                    "relay_running",
                    format!("a relay for {} already runs (pid {holder})", host()),
                    "one relay per host; see `vega post relay status`",
                ));
            }
            crate::log(&format!(
                "relay: waiting for the lock (held by pid {holder})"
            ));
            file.lock().map_err(|e| io_err(&path, e))?;
        }
        Err(fs::TryLockError::Error(e)) => return Err(io_err(&path, e)),
    }
    file.set_len(0).map_err(|e| io_err(&path, e))?;
    file.seek(SeekFrom::Start(0))
        .map_err(|e| io_err(&path, e))?;
    writeln!(file, "{}", std::process::id()).map_err(|e| io_err(&path, e))?;
    Ok(RelayLock { file })
}

/// The lock an upgrading vegad kept open across exec (`reexec`): the flock
/// belongs to the open file description, so it was never released. Only an
/// fd that is our lock file counts.
fn inherited_lock(path: &Path) -> Option<RelayLock> {
    let fd: i32 = env::var(LOCK_FD_ENV).ok()?.parse().ok()?;
    env::remove_var(LOCK_FD_ENV);
    // SAFETY: fcntl on an int; fails harmlessly if the fd is not open.
    if unsafe { libc::fcntl(fd, libc::F_GETFD) } < 0 {
        return None;
    }
    // SAFETY: the fd is open and nothing else in this image owns it (exec
    // dropped the File that did). Forgotten below unless it is our lock.
    let file = unsafe { File::from_raw_fd(fd) };
    let same = match (file.metadata(), fs::metadata(path)) {
        (Ok(a), Ok(b)) => a.ino() == b.ino() && a.dev() == b.dev(),
        _ => false,
    };
    if !same {
        std::mem::forget(file); // not ours to close
        return None;
    }
    // SAFETY: fcntl on our own open fd.
    unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) };
    // Same open file description: this succeeds at once.
    file.try_lock().ok()?;
    Some(RelayLock { file })
}

impl RelayLock {
    /// Keeps the lock's fd open across exec; returns its number.
    fn keep_across_exec(&self) -> std::io::Result<i32> {
        let fd = self.file.as_raw_fd();
        // SAFETY: fcntl on our own open fd.
        if unsafe { libc::fcntl(fd, libc::F_SETFD, 0) } < 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(fd)
    }
}

fn mode_path() -> Result<PathBuf, Failure> {
    Ok(state_dir()?.join(format!("post-relay-{}.mode", host())))
}

/// The running relay records its delivery mode for `relay status`, with the
/// local time it started. Best effort: a failed write only loses the line.
pub fn write_mode(mode: &str) {
    let since = vega_herdr::local_time(None).unwrap_or_else(|| "?".into());
    if let Ok(path) = mode_path() {
        let _ = fs::write(path, format!("{mode}, since {since}\n"));
    }
}

fn read_mode() -> Option<String> {
    let s = fs::read_to_string(mode_path().ok()?).ok()?;
    let s = s.trim();
    (!s.is_empty()).then(|| s.to_string())
}

/// API startup failures must be visible even when the endpoint cannot answer.
pub fn write_api(state: &str) {
    if let Ok(root) = state_dir() {
        let path = root.join(format!("post-relay-{}.api.json", host()));
        let tmp = path.with_extension("tmp");
        let value = json!({"pid": std::process::id(), "state": state});
        if fs::write(&tmp, format!("{value}\n")).is_ok() {
            let _ = fs::rename(tmp, path);
        }
    }
}

fn read_api(pid: &str) -> Option<String> {
    let path = state_dir().ok()?.join(format!("post-relay-{}.api.json", host()));
    let v: Value = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
    (v["pid"].as_u64()?.to_string() == pid).then(|| v["state"].as_str().map(String::from))?
}

pub fn api_state() -> Option<String> {
    read_api(&lock_holder()?)
}

fn broker_path() -> Result<PathBuf, Failure> {
    Ok(state_dir()?.join(format!("post-relay-{}.broker", host())))
}

/// Last broker transition, available without reading a status file.
static API_BROKER: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

pub fn api_broker() -> String {
    API_BROKER
        .lock()
        .map(|s| {
            if s.is_empty() {
                "starting".into()
            } else {
                s.clone()
            }
        })
        .unwrap_or_else(|_| "unknown".into())
}

/// The running relay records its broker state for `relay status` and
/// `vega_herdr::state::relay_local`: `connected` or `local (<why>)`.
pub fn write_broker(state: &str) {
    if let Ok(mut broker) = API_BROKER.lock() {
        *broker = state.into();
    }
    if let Ok(path) = broker_path() {
        let _ = fs::write(path, format!("{state}\n"));
    }
}

fn read_broker() -> Option<String> {
    let s = fs::read_to_string(broker_path().ok()?).ok()?;
    let s = s.trim();
    (!s.is_empty()).then(|| s.to_string())
}

/// Pid written by the lock holder; only meaningful while the lock is held.
fn holder_pid(path: &Path) -> Option<String> {
    let mut s = String::new();
    File::open(path).ok()?.read_to_string(&mut s).ok()?;
    let s = s.trim();
    (!s.is_empty()).then(|| s.to_string())
}

/// Some(pid) if a relay holds the lock right now.
fn lock_holder() -> Option<String> {
    let path = lock_path().ok()?;
    let file = OpenOptions::new().read(true).write(true).open(&path).ok()?;
    match file.try_lock() {
        Ok(()) => None, // nobody holds it; dropping the file releases ours
        Err(_) => holder_pid(&path).or_else(|| Some("?".into())),
    }
}

// ------------------------------------------------- running state, upgrade

/// What identifies an executable file: a rename (cargo install) changes the
/// inode, an in-place copy the size or mtime.
#[derive(Clone, Debug, PartialEq)]
pub struct ExeId(String);

fn exe_id(path: &Path) -> Option<ExeId> {
    let m = fs::metadata(path).ok()?;
    Some(ExeId(format!(
        "{}:{}:{}:{}.{}",
        m.dev(),
        m.ino(),
        m.len(),
        m.mtime(),
        m.mtime_nsec()
    )))
}

fn state_path() -> Result<PathBuf, Failure> {
    Ok(state_dir()?.join(format!("post-relay-{}.json", host())))
}

/// Generation images are immutable. Watch the public compatibility entry instead.
/// Flat installs retain precisely the historical current_exe path.
fn installed_exe(image: &Path) -> PathBuf {
    let Some(home) = absolute_env("HOME") else {
        return image.into();
    };
    let data = absolute_env("XDG_DATA_HOME")
        .unwrap_or_else(|| home.join(".local/share"));
    stable_generation_exe(
        image,
        &data.join("vega/install"),
        &home.join(".local/bin/vega-post"),
    )
}

fn stable_generation_exe(image: &Path, root: &Path, public: &Path) -> PathBuf {
    let physical = root.canonicalize().unwrap_or_else(|_| root.into());
    let physical_public = public
        .parent()
        .and_then(|p| p.canonicalize().ok())
        .and_then(|p| public.file_name().map(|name| p.join(name)));
    let deleted = |path: &Path| {
        let mut path = path.as_os_str().to_owned();
        path.push(" (deleted)");
        PathBuf::from(path)
    };
    if (image.starts_with(root.join("generations"))
        || image.starts_with(physical.join("generations"))
        || image == deleted(public)
        || physical_public
            .as_ref()
            .is_some_and(|p| image == p || image == deleted(p)))
        && root.join("current").is_symlink()
    {
        public.into()
    } else {
        image.into()
    }
}

/// Preserve the immutable image separately from the legacy public watch path.
fn installed_image(image: &Path, running: &Option<ExeId>) -> PathBuf {
    let Some(home) = absolute_env("HOME") else {
        return image.into();
    };
    let data = absolute_env("XDG_DATA_HOME")
        .unwrap_or_else(|| home.join(".local/share"));
    let selected = data.join("vega/install/current/vega-post");
    // Resolve first, then compare the immutable candidate's inode. Checking
    // current before resolving it could pair A's identity with B's path.
    selected.canonicalize().ok()
        .filter(|candidate| running.is_some() && *running == exe_id(candidate))
        .unwrap_or_else(|| image.into())
}

/// A replaced binary must stay unchanged this long before vegad execs it:
/// the install is done.
const SETTLE: Duration = Duration::from_secs(1);

/// Notices a replaced binary: due once the file differs from the one this
/// image started from and has not changed for `settle`.
pub struct Upgrade {
    exe: PathBuf,
    image: PathBuf,
    image_certain: bool,
    running: Option<ExeId>,
    seen: Option<ExeId>,
    seen_at: Instant,
    settle: Duration,
    tried: Option<ExeId>,
}

/// Capture before parsing commands or waiting for the daemon lock. On Linux
/// /proc names the mapped inode. Other platforms only supply pathname evidence:
/// retain its startup baseline for watching, but never let it authorize GC.
pub struct RunningImage {
    exe: PathBuf,
    image: PathBuf,
    running: Option<ExeId>,
    certain: bool,
}

impl RunningImage {
    pub fn capture() -> Self {
        let image = env::current_exe().unwrap_or_default();
        #[cfg(target_os = "linux")]
        let running = exe_id(Path::new("/proc/self/exe"));
        #[cfg(not(target_os = "linux"))]
        let running = exe_id(&image);
        Self {
            exe: installed_exe(&image),
            image: installed_image(&image, &running),
            certain: cfg!(target_os = "linux") && running.is_some(),
            running,
        }
    }
}

impl Upgrade {
    pub fn new(started: RunningImage) -> Self {
        let mut upgrade = Self::at(started.exe, SETTLE);
        upgrade.image = started.image;
        upgrade.image_certain = started.certain;
        upgrade.running = started.running;
        upgrade
    }

    pub(super) fn at(exe: PathBuf, settle: Duration) -> Self {
        let running = exe_id(&exe);
        Upgrade {
            image: exe.clone(),
            image_certain: false,
            seen: running.clone(),
            seen_at: Instant::now(),
            settle,
            exe,
            running,
            tried: None,
        }
    }

    pub fn exe(&self) -> &Path {
        &self.exe
    }

    /// Cheap (one stat); call as often as the loop turns.
    pub fn due(&mut self) -> bool {
        let now = exe_id(&self.exe);
        if now != self.seen {
            self.seen = now;
            self.seen_at = Instant::now();
            return false;
        }
        self.seen.is_some()
            && self.seen_at.elapsed() >= self.settle
            && self.seen != self.running
            && self.seen != self.tried
    }

    /// The exec failed: wait for the next change of the file.
    pub fn failed(&mut self) {
        self.tried = self.seen.clone();
    }

    /// Records the running image for `relay status` (best effort).
    pub fn write_state(&self) {
        let v = json!({
            "pid": std::process::id(),
            "version": env!("VEGA_VERSION"),
            "exe": self.exe.display().to_string(),
            "image": self.image.display().to_string(),
            "image_certain": self.image_certain,
            "exe_id": self.running.as_ref().map(|i| i.0.clone()),
            "started_ms": now_ms(),
        });
        if let Ok(p) = state_path() {
            let _ = fs::write(p, format!("{v}\n"));
        }
    }
}

fn handoff_path() -> Result<PathBuf, Failure> {
    Ok(state_dir()?.join(format!("post-relay-{}.handoff.json", host())))
}

/// Saves the relay's state for the image it execs next.
pub fn save_handoff(state: Value) -> Result<(), String> {
    let v = json!({ "pid": std::process::id(), "at_ms": now_ms(), "state": state });
    let p = handoff_path().map_err(|f| f.message)?;
    fs::write(&p, format!("{v}\n")).map_err(|e| e.to_string())
}

/// The state the previous image of this process saved, once.
pub fn take_handoff() -> Option<Value> {
    let p = handoff_path().ok()?;
    let text = fs::read_to_string(&p).ok()?;
    let _ = fs::remove_file(&p);
    handoff_for(&text, std::process::id(), now_ms())
}

/// Only our own pid's (exec keeps the pid) and only a fresh one.
fn handoff_for(text: &str, pid: u32, now: u64) -> Option<Value> {
    let v: Value = serde_json::from_str(text).ok()?;
    let fresh = now.saturating_sub(v["at_ms"].as_u64()?) <= HANDOFF_MAX_AGE_MS;
    (v["pid"].as_u64()? == u64::from(pid) && fresh).then(|| v["state"].clone())
}

/// Execs `exe` with this process's arguments, the lock kept. Returns only
/// on failure, with the reason.
pub fn reexec(lock: &RelayLock, exe: &Path) -> String {
    let fd = match lock.keep_across_exec() {
        Ok(fd) => fd,
        Err(e) => return format!("lock fd: {e}"),
    };
    let mut command = Command::new(exe);
    command
        .args(env::args_os().skip(1))
        .env(LOCK_FD_ENV, fd.to_string());
    for (key, _) in env::vars_os().filter(|(k, _)| k.to_str().is_some_and(terminal_env)) {
        command.env_remove(key);
    }
    let err = command.exec();
    // SAFETY: our own fd; restore close-on-exec after the failed exec.
    unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) };
    err.to_string()
}

/// The running relay's recorded state, if it is the lock holder's.
fn running_state(pid: &str) -> Option<Value> {
    let v: Value = serde_json::from_str(&fs::read_to_string(state_path().ok()?).ok()?).ok()?;
    (v["pid"].as_u64()?.to_string() == pid).then_some(v)
}

/// current: runs the file now at its path; stale: the file was replaced
/// (re-exec pending, or a relay from before self-exec); unknown: no record.
fn binary_state(state: Option<&Value>) -> &'static str {
    let Some(s) = state else { return "unknown" };
    let (Some(exe), Some(id)) = (s["exe"].as_str(), s["exe_id"].as_str()) else {
        return "unknown";
    };
    match exe_id(Path::new(exe)) {
        Some(now) if now.0 == id => "current",
        _ => "stale",
    }
}

// ------------------------------------------------------------- env file

fn env_file() -> Result<PathBuf, Failure> {
    Ok(state_dir()?.join("vegad.env"))
}

#[cfg(test)]
fn parse_env(text: &str) -> Vec<(String, String)> {
    vega_herdr::vegad_env::parse(text)
        .into_iter()
        .filter(|(k, _)| PINNED_ENV.contains(&k.as_str()))
        .collect()
}

fn read_env_file() -> Vec<(String, String)> {
    vega_herdr::vegad_env::read()
        .into_iter()
        .filter(|(k, _)| PINNED_ENV.contains(&k.as_str()))
        .collect()
}

/// Applies `vegad.env` to this process, so `relay start|stop|status` find
/// the same lock (VEGA_POST_HOST) as the vegad they start.
pub fn load_env_file() {
    let shell_host = env::var("VEGA_POST_HOST").is_ok_and(|h| !h.is_empty());
    for (k, v) in read_env_file() {
        if k == "VEGA_POST_HOST" && shell_host {
            continue;
        }
        env::set_var(k, v);
    }
}

// ------------------------------------------------------------- start

fn log_path() -> Result<PathBuf, Failure> {
    Ok(state_dir()?.join(format!("post-relay-{}.log", host())))
}

/// Directory of the first `name` on PATH, skipping vega's agent-only shims.
fn dir_of(name: &str) -> Option<String> {
    let path = env::var("PATH").ok()?;
    env::split_paths(&path)
        .filter(|d| !is_shims(d))
        .find(|d| d.join(name).is_file())
        .map(|d| d.display().to_string())
}

fn is_shims(d: &Path) -> bool {
    d.to_string_lossy().contains("/vega/shims")
}

/// Stable tool locations for both login and interactive starts. Never snapshot
/// mise's versioned installs or the starter's agent-only shim directories.
fn daemon_path(exe: &Path) -> Result<String, Failure> {
    Ok(daemon_path_with(
        exe,
        &home()?,
        dir_of("vega"),
        Path::is_dir,
    ))
}

// Keep host discovery at the boundary so both platform lists are testable.
fn daemon_path_with(
    exe: &Path,
    home: &Path,
    vega_dir: Option<String>,
    is_dir: impl Fn(&Path) -> bool,
) -> String {
    let mut dirs: Vec<String> = Vec::new();
    let first = [
        exe.parent().map(PathBuf::from),
        vega_dir.map(PathBuf::from),
        Some(home.join(".local/bin")),
    ];
    let optional = [
        home.join(".local/share/mise/shims"),
        PathBuf::from("/opt/homebrew/bin"),
        PathBuf::from("/opt/homebrew/sbin"),
        PathBuf::from("/home/linuxbrew/.linuxbrew/bin"),
        PathBuf::from("/home/linuxbrew/.linuxbrew/sbin"),
        PathBuf::from("/usr/local/bin"),
        PathBuf::from("/usr/local/sbin"),
    ];
    let system = ["/usr/bin", "/bin", "/usr/sbin", "/sbin"].map(PathBuf::from);
    for d in first
        .into_iter()
        .flatten()
        .chain(optional.into_iter().filter(|d| is_dir(d)))
        .chain(system)
        .filter(|d| !is_shims(d) && !d.as_os_str().is_empty())
    {
        let d = d.display().to_string();
        if !dirs.contains(&d) {
            dirs.push(d);
        }
    }
    dirs.join(":")
}

/// Spawns `exe relay` detached: own session, stdin from /dev/null, output
/// appended to the log. A starter may read its pipes to EOF, so vegad must
/// not keep them.
fn spawn_detached(exe: &Path) -> Result<std::process::Child, Failure> {
    let log = log_path()?;
    if let Some(d) = log.parent() {
        fs::create_dir_all(d).map_err(|e| io_err(d, e))?;
    }
    if fs::metadata(&log).is_ok_and(|m| m.len() > LOG_MAX) {
        let _ = fs::rename(&log, log.with_extension("log.1"));
    }
    let out = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log)
        .map_err(|e| io_err(&log, e))?;
    let err = out.try_clone().map_err(|e| io_err(&log, e))?;
    let mut cmd = Command::new(exe);
    cmd.arg("relay")
        .stdin(Stdio::null())
        .stdout(out)
        .stderr(err)
        .env("PATH", daemon_path(exe)?);
    for (k, _) in env::vars_os().filter(|(k, _)| k.to_str().is_some_and(terminal_env)) {
        cmd.env_remove(k);
    }
    for (k, v) in read_env_file() {
        if k != "VEGA_POST_HOST" {
            cmd.env(k, v);
        }
    }
    // The child must take the same host lock as its starter, including a
    // shell override that differs from the value pinned at installation.
    cmd.env("VEGA_POST_HOST", host());
    // SAFETY: setsid is async-signal-safe.
    unsafe {
        cmd.pre_exec(|| {
            if libc::setsid() < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    cmd.spawn().map_err(|e| {
        Failure::new(
            "start_failed",
            format!("{}: {e}", collapse_home(&exe.display().to_string())),
            "check the binary; `vega post relay status`",
        )
    })
}

/// `relay start`: starts vegad unless one runs. Idempotent; the herdr-app
/// vega mod and the inbox call it.
pub fn start() -> Result<(), Failure> {
    load_env_file();
    let builder = vega_herdr::builder::local(false)?;
    if let Some(pid) = lock_holder() {
        println!("relay: running (pid {pid})");
        return Ok(());
    }
    if let Some(u) = legacy_unit() {
        if builder {
            return Err(vega_herdr::builder::denied());
        }
        // Not migrated yet: the unit keeps owning the relay.
        println!(
            "relay: {}",
            if kickstart(u) {
                "started (legacy supervisor; arrange migration during planned downtime)"
            } else {
                "start failed (legacy unit); see `vega post relay status`"
            }
        );
        return Ok(());
    }
    let exe = env::current_exe()
        .map_err(|e| Failure::new("no_exe", e.to_string(), "run the installed vega-post"))?;
    start_exe(&installed_exe(&exe))
}

fn start_exe(exe: &Path) -> Result<(), Failure> {
    let mut child = crate::child::ReapOnDrop::new(spawn_detached(exe)?);
    let until = Instant::now() + Duration::from_secs(3);
    while Instant::now() < until {
        if let Some(pid) = lock_holder() {
            println!("relay: started (pid {pid})");
            println!("log: {}", collapse_home(&log_path()?.display().to_string()));
            return Ok(());
        }
        if let Ok(Some(status)) = child.try_wait() {
            return Err(Failure::new(
                "start_failed",
                format!("vegad exited at start ({status})"),
                "see the log: `vega post relay status`",
            ));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Err(Failure::new(
        "start_slow",
        format!("vegad (pid {}) holds no lock after 3 s", child.id()),
        "see `vega post relay status`",
    ))
}

/// `relay stop`: SIGTERM to the lock holder, then wait for the lock.
pub fn stop() -> Result<(), Failure> {
    load_env_file();
    let Some(pid) = lock_holder() else {
        println!("relay: not running");
        return Ok(());
    };
    terminate(&pid)?;
    println!("relay: stopped (pid {pid})");
    if legacy_unit().is_some() {
        println!(
            "help: a legacy supervisor restarts it; arrange migration during planned downtime"
        );
    }
    Ok(())
}

fn terminate(pid: &str) -> Result<(), Failure> {
    let n: i32 = pid.parse().map_err(|_| {
        Failure::new(
            "no_pid",
            format!("the lock names no pid ({pid})"),
            "see `vega post relay status`",
        )
    })?;
    // SAFETY: kill with a pid from our own lock file.
    if unsafe { libc::kill(n, libc::SIGTERM) } < 0 {
        return Err(Failure::new(
            "stop_failed",
            format!("kill {n}: {}", std::io::Error::last_os_error()),
            "see `vega post relay status`",
        ));
    }
    wait_lock_free(Duration::from_secs(5));
    Ok(())
}

fn wait_lock_free(within: Duration) -> bool {
    let until = Instant::now() + within;
    while Instant::now() < until {
        if lock_holder().is_none() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    false
}

// ------------------------------------------------- legacy units, install

#[derive(Clone, Copy, PartialEq)]
enum Manager {
    Launchd,
    Systemd,
}

fn manager() -> Option<Manager> {
    match env::consts::OS {
        "macos" => Some(Manager::Launchd),
        "linux" => Some(Manager::Systemd),
        _ => None,
    }
}

fn unit_path(m: Manager) -> Result<PathBuf, Failure> {
    Ok(match m {
        Manager::Launchd => home()?.join(format!("Library/LaunchAgents/{LABEL}.plist")),
        Manager::Systemd => {
            let config = match absolute_env("XDG_CONFIG_HOME") {
                Some(c) => c,
                None => home()?.join(".config"),
            };
            config.join("systemd/user").join(UNIT)
        }
    })
}

/// The launchd / systemd unit from before vega-lhc.54, if still installed.
fn legacy_unit() -> Option<Manager> {
    let m = manager()?;
    unit_path(m).ok()?.exists().then_some(m)
}

fn run(cmd: &str, args: &[&str]) -> (bool, String) {
    match Command::new(cmd).args(args).output() {
        Ok(o) => (
            o.status.success(),
            format!(
                "{}{}",
                String::from_utf8_lossy(&o.stdout),
                String::from_utf8_lossy(&o.stderr)
            )
            .trim()
            .to_string(),
        ),
        Err(e) => (false, e.to_string()),
    }
}

fn uid() -> String {
    // SAFETY: geteuid has no preconditions.
    unsafe { libc::geteuid() }.to_string()
}

fn kickstart(m: Manager) -> bool {
    match m {
        Manager::Launchd => {
            let domain = format!("gui/{}", uid());
            run("launchctl", &["kickstart", &format!("{domain}/{LABEL}")]).0
                || unit_path(m).is_ok_and(|u| {
                    run(
                        "launchctl",
                        &["bootstrap", &domain, &u.display().to_string()],
                    )
                    .0
                })
        }
        Manager::Systemd => run("systemctl", &["--user", "start", UNIT]).0,
    }
}

/// The installed binary (the one updates replace) and the env to pin.
struct Plan {
    exe: PathBuf,
    env: Vec<(String, String)>,
}

fn plan() -> Result<Plan, Failure> {
    let exe = env::current_exe()
        .and_then(|p| p.canonicalize())
        .map_err(|e| Failure::new("no_exe", e.to_string(), "run the installed vega-post"))?;
    // vegad must be the binary that updates replace in place: the
    // `vega-post` on PATH, never a build output or a copy elsewhere.
    let on_path =
        dir_of("vega-post").and_then(|d| Path::new(&d).join("vega-post").canonicalize().ok());
    if on_path.as_deref() != Some(exe.as_path()) {
        return Err(Failure::new(
            "not_installed_binary",
            format!(
                "{} is not the vega-post on PATH ({})",
                collapse_home(&exe.display().to_string()),
                on_path
                    .map(|p| collapse_home(&p.display().to_string()))
                    .unwrap_or_else(|| "none".into())
            ),
            "install vega first (`mise run install`), then run `vega post relay install`",
        ));
    }
    let mut env = read_env_file();
    for (key, value) in PINNED_ENV.iter().filter_map(|k| {
        env::var(k)
            .ok()
            .filter(|v| !v.is_empty())
            .map(|v| (k.to_string(), v))
    }) {
        env.retain(|(k, _)| k != &key);
        env.push((key, value));
    }
    // Always pin the resolved identity, including an existing vegad.env pin.
    env.retain(|(k, _)| k != "VEGA_POST_HOST");
    env.push(("VEGA_POST_HOST".into(), host()));
    Ok(Plan {
        exe: installed_exe(&exe),
        env,
    })
}

fn write_env_file(env: &[(String, String)]) -> Result<PathBuf, Failure> {
    let p = env_file()?;
    if let Some(d) = p.parent() {
        fs::create_dir_all(d).map_err(|e| io_err(d, e))?;
    }
    let mut text = "# Written by `vega post relay install`: env vegad starts with.\n".to_string();
    for (k, v) in env {
        text.push_str(&format!("{k}={v}\n"));
    }
    fs::write(&p, text).map_err(|e| io_err(&p, e))?;
    Ok(p)
}

// Login services run the detached starter once. Never supervise vegad: self-exec
// retains its pid and lock. Neither install nor uninstall touches that process.
fn login_path(m: Manager) -> Result<PathBuf, Failure> {
    Ok(unit_path(m)?.with_file_name(match m {
        Manager::Launchd => format!("{LOGIN_LABEL}.plist"),
        Manager::Systemd => LOGIN_UNIT.into(),
    }))
}

fn login_link(path: &Path) -> PathBuf {
    path.parent()
        .unwrap()
        .join("default.target.wants")
        .join(LOGIN_UNIT)
}

fn xml(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn systemd_quote(s: &str) -> String {
    format!(
        "\"{}\"",
        s.replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('%', "%%")
            .replace('$', "$$")
            .replace('\n', "\\n")
            .replace('\r', "\\r")
    )
}

fn login_argv(p: &Plan) -> Result<Vec<String>, Failure> {
    // env -i also clears terminal selectors imported into the user manager after
    // installation, including future HC_/REX_ variables. No shell is involved.
    let mut argv = vec!["/usr/bin/env".into(), "-i".into()];
    let home = home()?;
    argv.push(format!("HOME={}", home.display()));
    argv.push(format!("PATH={}", daemon_path(&p.exe)?));
    for (key, fallback) in [
        ("XDG_CONFIG_HOME", home.join(".config")),
        ("XDG_DATA_HOME", home.join(".local/share")),
        ("XDG_STATE_HOME", home.join(".local/state")),
        ("XDG_CACHE_HOME", home.join(".cache")),
    ] {
        let value = absolute_env(key).unwrap_or(fallback).display().to_string();
        argv.push(format!("{key}={value}"));
    }
    let runtime = absolute_env("XDG_RUNTIME_DIR").map(|p| p.display().to_string());
    if let Some(runtime) = runtime {
        argv.push(format!("XDG_RUNTIME_DIR={runtime}"));
    }
    argv.push(format!("VEGA_POST_HOST={}", host()));
    argv.extend([p.exe.display().to_string(), "relay".into(), "start".into()]);
    Ok(argv)
}

fn login_body(m: Manager, argv: &[String]) -> String {
    match m {
        Manager::Launchd => {
            let args = argv
                .iter()
                .map(|a| format!("<string>{}</string>", xml(a)))
                .collect::<String>();
            format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\"><dict><key>Label</key><string>{LOGIN_LABEL}</string><key>ProgramArguments</key><array>{args}</array><key>RunAtLoad</key><true/><key>AbandonProcessGroup</key><true/></dict></plist>\n")
        }
        Manager::Systemd => {
            let args = argv
                .iter()
                .map(|a| systemd_quote(a))
                .collect::<Vec<_>>()
                .join(" ");
            format!("[Unit]\nDescription=Start vegad at user login\n[Service]\nType=oneshot\nRemainAfterExit=yes\nKillMode=process\nExecStart={args}\n[Install]\nWantedBy=default.target\n")
        }
    }
}

fn install_login_for(m: Manager, p: &Plan) -> Result<PathBuf, Failure> {
    let path = login_path(m)?;
    let body = login_body(m, &login_argv(p)?);
    fs::create_dir_all(path.parent().unwrap()).map_err(|e| io_err(&path, e))?;
    if fs::read_to_string(&path).ok().as_deref() != Some(&body) {
        fs::write(&path, body).map_err(|e| io_err(&path, e))?;
    }
    if m == Manager::Systemd {
        // Offline enable: no bus, daemon-reload or --now. This also works before
        // the first login. The user manager reads it on its next start.
        let link = login_link(&path);
        fs::create_dir_all(link.parent().unwrap()).map_err(|e| io_err(&link, e))?;
        let target = Path::new("..").join(LOGIN_UNIT);
        if fs::read_link(&link).ok().as_deref() != Some(&target) {
            if fs::symlink_metadata(&link).is_ok() {
                fs::remove_file(&link).map_err(|e| io_err(&link, e))?;
            }
            std::os::unix::fs::symlink(target, &link).map_err(|e| io_err(&link, e))?;
        }
    }
    Ok(path)
}

fn remove_login_for(m: Manager) -> Result<(), Failure> {
    let path = login_path(m)?;
    // Deliberately leave a loaded one-shot job until logout. Bootout/disable
    // --now could signal descendants from an older service definition.
    if m == Manager::Systemd {
        remove_if_present(&login_link(&path))?;
    }
    remove_if_present(&path)
}

fn remove_if_present(path: &Path) -> Result<(), Failure> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(io_err(path, e)),
    }
}

/// Read the PATH argument from the formats we write, including old snapshots.
/// Decode only; never execute a service file or consult the caller's PATH.
fn pinned_path(m: Manager, text: &str) -> Option<String> {
    match m {
        Manager::Launchd => text
            .split("<string>")
            .find_map(|s| s.strip_prefix("PATH=")?.split_once("</string>"))
            .map(|(s, _)| {
                s.replace("&quot;", "\"")
                    .replace("&gt;", ">")
                    .replace("&lt;", "<")
                    .replace("&amp;", "&")
            }),
        Manager::Systemd => {
            let line = text.lines().find_map(|l| l.strip_prefix("ExecStart="))?;
            let (_, value) = line.split_once("\"PATH=")?;
            let mut chars = value.chars();
            let mut path = String::new();
            while let Some(c) = chars.next() {
                match c {
                    '"' => return Some(path.replace("%%", "%").replace("$$", "$")),
                    '\\' => path.push(match chars.next()? {
                        'n' => '\n',
                        'r' => '\r',
                        c @ ('\\' | '"') => c,
                        _ => return None,
                    }),
                    c => path.push(c),
                }
            }
            None
        }
    }
}

fn pinned_path_warnings(m: Manager, text: &str) -> Vec<String> {
    pinned_path(m, text)
        .map(|path| {
            env::split_paths(&path)
                .filter(|p| !p.is_dir())
                .map(|p| {
                    format!(
                        "pinned PATH directory is missing: {}; refresh with `vega post relay install` (next login)",
                        collapse_home(&p.display().to_string())
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

fn login_state_for(m: Manager) -> Result<Value, Failure> {
    let path = login_path(m)?;
    let installed = path.is_file();
    let enabled = installed
        && (m == Manager::Launchd
            || fs::canonicalize(login_link(&path)).ok() == fs::canonicalize(&path).ok());
    let (program, args) = match m {
        Manager::Launchd => (
            "launchctl",
            vec!["print".into(), format!("gui/{}/{LOGIN_LABEL}", uid())],
        ),
        Manager::Systemd => (
            "systemctl",
            vec![
                "--user".into(),
                "show".into(),
                "--property=LoadState".into(),
                "--property=ActiveState".into(),
                LOGIN_UNIT.into(),
            ],
        ),
    };
    let output = if installed {
        vega_herdr::output_within(Command::new(program).args(args), Duration::from_millis(300))
            .ok()
            .flatten()
    } else {
        None
    };
    let loaded = output.as_ref().map(|o| {
        o.status.success()
            && !String::from_utf8_lossy(&o.stdout)
                .lines()
                .any(|line| line == "LoadState=not-found")
    });
    let runtime = output
        .as_ref()
        .filter(|o| o.status.success())
        .and_then(|o| {
            String::from_utf8_lossy(&o.stdout).lines().find_map(|line| {
                line.trim()
                    .strip_prefix(if m == Manager::Systemd {
                        "ActiveState="
                    } else {
                        "state = "
                    })
                    .map(String::from)
            })
        });
    Ok(json!({
        "manager": if m == Manager::Launchd { "launchd" } else { "systemd-user" },
        "path": collapse_home(&path.display().to_string()),
        "state": if enabled { "installed" } else if installed { "disabled" } else { "not installed" },
        "loaded": loaded,
        "runtime": runtime,
        "activation": "next login (Linux: next user-manager start)",
        "warnings": fs::read_to_string(&path)
            .map(|text| pinned_path_warnings(m, &text)).unwrap_or_default(),
    }))
}

/// Verification is advisory: a first host or an offline/local installation must
/// still be installable. Do it before changing service files or starting vegad.
fn install_host_warning() -> Result<Option<String>, Failure> {
    if crate::url().is_empty() {
        return Ok(None);
    }
    let resolved = host();
    // An inbox-only host cannot read the registry by design: nothing to verify.
    if vega_herdr::state::is_inbox_only(&resolved) {
        return Ok(None);
    }
    let known = crate::runtime()?.block_on(async {
        tokio::time::timeout(crate::reach::WAIT, async {
            let client = crate::connect("relay-install", None)
                .await
                .map_err(|e| e.message)?;
            vega_registry::get_one(&client, &vega_registry::beat_key(&resolved)).await
        })
        .await
    });
    Ok(host_warning(&resolved, matches!(known, Ok(Ok(Some(_))))))
}

fn host_warning(resolved: &str, known: bool) -> Option<String> {
    (!known).then(|| {
        format!(
            "relay host {resolved} is not verified in the registry (unknown or unavailable); \
         if the hostname differs from the registry host, run \
         `VEGA_POST_HOST=<registry-host> vega post relay install` before starting it; \
         check `vega post relay status`"
        )
    })
}

/// Configure the next login only. Never activate, stop or restart a daemon.
pub fn install() -> Result<(), Failure> {
    vega_herdr::builder::local(false)?;
    let p = plan()?;
    let m = manager().ok_or_else(|| {
        Failure::new(
            "unsupported_os",
            "no login service for this OS",
            "use vega post relay start",
        )
    })?;
    if legacy_unit().is_some() {
        return Err(Failure::new(
            "legacy_unit",
            "an old supervising unit is installed; left unchanged",
            "arrange its removal during planned downtime before `vega post relay install`",
        ));
    }
    if let Some(warning) = install_host_warning()? {
        eprintln!("warning: {warning}");
    }
    let envf = write_env_file(&p.env)?;
    let login = install_login_for(m, &p)?;
    println!("exe: {}", collapse_home(&p.exe.display().to_string()));
    println!("env: {}", collapse_home(&envf.display().to_string()));
    println!(
        "login_service: {} (installed; takes effect at next login; Linux: next user-manager start)",
        collapse_home(&login.display().to_string())
    );
    match lock_holder() {
        Some(pid) => println!("relay: running (pid {pid}); unchanged"),
        None => println!("relay: stopped; unchanged"),
    }
    println!("help: vega post relay status; way back: vega post relay uninstall");
    Ok(())
}

/// Remove future login startup. Keep the running daemon and its identity pin.
pub fn uninstall() -> Result<(), Failure> {
    if let Some(m) = manager() {
        remove_login_for(m)?;
    }
    println!("login_service: removed (running vegad and pinned env unchanged; loaded starter expires at logout)");
    Ok(())
}

// ------------------------------------------------------------- status

/// What `relay status` knows, also as `--json` (the inbox reads it).
fn status_value() -> Result<Value, Failure> {
    let holder = lock_holder();
    let state = holder.as_deref().and_then(running_state);
    let legacy = legacy_unit()
        .and_then(|m| unit_path(m).ok())
        .map(|p| collapse_home(&p.display().to_string()));
    Ok(json!({
        "host": host(),
        "running": holder.is_some(),
        "pid": holder,
        "version": state.as_ref().and_then(|s| s["version"].as_str().map(String::from)),
        "binary": if holder.is_some() { binary_state(state.as_ref()) } else { "-" },
        "exe": state.as_ref().and_then(|s| s["exe"].as_str().map(collapse_home)),
        "since": state.as_ref()
            .and_then(|s| s["started_ms"].as_u64())
            .and_then(|ms| vega_herdr::local_time(Some((ms / 1000) as i64))),
        "mode": holder.as_ref().and_then(|_| read_mode()),
        "broker": holder.as_ref().and_then(|_| read_broker()),
        "api": holder.as_deref().and_then(read_api),
        "legacy_unit": legacy,
        "login_service": manager().map(login_state_for).transpose()?,
        "log": collapse_home(&log_path()?.display().to_string()),
    }))
}

fn login_service_line(v: &Value) -> Option<String> {
    let service = &v["login_service"];
    service["state"].as_str().map(|state| {
        format!(
            "login_service: {state}, {} ({}; loaded: {}; runtime: {}; {})",
            service["path"].as_str().unwrap_or("-"),
            service["manager"].as_str().unwrap_or("-"),
            service["loaded"]
                .as_bool()
                .map_or("unknown", |b| if b { "yes" } else { "no" }),
            service["runtime"].as_str().unwrap_or("unknown"),
            service["activation"].as_str().unwrap_or("-"),
        )
    })
}

pub fn status(as_json: bool) -> Result<(), Failure> {
    load_env_file();
    let v = status_value()?;
    if as_json {
        println!("{v}");
        return Ok(());
    }
    let s = |k: &str| v[k].as_str().unwrap_or("-").to_string();
    println!("host: {}", s("host"));
    if v["running"].as_bool() == Some(true) {
        println!("vegad: running, pid {}, since {}", s("pid"), s("since"));
        println!("version: {}, binary {}", s("version"), s("binary"));
        println!("exe: {}", s("exe"));
        println!("mode: {}", s("mode"));
        println!("api: {}", s("api"));
        let broker = s("broker");
        println!("broker: {broker}");
        if broker.starts_with("local") {
            println!(
                "off: {} (vegad probes for a broker every minute)",
                crate::LOCAL_OFF
            );
        }
    } else {
        println!("vegad: stopped");
    }
    if let Some(u) = v["legacy_unit"].as_str() {
        println!("legacy_unit: {u} (installed; arrange migration during planned downtime)");
    }
    if let Some(line) = login_service_line(&v) {
        println!("{line}");
    }
    if let Some(warnings) = v["login_service"]["warnings"].as_array() {
        for warning in warnings.iter().filter_map(Value::as_str) {
            println!("warning: {warning}");
        }
    }
    let log = log_path()?;
    let tail = fs::read_to_string(&log)
        .map(|t| {
            let lines: Vec<&str> = t.lines().collect();
            lines[lines.len().saturating_sub(5)..].join("\n")
        })
        .unwrap_or_default();
    if tail.trim().is_empty() {
        println!("log: {} (empty)", s("log"));
    } else {
        println!("log[{}]: {}", tail.lines().count(), s("log"));
        for l in tail.lines() {
            println!("  {l}");
        }
    }
    if v["running"].as_bool() != Some(true) {
        println!("help: vega post relay start");
    } else if s("binary") == "stale" {
        println!("help: the binary was replaced; vegad re-execs within seconds; a relay from before self-exec needs a planned restart");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn login_formats_keep_starter_detached_and_escape_arguments() {
        let args = vec![
            "/usr/bin/env".into(),
            "-i".into(),
            "PATH=/A & B/$tools/%bin".into(),
            "/A & B/vega-post".into(),
            "relay".into(),
            "start".into(),
        ];
        let mac = login_body(Manager::Launchd, &args);
        assert!(mac.contains("<string>/A &amp; B/vega-post</string>"));
        assert!(mac.contains("<key>RunAtLoad</key><true/>"));
        assert!(mac.contains("<key>AbandonProcessGroup</key><true/>"));
        assert!(!mac.contains("KeepAlive"));
        let linux = login_body(Manager::Systemd, &args);
        assert!(linux.contains("Type=oneshot\nRemainAfterExit=yes\nKillMode=process\n"));
        assert!(linux.contains("\"PATH=/A & B/$$tools/%%bin\""));
        assert!(linux.contains("\"/A & B/vega-post\" \"relay\" \"start\""));
        assert!(!linux.contains("Restart="));
        assert_eq!(systemd_quote("a%$\"\\b"), "\"a%%$$\\\"\\\\b\"");
    }

    /// Exercise both platform implementations with no access to the user's manager.
    #[test]
    fn login_services_in_scratch_home() {
        use std::os::unix::fs::PermissionsExt;
        if env::var_os("VEGA_LOGIN_TEST").is_none() {
            let d = tempfile::tempdir().unwrap();
            let bin = d.path().join("bin");
            fs::create_dir(&bin).unwrap();
            for name in ["launchctl", "systemctl"] {
                let path = bin.join(name);
                fs::write(
                    &path,
                    "#!/bin/sh\necho \"$*\" >> \"$HOME/calls\"\ntest -f \"$HOME/loaded\" || exit 1\nprintf 'LoadState=loaded\\nActiveState=active\\nstate = not running\\n'\n",
                )
                .unwrap();
                fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
            }
            let output = Command::new(env::current_exe().unwrap())
                .args(["--exact", "service::tests::login_services_in_scratch_home"])
                .env_clear()
                .env("VEGA_LOGIN_TEST", "1")
                .env("HOME", d.path())
                .env("XDG_CONFIG_HOME", d.path().join("config"))
                .env("XDG_DATA_HOME", d.path().join("data"))
                .env("XDG_STATE_HOME", d.path().join("state"))
                .env("XDG_CACHE_HOME", d.path().join("cache"))
                .env("XDG_RUNTIME_DIR", d.path().join("run"))
                .env("PATH", &bin)
                .env("VEGA_POST_HOST", "fixture-host")
                .env("HC_TERMINAL_ID", "fixture-terminal")
                .env("REX_CLIENT_ID", "fixture-client")
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            return;
        }
        let root = home().unwrap();
        let exe = root.join("bin/vega-post");
        fs::write(&exe, "#!/bin/sh\nprintf '%s\\n' \"$*\" > \"$HOME/args\"\n/usr/bin/env > \"$HOME/environment\"\n").unwrap();
        fs::set_permissions(&exe, fs::Permissions::from_mode(0o755)).unwrap();
        let p = Plan { exe, env: vec![] };
        fs::create_dir_all(root.join(".local/bin")).unwrap();
        let _running = lock(false).unwrap();
        let pid = std::process::id().to_string();
        // Poison the installing shell with old mise installs and agent shims.
        let bin = root.join("bin");
        let old_tool = root.join(".local/share/mise/installs/nats-server/old/bin");
        env::set_var(
            "PATH",
            env::join_paths([
                root.join(".local/share/vega/shims/bin"),
                old_tool.clone(),
                bin.clone(),
            ])
            .unwrap(),
        );
        for m in [Manager::Launchd, Manager::Systemd] {
            // Reinstall must replace a previous shell snapshot without any
            // manager call or signal to a running daemon.
            let path = install_login_for(m, &p).unwrap();
            let mut old_args = login_argv(&p).unwrap();
            *old_args
                .iter_mut()
                .find(|a| a.starts_with("PATH="))
                .unwrap() = format!("PATH={}:{}", bin.display(), old_tool.display());
            fs::write(&path, login_body(m, &old_args)).unwrap();
            let old = login_state_for(m).unwrap();
            assert_eq!(old["state"], "installed");
            assert_eq!(old["warnings"].as_array().unwrap().len(), 1);
            assert!(old["warnings"][0]
                .as_str()
                .unwrap()
                .contains("nats-server/old/bin"));
            fs::remove_file(root.join("calls")).unwrap();
            let path = install_login_for(m, &p).unwrap();
            let text = fs::read_to_string(&path).unwrap();
            let pinned = pinned_path(m, &text).unwrap();
            assert_eq!(pinned, daemon_path(&p.exe).unwrap());
            assert!(!pinned.contains("/installs/"));
            assert!(!pinned.contains("/vega/shims"));
            assert_ne!(text, login_body(m, &old_args));
            let modified = fs::metadata(&path).unwrap().modified().unwrap();
            assert_eq!(install_login_for(m, &p).unwrap(), path);
            assert_eq!(fs::read_to_string(&path).unwrap(), text);
            assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), modified);
            assert_eq!(lock_holder().as_deref(), Some(pid.as_str()));
            // Install/reinstall do not contact either service manager.
            assert!(!root.join("calls").exists());
            assert_eq!(login_state_for(m).unwrap()["state"], "installed");
            assert!(login_state_for(m).unwrap()["warnings"]
                .as_array()
                .unwrap()
                .is_empty());
            assert_eq!(login_state_for(m).unwrap()["loaded"], false);
            fs::write(root.join("loaded"), "").unwrap();
            let state = login_state_for(m).unwrap();
            assert_eq!(state["loaded"], true);
            assert_eq!(
                state["runtime"],
                if m == Manager::Launchd {
                    "not running"
                } else {
                    "active"
                }
            );
            fs::remove_file(root.join("loaded")).unwrap();
            if m == Manager::Systemd {
                fs::remove_file(login_link(&path)).unwrap();
                assert_eq!(login_state_for(m).unwrap()["state"], "disabled");
                install_login_for(m, &p).unwrap();
            }
            fs::remove_file(root.join("calls")).unwrap();
            remove_login_for(m).unwrap();
            remove_login_for(m).unwrap();
            assert!(!path.exists());
            assert!(!root.join("calls").exists());
            assert_eq!(login_state_for(m).unwrap()["state"], "not installed");
            assert!(!root.join("calls").exists());
        }
        // Execute exactly the service argv against a fake starter. env -i clears
        // selectors dynamically, even if the manager inherited them after install.
        let argv = login_argv(&p).unwrap();
        assert!(Command::new(&argv[0])
            .args(&argv[1..])
            .status()
            .unwrap()
            .success());
        assert_eq!(
            fs::read_to_string(root.join("args")).unwrap(),
            "relay start\n"
        );
        let vars = fs::read_to_string(root.join("environment")).unwrap();
        for name in [
            "HOME",
            "PATH",
            "XDG_CONFIG_HOME",
            "XDG_DATA_HOME",
            "XDG_STATE_HOME",
            "XDG_CACHE_HOME",
            "XDG_RUNTIME_DIR",
            "VEGA_POST_HOST",
        ] {
            assert!(
                vars.lines()
                    .any(|line| line.starts_with(&format!("{name}="))),
                "{vars}"
            );
        }
        assert!(vars.contains("VEGA_POST_HOST=fixture-host\n"));
        assert!(!vars.contains("HC_TERMINAL_ID="));
        assert!(!vars.contains("REX_CLIENT_ID="));
    }

    #[test]
    fn install_identity_checks_registry_and_preserves_wsl_pin() {
        use std::net::TcpListener;
        use std::os::unix::fs::PermissionsExt;
        if env::var_os("VEGA_INSTALL_HOST_TEST").is_none() {
            let d = tempfile::tempdir().unwrap();
            let bin = d.path().join("bin");
            fs::create_dir(&bin).unwrap();
            fs::write(bin.join("hostname"), "#!/bin/sh\necho io-wsl\n").unwrap();
            fs::set_permissions(bin.join("hostname"), fs::Permissions::from_mode(0o755)).unwrap();
            std::os::unix::fs::symlink(env::current_exe().unwrap(), bin.join("vega-post")).unwrap();
            let port = TcpListener::bind("127.0.0.1:0")
                .unwrap()
                .local_addr()
                .unwrap()
                .port();
            let config = d.path().join("nats.conf");
            fs::write(
                &config,
                format!(
                    "listen: 127.0.0.1:{port}\njetstream {{ store_dir: \"{}\", max_file_store: 64G }}\n",
                    d.path().join("nats").display()
                ),
            )
            .unwrap();
            let mut server = Command::new("nats-server")
                .arg("-c")
                .arg(&config)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap();
            let status = Command::new(env::current_exe().unwrap())
                .args([
                    "--exact",
                    "service::tests::install_identity_checks_registry_and_preserves_wsl_pin",
                ])
                .env_clear()
                .env("VEGA_INSTALL_HOST_TEST", "1")
                .env("VEGA_NATS_URL", format!("nats://127.0.0.1:{port}"))
                .env("HOME", d.path())
                .env("PATH", &bin)
                .status()
                .unwrap();
            let _ = server.kill();
            let _ = server.wait();
            assert!(status.success());
            return;
        }
        // The real hostname resolver and planner run against a WSL-style fake.
        assert_eq!(host(), "io-wsl");
        let rt = crate::runtime().unwrap();
        rt.block_on(async {
            let until = Instant::now() + Duration::from_secs(5);
            let client = loop {
                if let Ok(c) = async_nats::connect(crate::url()).await {
                    break c;
                }
                assert!(Instant::now() < until);
                tokio::time::sleep(Duration::from_millis(20)).await;
            };
            let kv = async_nats::jetstream::new(client)
                .create_key_value(async_nats::jetstream::kv::Config {
                    bucket: vega_registry::BUCKET.into(),
                    ..Default::default()
                })
                .await
                .unwrap();
            kv.put(
                vega_registry::beat_key("io"),
                json!({"schema":2,"at":now_ms()/1000}).to_string().into(),
            )
            .await
            .unwrap();
        });
        assert!(install_host_warning().unwrap().unwrap().contains("io-wsl"));
        let initial = plan().unwrap();
        assert!(initial
            .env
            .contains(&("VEGA_POST_HOST".into(), "io-wsl".into())));
        env::set_var("VEGA_POST_HOST", "io");
        assert!(install_host_warning().unwrap().is_none());
        write_env_file(&plan().unwrap().env).unwrap();
        env::remove_var("VEGA_POST_HOST");
        assert_eq!(host(), "io");
        let pinned = plan().unwrap();
        assert!(pinned.env.contains(&("VEGA_POST_HOST".into(), "io".into())));
        assert!(install_host_warning().unwrap().is_none());
        env::set_var("VEGA_POST_HOST", "replacement");
        assert!(plan()
            .unwrap()
            .env
            .contains(&("VEGA_POST_HOST".into(), "replacement".into())));
        env::set_var("VEGA_NATS_URL", "nats://127.0.0.1:1");
        assert!(install_host_warning().unwrap().is_some());
        // An inbox-only host cannot read the registry: no false warning.
        env::set_var("VEGA_POST_INBOX_ONLY", "replacement");
        assert!(install_host_warning().unwrap().is_none());
        env::remove_var("VEGA_POST_INBOX_ONLY");
    }

    #[test]
    fn install_warns_for_unverified_host_identity() {
        let warning = host_warning("io-wsl", false).unwrap();
        assert!(warning.contains("io-wsl"));
        assert!(warning.contains("VEGA_POST_HOST=<registry-host> vega post relay install"));
        assert!(host_warning("io", true).is_none());
    }

    fn scratch(name: &str) -> PathBuf {
        let d = env::temp_dir().join(format!("vega-service-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn daemon_drops_terminal_context() {
        for key in [
            "HC_TERMINAL_ID",
            "HC_TERMINAL_SOCKET",
            "HC_SCOPE",
            "HC_SESSION",
            "HC_FUTURE",
            "VEGA_PLUGIN_MUX",
            "VEGA_INTERNAL_PLUGIN_STACK",
        ] {
            assert!(terminal_env(key), "{key}");
        }
        for key in ["PATH", "VEGA_POST_HOST"] {
            assert!(!terminal_env(key), "{key}");
        }
    }

    #[test]
    fn detached_relay_inherits_the_starters_resolved_host() {
        const TEST: &str = "VEGA_DETACHED_HOST_TEST";
        if env::var_os(TEST).is_none() {
            let out = Command::new(env::current_exe().unwrap())
                .args([
                    "--exact",
                    "service::tests::detached_relay_inherits_the_starters_resolved_host",
                    "--nocapture",
                ])
                .env_clear()
                .env(TEST, "1")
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
        let temp = tempfile::tempdir().unwrap();
        env::set_var("HOME", temp.path());
        env::remove_var("XDG_STATE_HOME");
        let state = state_dir().unwrap();
        fs::create_dir_all(&state).unwrap();
        fs::write(state.join("vegad.env"), "VEGA_POST_HOST=pinned-host\n").unwrap();
        let exe = temp.path().join("fake-relay");
        fs::write(
            &exe,
            "#!/bin/sh\nprintf '%s' \"$VEGA_POST_HOST\" > \"$HOME/child-host\"\ntest -z \"${VEGA_PLUGIN_MUX-}${VEGA_INTERNAL_PLUGIN_STACK-}\"\n",
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&exe, fs::Permissions::from_mode(0o755)).unwrap();
        for (shell, expected) in [
            (None, "pinned-host"),
            (Some(""), "pinned-host"),
            (Some("shell-host"), "shell-host"),
        ] {
            match shell {
                Some(value) => env::set_var("VEGA_POST_HOST", value),
                None => env::remove_var("VEGA_POST_HOST"),
            }
            load_env_file();
            env::set_var("VEGA_PLUGIN_MUX", "/foreground-only");
            env::set_var("VEGA_INTERNAL_PLUGIN_STACK", "mux");
            assert_eq!(host(), expected);
            assert!(spawn_detached(&exe).unwrap().wait().unwrap().success());
            assert_eq!(
                fs::read_to_string(temp.path().join("child-host")).unwrap(),
                expected
            );
            assert!(state.join(format!("post-relay-{expected}.log")).exists());
        }
    }

    #[test]
    fn generation_reexec_preserves_lock_and_queued_pointer_and_drops_shell_overrides() {
        const TEST: &str = "VEGA_GENERATION_HANDOFF_TEST";
        let phase = env::var(TEST).unwrap_or_default();
        if phase.is_empty() {
            let temp = tempfile::tempdir().unwrap();
            let root = temp.path().join("data/vega/install");
            for version in ["first", "second", "rollback"] {
                let image = root.join("generations").join(version).join("vega-post");
                fs::create_dir_all(image.parent().unwrap()).unwrap();
                fs::copy(env::current_exe().unwrap(), image).unwrap();
            }
            fs::create_dir_all(temp.path().join(".local/bin")).unwrap();
            std::os::unix::fs::symlink(root.join("generations/first"), root.join("current"))
                .unwrap();
            fs::hard_link(
                root.join("generations/first/vega-post"),
                temp.path().join(".local/bin/vega-post"),
            )
            .unwrap();
            let output = Command::new(temp.path().join(".local/bin/vega-post"))
                .args(["--exact", "service::tests::generation_reexec_preserves_lock_and_queued_pointer_and_drops_shell_overrides", "--nocapture"])
                .env_clear().env(TEST, "before").env("HOME", temp.path())
                .env("XDG_DATA_HOME", temp.path().join("data")).env("XDG_STATE_HOME", temp.path().join("state"))
                .env("XDG_CONFIG_HOME", temp.path().join("config")).env("VEGA_POST_HOST", "fixture-host")
                .output().unwrap();
            assert!(
                output.status.success(),
                "{}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(temp.path().join("handoff-passed").is_file());
            return;
        }
        let lock = lock(false).unwrap();
        let captured = Upgrade::new(RunningImage::capture());
        assert_eq!(captured.exe, home().unwrap().join(".local/bin/vega-post"));
        assert!(captured.image.starts_with(
            home()
                .unwrap()
                .join("data/vega/install/generations")
                .canonicalize()
                .unwrap()
        ));
        if phase != "before" {
            assert!(env::var_os("VEGA_PLUGIN_MUX").is_none());
            assert!(env::var_os("VEGA_INTERNAL_PLUGIN_STACK").is_none());
            let handoff = take_handoff().unwrap();
            assert_eq!(handoff["queued"], json!(["pointer"]));
            assert_eq!(handoff["pid"], json!(std::process::id()));
            assert!(take_handoff().is_none());
            if phase == "rolledback" {
                fs::write(home().unwrap().join("handoff-passed"), "ok").unwrap();
                return;
            }
        }
        // Exactly the pre-generation watcher: current_exe, no symlink awareness.
        let mut upgrade = Upgrade::at(env::current_exe().unwrap(), Duration::ZERO);
        let root = home().unwrap().join("data/vega/install");
        let next = if phase == "before" {
            "second"
        } else {
            "rollback"
        };
        std::os::unix::fs::symlink(root.join("generations").join(next), root.join("pending"))
            .unwrap();
        fs::rename(root.join("pending"), root.join("current")).unwrap();
        let public = home().unwrap().join(".local/bin/vega-post");
        fs::hard_link(
            root.join("generations").join(next).join("vega-post"),
            public.with_extension("pending"),
        )
        .unwrap();
        fs::rename(public.with_extension("pending"), &public).unwrap();
        assert!(!upgrade.due());
        assert!(upgrade.due());
        save_handoff(json!({"queued": ["pointer"], "pid": std::process::id()})).unwrap();
        env::set_var(
            TEST,
            if phase == "before" {
                "after"
            } else {
                "rolledback"
            },
        );
        env::set_var("VEGA_PLUGIN_MUX", "/foreground-only");
        env::set_var("VEGA_INTERNAL_PLUGIN_STACK", "mux");
        fs::remove_file(
            root.join("generations")
                .join(if phase == "before" { "first" } else { "second" })
                .join("vega-post"),
        )
        .unwrap();
        panic!("reexec returned: {}", reexec(&lock, upgrade.exe()));
    }

    #[test]
    fn lock_wait_keeps_startup_image_and_notices_publication() {
        const TEST: &str = "VEGA_WAITING_IMAGE_TEST";
        if env::var_os(TEST).is_none() {
            let temp = tempfile::tempdir().unwrap();
            let root = temp.path().join("data/vega/install");
            let first = root.join("generations/first/vega-post");
            let second = root.join("generations/second/vega-post");
            for path in [&first, &second] {
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::copy(env::current_exe().unwrap(), path).unwrap();
            }
            let public = temp.path().join(".local/bin/vega-post");
            fs::create_dir_all(public.parent().unwrap()).unwrap();
            fs::hard_link(&first, &public).unwrap();
            std::os::unix::fs::symlink(first.parent().unwrap(), root.join("current")).unwrap();
            let state = temp.path().join("state/vega");
            fs::create_dir_all(&state).unwrap();
            let holder = File::create(state.join("post-relay-fixture-host.lock")).unwrap();
            holder.lock().unwrap();
            let log = temp.path().join("waiting.log");
            let mut child = Command::new(&public)
                .args(["--exact", "service::tests::lock_wait_keeps_startup_image_and_notices_publication", "--nocapture"])
                .env_clear().env(TEST, "1").env("HOME", temp.path())
                .env("XDG_DATA_HOME", temp.path().join("data"))
                .env("XDG_STATE_HOME", temp.path().join("state"))
                .env("VEGA_POST_HOST", "fixture-host")
                .stdout(File::create(&log).unwrap()).stderr(Stdio::piped()).spawn().unwrap();
            let until = Instant::now() + Duration::from_secs(10);
            while !fs::read_to_string(&log).unwrap().contains("waiting for the lock") {
                if Instant::now() >= until {
                    let _ = child.kill();
                    let _ = child.wait();
                    panic!("child did not wait: {}", fs::read_to_string(&log).unwrap());
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            // Publish B while the process mapped from A is blocked on the lock.
            std::os::unix::fs::symlink(second.parent().unwrap(), root.join("pending")).unwrap();
            fs::rename(root.join("pending"), root.join("current")).unwrap();
            fs::hard_link(&second, public.with_extension("pending")).unwrap();
            fs::rename(public.with_extension("pending"), &public).unwrap();
            drop(holder);
            let output = child.wait_with_output().unwrap();
            assert!(output.status.success(), "{}{}", String::from_utf8_lossy(&output.stdout), fs::read_to_string(&log).unwrap());
            let recorded: Value = serde_json::from_slice(&fs::read(state.join("post-relay-fixture-host.json")).unwrap()).unwrap();
            assert_eq!(Path::new(recorded["image"].as_str().unwrap()), first.canonicalize().unwrap());
            assert_ne!(recorded["exe_id"].as_str(), exe_id(&public).as_ref().map(|id| id.0.as_str()));
            #[cfg(not(target_os = "linux"))]
            assert_eq!(recorded["image_certain"], false);
            return;
        }
        // Same order as main -> relay: capture first, then wait, then construct.
        let started = RunningImage::capture();
        let _lock = lock(true).unwrap();
        let mut upgrade = Upgrade::new(started);
        upgrade.settle = Duration::ZERO;
        upgrade.write_state();
        assert_eq!(upgrade.exe(), home().unwrap().join(".local/bin/vega-post"));
        assert!(upgrade.due(), "replacement published during lock wait must be noticed");
    }

    #[test]
    fn generation_switch_watches_stable_entry_and_flat_path_is_unchanged() {
        let d = scratch("generation-upgrade");
        let root = d.join("install");
        let first = root.join("generations/first/vega-post");
        let second = root.join("generations/second/vega-post");
        for (path, bytes) in [(&first, "first"), (&second, "second")] {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, bytes).unwrap();
        }
        let public = d.join("vega-post");
        std::os::unix::fs::symlink(first.parent().unwrap(), root.join("current")).unwrap();
        std::os::unix::fs::symlink(root.join("current/vega-post"), &public).unwrap();
        let watched = stable_generation_exe(&first, &root, &public);
        assert_eq!(watched, public);
        let deleted = PathBuf::from(format!("{} (deleted)", public.display()));
        assert_eq!(stable_generation_exe(&deleted, &root, &public), public);
        let mut upgrade = Upgrade::at(watched, Duration::ZERO);
        assert!(!upgrade.due());
        std::os::unix::fs::symlink(second.parent().unwrap(), root.join("pending")).unwrap();
        fs::rename(root.join("pending"), root.join("current")).unwrap();
        assert!(!upgrade.due());
        assert!(upgrade.due());
        assert_eq!(fs::read_to_string(upgrade.exe()).unwrap(), "second");
        // Even after the saved generation disappears, re-exec has a live path.
        fs::remove_dir_all(first.parent().unwrap()).unwrap();
        assert!(upgrade.exe().is_file());
        let flat = d.join("flat/vega-post");
        assert_eq!(
            stable_generation_exe(&flat, &d.join("absent"), &public),
            flat
        );
    }

    #[test]
    fn upgrade_is_due_once_a_replaced_binary_is_stable() {
        let d = scratch("upgrade");
        let exe = d.join("vega-post");
        fs::write(&exe, "old").unwrap();
        let mut u = Upgrade::at(exe.clone(), Duration::ZERO);
        assert!(!u.due(), "unchanged");
        // Replace by rename, as cargo install does.
        let tmp = d.join("tmp");
        fs::write(&tmp, "new binary").unwrap();
        fs::rename(&tmp, &exe).unwrap();
        assert!(!u.due(), "just changed: maybe still being written");
        assert!(u.due(), "unchanged since");
        let mut slow = Upgrade::at(exe.clone(), Duration::from_secs(3600));
        fs::write(&tmp, "slow").unwrap();
        fs::rename(&tmp, &exe).unwrap();
        assert!(!slow.due() && !slow.due(), "not settled yet");
        fs::write(&tmp, "new binary").unwrap();
        fs::rename(&tmp, &exe).unwrap();
        u.due();
        assert!(u.due());
        u.failed();
        assert!(!u.due(), "a failed exec waits for the next change");
        fs::write(&tmp, "newer binary!").unwrap();
        fs::rename(&tmp, &exe).unwrap();
        assert!(!u.due());
        assert!(u.due(), "the next change counts again");
        fs::remove_file(&exe).unwrap();
        assert!(!u.due(), "a missing file is never due");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn handoff_only_for_the_same_pid_and_fresh() {
        let v = json!({"pid": 42, "at_ms": 1_000, "state": {"x": 1}}).to_string();
        assert_eq!(handoff_for(&v, 42, 2_000), Some(json!({"x": 1})));
        assert_eq!(handoff_for(&v, 43, 2_000), None, "another process");
        assert_eq!(handoff_for(&v, 42, 1_000 + 61_000), None, "too old");
        assert_eq!(handoff_for("garbage", 42, 2_000), None);
    }

    #[test]
    fn env_file_keeps_only_pinned_keys() {
        let t = "# c\nVEGA_NATS_URL=nats://a:4222\nPATH=/evil\nDOLT_REMOTE_USER=u\nbad line\n";
        assert_eq!(
            parse_env(t),
            vec![
                ("VEGA_NATS_URL".into(), "nats://a:4222".into()),
                ("DOLT_REMOTE_USER".into(), "u".into()),
            ]
        );
    }

    #[test]
    fn daemon_path_has_a_fixed_order_on_macos_and_linux() {
        let home = Path::new("/home/u");
        let exe = home.join(".local/bin/vega-post");
        for (optional, expected) in [
            (
                vec!["/home/u/.local/share/mise/shims", "/opt/homebrew/bin", "/opt/homebrew/sbin", "/usr/local/bin"],
                "/home/u/.local/bin:/opt/vega/bin:/home/u/.local/share/mise/shims:/opt/homebrew/bin:/opt/homebrew/sbin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin",
            ),
            (
                vec!["/home/u/.local/share/mise/shims", "/home/linuxbrew/.linuxbrew/bin", "/home/linuxbrew/.linuxbrew/sbin", "/usr/local/bin", "/usr/local/sbin"],
                "/home/u/.local/bin:/opt/vega/bin:/home/u/.local/share/mise/shims:/home/linuxbrew/.linuxbrew/bin:/home/linuxbrew/.linuxbrew/sbin:/usr/local/bin:/usr/local/sbin:/usr/bin:/bin:/usr/sbin:/sbin",
            ),
        ] {
            let path = daemon_path_with(&exe, home, Some("/opt/vega/bin".into()), |p| {
                optional.iter().any(|d| p == Path::new(d))
            });
            assert_eq!(path, expected);
        }
        // Missing optional dirs are omitted; own/vega/local dirs deduplicate.
        assert_eq!(
            daemon_path_with(&exe, home, Some("/home/u/.local/bin".into()), |_| false),
            "/home/u/.local/bin:/usr/bin:/bin:/usr/sbin:/sbin"
        );
        // Even a vega discovered in the agent-only shims cannot add that dir.
        assert_eq!(
            daemon_path_with(
                &exe,
                home,
                Some("/home/u/.local/share/vega/shims/bin".into()),
                |_| false
            ),
            "/home/u/.local/bin:/usr/bin:/bin:/usr/sbin:/sbin"
        );
    }

    #[test]
    fn pinned_path_warning_reads_each_service_format_and_escapes() {
        let d = tempfile::tempdir().unwrap();
        let tools = d.path().join(r#"tools & <xml> $cash %bin "quoted" \slash"#);
        fs::create_dir(&tools).unwrap();
        let path = tools.display().to_string();
        for m in [Manager::Launchd, Manager::Systemd] {
            let body = login_body(
                m,
                &[
                    "/usr/bin/env".into(),
                    "-i".into(),
                    format!("PATH={path}:/usr/bin"),
                ],
            );
            assert_eq!(pinned_path(m, &body).unwrap(), format!("{path}:/usr/bin"));
            assert!(pinned_path_warnings(m, &body).is_empty());
            fs::remove_dir(&tools).unwrap();
            let warnings = pinned_path_warnings(m, &body);
            assert_eq!(warnings.len(), 1);
            assert!(warnings[0].contains(&collapse_home(&path)));
            assert!(warnings[0].contains("vega post relay install"));
            fs::create_dir(&tools).unwrap();
            assert!(pinned_path(m, "no service").is_none());
            assert!(pinned_path_warnings(m, "no service").is_empty());
        }
    }

    #[test]
    fn binary_state_compares_the_file_now() {
        let d = scratch("binary");
        let exe = d.join("vega-post");
        fs::write(&exe, "a").unwrap();
        let id = exe_id(&exe).unwrap().0;
        let s = json!({"exe": exe.display().to_string(), "exe_id": id});
        assert_eq!(binary_state(Some(&s)), "current");
        let tmp = d.join("tmp");
        fs::write(&tmp, "bb").unwrap();
        fs::rename(&tmp, &exe).unwrap();
        assert_eq!(binary_state(Some(&s)), "stale");
        assert_eq!(binary_state(None), "unknown");
        let _ = fs::remove_dir_all(&d);
    }
}
