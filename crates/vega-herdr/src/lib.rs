//! Shared by the vega plugins that talk to the multiplexer (hc): the
//! `error{code,message,hint}` contract, the hc transport (locally or on a
//! `--machine`), and finding the terminal that hosts this process.

pub mod asks;
pub mod badges;
#[cfg(unix)]
pub mod builder;
pub mod capacity;
pub mod catalog;
#[cfg(unix)]
pub mod cutover;
pub mod daemon_health;
pub mod dialog;
pub mod draft;
pub mod gather;
pub mod hc;
pub mod hosts;
pub mod launch;
pub mod platform;
pub mod steering;
pub(crate) use hc::{own_terminal, Terminal};
pub mod lanes;
pub mod mail;
pub mod mail_grants;
pub mod mux;
pub mod notes;
pub mod otlp;
pub mod pane;
pub mod pane_state;
pub mod paused;
pub mod project;
pub mod remote_mode;
pub mod resets;
pub mod resume;
pub mod routes;
pub mod service_config;
pub mod state;
pub mod theme;
pub mod ui;
pub mod vegad_env;
pub mod waiting;
#[cfg(unix)]
pub mod waits;

use std::env;
use std::io::Read;
use std::process::{Command, Output, Stdio};
use std::sync::OnceLock;
use std::thread;
use std::time::{Duration, Instant};

use serde_json::Value;

/// The machine that `--machine` targets; `None` is this machine.
static MACHINE: OnceLock<Option<String>> = OnceLock::new();

static BOUNDED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The limit of a daemon's hc call. The unit tests take a second: their fake hc
/// stalls on purpose.
const DAEMON_CALL_TIMEOUT: Duration = if cfg!(test) {
    Duration::from_secs(1)
} else {
    Duration::from_secs(5)
};

/// Enable before starting daemon workers: every hc subprocess, including
/// calls in shared helpers, must yield control even when hc stops answering.
pub fn bound_daemon_calls() {
    BOUNDED.store(true, std::sync::atomic::Ordering::Relaxed);
}

pub fn machine() -> Option<&'static str> {
    MACHINE.get().and_then(|m| m.as_deref())
}

/// ` --machine <label>` for hints, so suggested commands keep the target.
pub fn mflag() -> String {
    machine()
        .map(|m| format!(" --machine {m}"))
        .unwrap_or_default()
}

/// A pane id as the user should see it: `io:w1:p2` on another machine, bare
/// on this one. Focus helpers accept either form.
pub fn qualify(machine: Option<&str>, pane: &str) -> String {
    match machine {
        Some(m) => format!("{m}:{pane}"),
        None => pane.to_string(),
    }
}

/// A failure rendered as `error{code,message,hint}` on stdout.
#[derive(Debug)]
pub struct Failure {
    pub code: String,
    pub message: String,
    pub hint: String,
}

impl Failure {
    /// A transport cannot currently be reached, including a missing binary or deadline.
    pub fn is_unavailable(&self) -> bool {
        self.is_timeout()
            || matches!(
                self.code.as_str(),
                "hc_unavailable"
                    | "hc_not_found"
                    | "app_unavailable"
                    | "mux_unavailable"
                    | "rex_unavailable"
                    | "rex_not_found"
            )
    }

    /// The configured backend executable is missing (rather than temporarily offline).
    pub fn is_missing_backend(&self) -> bool {
        matches!(self.code.as_str(), "hc_not_found" | "rex_not_found")
    }

    pub fn is_timeout(&self) -> bool {
        matches!(self.code.as_str(), "hc_timeout" | "rex_timeout")
    }
    pub fn is_bad_output(&self) -> bool {
        matches!(
            self.code.as_str(),
            "hc_bad_output" | "app_bad_output" | "rex_bad_output"
        )
    }
    /// Removal was refused because the terminal still runs.
    pub fn is_live(&self) -> bool {
        matches!(self.code.as_str(), "hc_live" | "rex_live")
    }

    pub fn is_not_found(&self) -> bool {
        self.code == "pane_not_found"
    }

    pub fn new(code: &str, message: impl Into<String>, hint: &str) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            hint: hint.into(),
        }
    }
}

pub fn print_failure(f: &Failure) {
    // Several commands can share a pipe. Format first so line-buffered
    // stdout can emit the header and its row together in one short write.
    let record = format!(
        "error{{code,message,hint}}:\n  {},{},{}\n",
        f.code,
        cell(&f.message),
        cell(&f.hint)
    );
    print!("{record}");
}

/// Render the shared error contract for opt-in machine consumers.
pub fn print_failure_json(f: &Failure) {
    println!(
        "{}",
        serde_json::json!({"error": {"code": f.code, "message": f.message, "hint": f.hint}})
    );
}

#[cfg(unix)]
pub fn local_host() -> String {
    Command::new("hostname")
        .arg("-s")
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_else(|_| "unknown".into())
}

/// Local wall-clock time for humans, e.g. `2026-10-07 12:05 CEST`: now, or the
/// given Unix time. Uses `date` (BSD `-r`, GNU `-d @`) to avoid a timezone
/// dependency; `None` if neither works.
pub fn local_time(unix: Option<i64>) -> Option<String> {
    const FMT: &str = "+%Y-%m-%d %H:%M %Z";
    let attempts: Vec<Vec<String>> = match unix {
        None => vec![vec![FMT.into()]],
        Some(t) => vec![
            vec!["-r".into(), t.to_string(), FMT.into()],
            vec!["-d".into(), format!("@{t}"), FMT.into()],
        ],
    };
    attempts.into_iter().find_map(|args| {
        let out = Command::new("date").args(&args).output().ok()?;
        let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
        (out.status.success() && !s.is_empty()).then_some(s)
    })
}

/// Runs `cmd` and returns its output, or `None` if it outlives `timeout`
/// (then it is killed). Pipes are drained on threads so a full pipe cannot
/// block the child.
pub fn output_within(cmd: &mut Command, timeout: Duration) -> std::io::Result<Option<Output>> {
    output_with_stdin_within(cmd, timeout, Stdio::null())
}

/// Like [`output_within`], with an explicit cancellation request for workers
/// whose owner is about to exec. On cancellation the worker kills the group
/// and waits for the direct child before reporting `Interrupted`.
pub fn output_within_cancellable(
    cmd: &mut Command,
    timeout: Duration,
    cancel: &std::sync::atomic::AtomicBool,
) -> std::io::Result<Option<Output>> {
    run_output(cmd, timeout, Stdio::null(), Some(cancel))
}

/// The bounded runner with an explicit input source (for one-shot RPC calls).
pub fn output_with_stdin_within(
    cmd: &mut Command,
    timeout: Duration,
    stdin: Stdio,
) -> std::io::Result<Option<Output>> {
    run_output(cmd, timeout, stdin, None)
}

fn run_output(
    cmd: &mut Command,
    timeout: Duration,
    stdin: Stdio,
    cancel: Option<&std::sync::atomic::AtomicBool>,
) -> std::io::Result<Option<Output>> {
    const POLL: Duration = Duration::from_millis(20);
    let cancelled = || cancel.is_some_and(|flag| flag.load(std::sync::atomic::Ordering::Acquire));
    if cancelled() {
        return Err(std::io::ErrorKind::Interrupted.into());
    }
    let start = Instant::now();
    platform::isolate(cmd);
    let mut child = cmd
        .stdin(stdin)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let _tree = match platform::ProcessTree::attach(&mut child) {
        Ok(tree) => tree,
        Err(e) => {
            kill_and_reap(child);
            return Err(e);
        }
    };
    let drain = |r: Option<Box<dyn Read + Send>>| {
        let (tx, rx) = std::sync::mpsc::channel();
        let reader = thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(mut r) = r {
                let _ = r.read_to_end(&mut buf);
            }
            let _ = tx.send(buf);
        });
        (rx, reader)
    };
    let (out, reading_out) = drain(
        child
            .stdout
            .take()
            .map(|s| Box::new(s) as Box<dyn Read + Send>),
    );
    let (err, reading_err) = drain(
        child
            .stderr
            .take()
            .map(|s| Box::new(s) as Box<dyn Read + Send>),
    );
    let status = loop {
        if cancelled() {
            return cancel_output(child);
        }
        // A descendant can retain a pipe after the client exits. While
        // cancellation is possible keep the leader's PID reserved until
        // both readers are done, so we never signal a recycled group ID.
        if cancel.is_none() || (reading_out.is_finished() && reading_err.is_finished()) {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) => {}
                Err(e) => {
                    kill_and_reap(child);
                    return Err(e);
                }
            }
        }
        if start.elapsed() >= timeout {
            kill_and_reap(child);
            return Ok(None);
        }
        thread::sleep(POLL);
    };
    let receive = |rx: std::sync::mpsc::Receiver<Vec<u8>>| {
        rx.recv_timeout(timeout.saturating_sub(start.elapsed()))
            .ok()
    };
    match (receive(out), receive(err)) {
        (Some(stdout), Some(stderr)) => Ok(Some(Output {
            status,
            stdout,
            stderr,
        })),
        _ => {
            kill_and_reap(child);
            Ok(None)
        }
    }
}

fn cancel_output(mut child: std::process::Child) -> std::io::Result<Option<Output>> {
    platform::kill_tree(&mut child);
    // Also target the direct client if it left the original group. Only the
    // worker waits here. A self-exec would discard a detached waiter.
    let _ = child.kill();
    child.wait()?;
    Err(std::io::ErrorKind::Interrupted.into())
}

/// End the isolated command, including descendants retaining its pipes, and
/// reap off the caller: even SIGKILL can wait on a kernel I/O stall.
fn kill_and_reap(mut child: std::process::Child) {
    platform::kill_tree(&mut child);
    thread::spawn(move || {
        let _ = child.wait();
    });
}

/// One-shot transport output; a failed write can still carry hc's diagnosis.
pub(crate) struct RpcLine {
    pub line: std::io::Result<Vec<u8>>,
    pub stderr: Vec<u8>,
}

const RPC_STDERR_LIMIT: usize = 16 * 1024;

/// Drain continuously, retaining only the tail even when hc floods stderr.
fn drain_rpc_stderr(mut reader: impl Read, tail: &std::sync::Mutex<Vec<u8>>) {
    let mut chunk = [0; 4096];
    loop {
        match reader.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                let mut tail = tail.lock().expect("stderr tail lock");
                let excess = (tail.len() + n).saturating_sub(RPC_STDERR_LIMIT);
                tail.drain(..excess);
                tail.extend_from_slice(&chunk[..n]);
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
}

/// Exchange one newline-delimited request/reply while keeping stdin open.
/// The deadline covers writing and reading; cleanup never waits on the caller.
pub(crate) fn rpc_line_within(
    cmd: &mut Command,
    input: Vec<u8>,
    timeout: Option<Duration>,
) -> std::io::Result<Option<RpcLine>> {
    use std::io::{BufRead, BufReader, Write};
    let start = Instant::now();
    platform::isolate(cmd);
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let _tree = match platform::ProcessTree::attach(&mut child) {
        Ok(tree) => tree,
        Err(e) => {
            kill_and_reap(child);
            return Err(e);
        }
    };
    let mut stdin = child.stdin.take().expect("piped stdin");
    let stdout = child.stdout.take().expect("piped stdout");
    let stderr = child.stderr.take().expect("piped stderr");
    let tail = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let captured = tail.clone();
    let (err_tx, err_rx) = std::sync::mpsc::channel();
    thread::spawn(move || {
        drain_rpc_stderr(stderr, &captured);
        let _ = err_tx.send(());
    });
    let (tx, rx) = std::sync::mpsc::channel();
    thread::spawn(move || {
        let result = (|| {
            stdin.write_all(&input)?;
            let mut line = Vec::new();
            BufReader::new(stdout).read_until(b'\n', &mut line)?;
            Ok(line)
        })();
        // hc connect exits at stdin EOF, dropping any in-flight replies.
        drop(stdin);
        let _ = tx.send(result);
    });
    let result = match timeout {
        Some(timeout) => match rx.recv_timeout(timeout.saturating_sub(start.elapsed())) {
            Ok(result) => Ok(Some(result)),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => Ok(None),
            Err(e) => Err(std::io::Error::other(e)),
        },
        None => rx.recv().map_err(std::io::Error::other).map(Some),
    };
    // A reply completes this connection. Neither exit status nor descendants
    // retaining inherited pipes should delay a one-shot RPC.
    kill_and_reap(child);
    result.map(|result| {
        result.map(|line| {
            let valid_reply = line
                .as_ref()
                .ok()
                .and_then(|line| serde_json::from_slice::<Value>(line).ok())
                .is_some_and(|v| {
                    v["jsonrpc"] == "2.0"
                        && v["id"] == 1
                        && (v.get("result").is_some() || v.get("error").is_some())
                });
            if !valid_reply {
                // Cleanup has killed descendants holding stderr open. Never join
                // the reader: even killed processes can stall in kernel I/O.
                let grace = Duration::from_millis(100);
                let budget =
                    timeout.map_or(grace, |t| grace.min(t.saturating_sub(start.elapsed())));
                let _ = err_rx.recv_timeout(budget);
            }
            let stderr = tail.lock().expect("stderr tail lock").clone();
            RpcLine { line, stderr }
        })
    })
}

/// The terminal that hosts this process.
pub struct Me {
    pub pane: String,
    pub workspace: String,
    pub agent: String,
    /// The agent kind if herdr detects one, else the program we run under:
    /// e.g. `zsh` for a plain shell, `opencode` for an undetected harness.
    pub program: String,
    pub cwd: String,
}

/// Clock ticks (10 ms each on Linux) within which `podman exec` forks its
/// conmon.
const EXEC_START_WINDOW: u64 = 100;

/// True if this process runs in a container entered by a `podman exec` (e.g.
/// `toolbox run`) whose client descends from one of `pids`. The exec'd tree
/// hangs off `conmon`, so plain ancestry stops there; the client is found by
/// container name and start time, and must be the only candidate.
pub(crate) fn reaches_via_container(pids: &[u32]) -> bool {
    let Ok(table) = process_table() else {
        return false;
    };
    let lineage = ancestors(&table, std::process::id());
    container_client(&table, &lineage).is_some_and(|client| {
        reaches(client, pids, |pid| {
            table.iter().find(|(p, _)| *p == pid).map(|&(_, pp)| pp)
        })
    })
}

/// The same unique toolbox client is required with or without an ID hint.
fn container_client(table: &[(u32, u32)], lineage: &[u32]) -> Option<u32> {
    let names = comm_names(lineage.iter());
    let conmon = names.iter().find(|(_, n)| n == "conmon").map(|(p, _)| *p)?;
    let container = proc_cmdline(conmon).and_then(|a| conmon_container(&a))?;
    let conmon_start = proc_start(conmon)?;
    let near: Vec<u32> = table
        .iter()
        .map(|(p, _)| *p)
        .filter(|&p| {
            let Some(argv) = proc_cmdline(p) else {
                return false;
            };
            let argv: Vec<&str> = argv.iter().map(String::as_str).collect();
            is_exec_of(&argv, &container)
                && proc_start(p).is_some_and(|s| s.abs_diff(conmon_start) <= EXEC_START_WINDOW)
        })
        .collect();
    match near.as_slice() {
        [client] => Some(*client),
        _ => None,
    }
}

/// The container name of a conmon command line (`-n <name>`).
fn conmon_container(argv: &[String]) -> Option<String> {
    let i = argv.iter().position(|a| a == "-n")?;
    argv.get(i + 1).cloned()
}

/// True if `argv` is a `podman ... exec ... <container> ...` client.
fn is_exec_of(argv: &[&str], container: &str) -> bool {
    argv.first().is_some_and(|a| a.ends_with("podman"))
        && argv.contains(&"exec")
        && argv.contains(&container)
}

fn proc_cmdline(pid: u32) -> Option<Vec<String>> {
    let raw = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
    Some(
        raw.split(|b| *b == 0)
            .filter(|a| !a.is_empty())
            .map(|a| String::from_utf8_lossy(a).into_owned())
            .collect(),
    )
}

/// Start time in clock ticks since boot, from `/proc/<pid>/stat`.
fn proc_start(pid: u32) -> Option<u64> {
    start_ticks(&std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?)
}

/// Field 22 of a `/proc/<pid>/stat` line; the comm field may hold spaces.
fn start_ticks(stat: &str) -> Option<u64> {
    stat.rsplit_once(')')?
        .1
        .split_whitespace()
        .nth(19)?
        .parse()
        .ok()
}

/// `pid -> command name` for the given pids, from one `ps` call.
#[cfg(unix)]
fn comm_names<'a>(pids: impl Iterator<Item = &'a u32>) -> Vec<(u32, String)> {
    let list = pids.map(u32::to_string).collect::<Vec<_>>().join(",");
    if list.is_empty() {
        return Vec::new();
    }
    let Ok(out) = Command::new("ps")
        .args(["-o", "pid=,comm=", "-p", &list])
        .output()
    else {
        return Vec::new();
    };
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| {
            let (pid, comm) = l.trim().split_once(char::is_whitespace)?;
            Some((pid.parse().ok()?, comm.trim().to_string()))
        })
        .collect()
}

/// True if `pid` or one of its ancestors is in `targets`. Stops at init, on a
/// cycle, or after 64 steps.
fn reaches(pid: u32, targets: &[u32], parent: impl Fn(u32) -> Option<u32>) -> bool {
    let mut cur = pid;
    for _ in 0..64 {
        if targets.contains(&cur) {
            return true;
        }
        match parent(cur) {
            Some(p) if p > 1 && p != cur => cur = p,
            _ => return false,
        }
    }
    false
}

/// Parent pid of one process, from `ps -o ppid= -p`.
#[cfg(unix)]
fn parent_of(pid: u32) -> Option<u32> {
    let out = Command::new("ps")
        .args(["-o", "ppid=", "-p", &pid.to_string()])
        .output()
        .ok()?;
    String::from_utf8_lossy(&out.stdout).trim().parse().ok()
}

/// `pid -> ppid` for all processes, from `ps`.
#[cfg(unix)]
fn process_table() -> Result<Vec<(u32, u32)>, Failure> {
    let out = Command::new("ps")
        .args(["-axo", "pid=,ppid="])
        .output()
        .map_err(|e| Failure::new("ps_failed", e.to_string(), "check that `ps` is on PATH"))?;
    Ok(String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| {
            let mut it = l.split_whitespace().map(str::parse::<u32>);
            Some((it.next()?.ok()?, it.next()?.ok()?))
        })
        .collect())
}

/// `pid` and all its ancestors, nearest first.
fn ancestors(table: &[(u32, u32)], pid: u32) -> Vec<u32> {
    let mut lineage = vec![pid];
    let mut cur = pid;
    while let Some(&(_, ppid)) = table.iter().find(|(p, _)| *p == cur) {
        if ppid <= 1 || lineage.contains(&ppid) {
            break;
        }
        lineage.push(ppid);
        cur = ppid;
    }
    lineage
}

pub fn str_of<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or("-")
}

/// Quotes a TOON cell when it contains a delimiter or quote.
pub fn cell(s: &str) -> String {
    if s.contains([',', '"', '\n']) {
        format!("\"{}\"", s.replace('"', "\\\"").replace('\n', " "))
    } else {
        s.to_string()
    }
}

pub fn collapse_home(path: &str) -> String {
    #[cfg(unix)]
    let home = env::var("HOME").ok();
    #[cfg(windows)]
    let home = platform::home().map(|p| p.to_string_lossy().into_owned());
    match home {
        Some(home) if path.starts_with(&home) => format!("~{}", &path[home.len()..]),
        _ => path.to_string(),
    }
}

/// `/Users/<u>/x` or `/home/<u>/x` -> `~/x`, so paths compare across machines
/// whose home dirs differ.
pub fn home_relative(path: &str) -> String {
    let local = collapse_home(path);
    if local.starts_with('~') {
        return local;
    }
    for prefix in ["/Users/", "/home/"] {
        if let Some(rest) = path.strip_prefix(prefix) {
            return match rest.split_once('/') {
                Some((_, tail)) => format!("~/{tail}"),
                None => "~".to_string(),
            };
        }
    }
    path.to_string()
}

/// `path` with symlinks resolved, or as given if it does not exist.
pub fn canonical(path: &str) -> String {
    std::fs::canonicalize(path)
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| path.to_string())
}

/// Project membership compares v2 IDs only. Callers resolve local metadata
/// first; registry consumers use the owner's published project and host.
pub fn in_project(project: &str, record: &Value) -> bool {
    record["schema"] == 2 && record["project"].as_str() == Some(project)
}

/// Status order for agent lists: what needs attention first.
pub const STATUS_ORDER: [&str; 5] = ["blocked", "working", "done", "idle", "unknown"];

pub fn status_rank(status: &str) -> usize {
    STATUS_ORDER
        .iter()
        .position(|s| *s == status)
        .unwrap_or(STATUS_ORDER.len())
}

/// Aggregate like `1 blocked, 2 idle`, in attention order.
pub fn status_counts(agents: &[&Value]) -> String {
    let mut counts: Vec<(&str, usize)> = Vec::new();
    for a in agents {
        let s = str_of(a, "agent_status");
        match counts.iter_mut().find(|(k, _)| *k == s) {
            Some((_, n)) => *n += 1,
            None => counts.push((s, 1)),
        }
    }
    counts.sort_by_key(|(s, _)| status_rank(s));
    let line = counts
        .iter()
        .map(|(s, n)| format!("{n} {s}"))
        .collect::<Vec<_>>()
        .join(", ");
    // herdr: both mean ready for input; they differ only in whether a human
    // looked at the pane since the agent finished.
    if counts.iter().any(|(s, _)| *s == "done" || *s == "idle") {
        format!("{line} (done: finished, not yet viewed; idle: viewed)")
    } else {
        line
    }
}

/// The agent name set by `vega mux spawn`, or `-`.
pub fn agent_name(a: &Value) -> &str {
    match a["name"].as_str() {
        Some(n) if !n.is_empty() => n,
        _ => "-",
    }
}

/// `w3V:p1 (claude, name rev, ~/src/x)`. Without a detected agent, `program`
/// is what runs in the pane, e.g. `w3V:p1B (zsh, ~/src/x)`.
pub fn me_line(pane: &str, program: &str, name: &str, cwd: &str) -> String {
    let name = match name {
        "-" => String::new(),
        n => format!(", name {}", cell(n)),
    };
    format!("{pane} ({program}{name}, {})", cell(cwd))
}

/// Sets the machine for all later multiplexer calls; call once at startup.
/// This machine's own host name means local: `vega uac` prints it as the
/// machine of local agents, and hc knows no machine by that label.
pub fn set_machine(m: Option<String>) {
    let m = m.filter(|l| !l.eq_ignore_ascii_case(&local_host()));
    let _ = MACHINE.set(m);
}

#[cfg(windows)]
fn parent_of(pid: u32) -> Option<u32> {
    platform::parent_of(pid)
}
#[cfg(windows)]
fn process_table() -> Result<Vec<(u32, u32)>, Failure> {
    platform::processes()
        .map(|p| p.into_iter().map(|(id, parent, _)| (id, parent)).collect())
        .map_err(|e| {
            Failure::new(
                "process_table_failed",
                e.to_string(),
                "check Windows process access",
            )
        })
}
#[cfg(windows)]
fn comm_names<'a>(pids: impl Iterator<Item = &'a u32>) -> Vec<(u32, String)> {
    let ids: Vec<_> = pids.copied().collect();
    platform::processes()
        .unwrap_or_default()
        .into_iter()
        .filter(|(id, _, _)| ids.contains(id))
        .map(|(id, _, name)| (id, name))
        .collect()
}

#[cfg(windows)]
pub fn local_host() -> String {
    env::var("COMPUTERNAME")
        .unwrap_or_else(|_| "unknown".into())
        .to_lowercase()
}

#[cfg(test)]
mod tests {
    #[test]
    fn rpc_stderr_retains_only_bounded_tail() {
        let mut input = vec![b'x'; super::RPC_STDERR_LIMIT * 4];
        input.extend_from_slice(b"final diagnosis");
        let tail = std::sync::Mutex::new(Vec::new());
        super::drain_rpc_stderr(input.as_slice(), &tail);
        let tail = tail.into_inner().unwrap();
        assert_eq!(tail.len(), super::RPC_STDERR_LIMIT);
        assert_eq!(tail, input[input.len() - super::RPC_STDERR_LIMIT..]);
    }

    use super::*;
    use serde_json::json;

    #[test]
    #[cfg(unix)]
    fn subprocess_deadline_covers_a_stall_and_inherited_pipes() {
        for script in ["sleep 10", "sleep 10 & exit 0"] {
            let start = Instant::now();
            let result = output_within(
                Command::new("sh").args(["-c", script]),
                Duration::from_millis(100),
            )
            .unwrap();
            assert!(result.is_none(), "{script}");
            assert!(start.elapsed() < Duration::from_secs(2));
        }
        let result = output_within(
            Command::new("sh").args(["-c", "printf ok"]),
            Duration::from_secs(2),
        )
        .unwrap()
        .unwrap();
        assert_eq!(result.stdout, b"ok");
    }

    #[test]
    fn in_project_compares_ids_and_never_interprets_locations() {
        let a = json!({"schema": 2, "project": "github.com/team/repo", "repo_key": "/one/.git"});
        let b = json!({"schema": 2, "project": "github.com/team/repo", "cwd": "/different/clone"});
        assert!(in_project("github.com/team/repo", &a));
        assert!(in_project("github.com/team/repo", &b));
        assert!(!in_project("github.com/team/fork", &a));
        assert!(!in_project(
            "github.com/team/repo",
            &json!({"repo_key": "github.com/team/repo"})
        ));
    }

    #[test]
    fn qualify_prefixes_other_machines_only() {
        assert_eq!(qualify(Some("io"), "w1:p2"), "io:w1:p2");
        assert_eq!(qualify(None, "w1:p2"), "w1:p2");
    }

    #[test]
    fn status_counts_in_attention_order() {
        let a = [
            json!({"agent_status": "idle"}),
            json!({"agent_status": "blocked"}),
            json!({"agent_status": "idle"}),
        ];
        let refs: Vec<&Value> = a.iter().collect();
        assert_eq!(
            status_counts(&refs),
            "1 blocked, 2 idle (done: finished, not yet viewed; idle: viewed)"
        );
        let busy = [json!({"agent_status": "working"})];
        let refs: Vec<&Value> = busy.iter().collect();
        assert_eq!(status_counts(&refs), "1 working");
    }

    #[test]
    fn me_line_names_the_agent_or_the_program() {
        assert_eq!(
            me_line("w3V:p1C", "claude", "mux-list", "~/src/v"),
            "w3V:p1C (claude, name mux-list, ~/src/v)"
        );
        assert_eq!(
            me_line("w3V:p1", "codex", "-", "~/src/v"),
            "w3V:p1 (codex, ~/src/v)"
        );
        assert_eq!(
            me_line("w3V:p1B", "zsh", "-", "~/src/v"),
            "w3V:p1B (zsh, ~/src/v)"
        );
    }

    #[test]
    fn ancestors_walk_up_to_init_and_stop_on_cycles() {
        let table = [(50, 40), (40, 30), (30, 1), (7, 8), (8, 7)];
        assert_eq!(ancestors(&table, 50), vec![50, 40, 30]);
        assert_eq!(ancestors(&table, 7), vec![7, 8]);
        assert_eq!(ancestors(&table, 99), vec![99]);
    }

    #[test]
    fn reaches_walks_parents_until_a_pane_pid() {
        let table = [(50, 40), (40, 30), (30, 1)];
        let parent = |pid| table.iter().find(|(p, _)| *p == pid).map(|(_, pp)| *pp);
        assert!(reaches(50, &[30], parent));
        assert!(reaches(50, &[50], parent));
        assert!(!reaches(50, &[99], parent));
        assert!(!reaches(7, &[99], |_| Some(7))); // cycle
    }

    #[test]
    fn start_ticks_survives_spaces_in_comm() {
        let stat =
            "42 (my (odd) prog) S 1 42 42 0 -1 4194560 100 0 0 0 1 2 0 0 20 0 1 0 987654 1 2";
        assert_eq!(start_ticks(stat), Some(987654));
        assert_eq!(start_ticks("garbage"), None);
    }

    #[test]
    fn conmon_names_its_container() {
        let argv: Vec<String> = ["/usr/bin/conmon", "-c", "abc", "-n", "code", "-t"]
            .map(String::from)
            .to_vec();
        assert_eq!(conmon_container(&argv).as_deref(), Some("code"));
        assert_eq!(conmon_container(&argv[..3]), None);
    }

    #[test]
    fn podman_exec_client_matches_by_container_name() {
        let exec = [
            "podman",
            "--log-level",
            "error",
            "exec",
            "--tty",
            "code",
            "zsh",
        ];
        assert!(is_exec_of(&exec, "code"));
        assert!(!is_exec_of(&exec, "other"));
        assert!(!is_exec_of(&["toolbox", "enter", "code"], "code"));
        assert!(!is_exec_of(&["podman", "ps", "code"], "code"));
    }

    #[test]
    fn cell_quotes_delimiters() {
        assert_eq!(cell("a,b"), "\"a,b\"");
        assert_eq!(cell("plain"), "plain");
    }
}

pub mod history;

mod hc_schema;
