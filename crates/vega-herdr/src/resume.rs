//! In-place resume of agents whose kept hc terminal came back as a shell
//! after a reboot or core restart (docs/design/hc-migration-inventory.md, "Resume after a
//! reboot"). hc keeps the terminal (address, name, labels, parent) but never
//! reruns its command; vega types the harness resume command into the shell.
mod epoch;

use crate::state::{spawn_records, SpawnRecord};
use crate::Failure;
use serde_json::Value;
use std::env;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Shells whose syntax `command_line` uses (`K=V cmd`, `&&`).
const SHELLS: &[&str] = &["zsh", "bash", "sh", "dash", "ksh", "fish"];

/// What vegad does with lost agents after a boot or hc restart (`resume.toml` `mode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Off,
    Offer,
    Auto,
}

/// `$XDG_CONFIG_HOME/vega/resume.toml`, `mode = "offer" | "auto" | "off"`;
/// missing, unreadable or any other value means auto.
pub fn mode() -> Mode {
    config_dir()
        .and_then(|d| std::fs::read_to_string(d.join("resume.toml")).ok())
        .map(|t| parse_mode(&t))
        .unwrap_or(Mode::Auto)
}

pub fn parse_mode(text: &str) -> Mode {
    let doc: toml_edit::DocumentMut = match text.parse() {
        Ok(d) => d,
        Err(_) => return Mode::Auto,
    };
    match doc.get("mode").and_then(|v| v.as_str()) {
        Some("offer") => Mode::Offer,
        Some("off") => Mode::Off,
        _ => Mode::Auto,
    }
}

fn config_dir() -> Option<PathBuf> {
    crate::platform::config_home().map(|d| d.join("vega"))
}

/// The harness arguments that resume `session`.
pub fn resume_args(kind: &str, session: Option<&str>) -> Result<Vec<String>, Failure> {
    let flag = match kind {
        "codex" => "resume",
        "claude" => "--resume",
        "pi" => "--session",
        _ => return Err(Failure::new(
            "unsupported_kind",
            format!("reopen does not support {kind}"),
            "start a new agent with `vega mux spawn <name> --kind claude|codex|pi --tier balanced`",
        )),
    };
    let session = session.filter(|s| !s.is_empty()).ok_or_else(|| {
        Failure::new(
            "no_session",
            "no agent session was recorded for this agent",
            "start a new agent with `vega mux spawn <name> --kind claude|codex|pi --tier balanced`",
        )
    })?;
    Ok(vec![flag.into(), session.into()])
}

/// A live terminal whose foreground is a plain shell with nothing running in it.
pub fn shell_idle(t: &Value) -> bool {
    let fg = &t["foreground"];
    let program = fg["argv"][0]
        .as_str()
        .or(fg["name"].as_str())
        .unwrap_or("")
        .trim_start_matches('-');
    let base = Path::new(program)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("");
    let pid = fg["pid"].as_u64();
    t["state"] == "live"
        && SHELLS.contains(&base)
        && pid.is_some()
        && pid == t["pid"].as_u64()
        && t["status"]["app"].as_str().is_none_or(str::is_empty)
        && !matches!(t["status"]["state"].as_str(), Some("working" | "blocked"))
}

fn pi_dir(cwd: &str) -> Option<PathBuf> {
    let home = crate::platform::home().map(PathBuf::into_os_string)?;
    let folder = format!("--{}--", cwd.trim_start_matches('/').replace('/', "-"));
    Some(Path::new(&home).join(".pi/agent/sessions").join(folder))
}

/// pi sessions of `cwd`: (id, start in Unix s, modified), from each file's header.
fn pi_sessions(cwd: &str) -> Vec<(String, i64, std::time::SystemTime)> {
    let Some(dir) = pi_dir(cwd) else {
        return vec![];
    };
    let mut out = vec![];
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("jsonl") {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let Some(head) = text
            .lines()
            .next()
            .and_then(|l| serde_json::from_str::<Value>(l).ok())
        else {
            continue;
        };
        if head["type"] != "session" || head["cwd"] != cwd {
            continue;
        }
        let (Some(id), Some(at)) = (
            head["id"].as_str(),
            head["timestamp"]
                .as_str()
                .and_then(crate::capacity::parse_rfc3339),
        ) else {
            continue;
        };
        let modified = entry
            .metadata()
            .and_then(|m| m.modified())
            .unwrap_or(std::time::UNIX_EPOCH);
        out.push((id.to_string(), at, modified));
    }
    out
}

/// The pi session a spawn started: the first one in its cwd at or after its
/// launch. Later sessions there are other pi runs (e.g. game sims).
pub fn pi_session_since(cwd: &str, started_ms: u64) -> Option<String> {
    let since = (started_ms / 1000) as i64 - 5;
    pi_sessions(cwd)
        .into_iter()
        .filter(|(_, at, _)| *at >= since)
        .min_by_key(|(_, at, _)| *at)
        .map(|(id, _, _)| id)
}

/// The pi session being written now in `cwd`: the calling pi's own one.
pub fn pi_session_current(cwd: &str) -> Option<String> {
    pi_sessions(cwd)
        .into_iter()
        .max_by_key(|(_, _, modified)| *modified)
        .map(|(id, _, _)| id)
}

/// The recorded session, or for pi the session file its launch started.
pub fn session_of(r: &SpawnRecord) -> Option<String> {
    r.session.clone().filter(|s| !s.is_empty()).or_else(|| {
        (r.kind == "pi")
            .then_some(r.started_ms)
            .flatten()
            .and_then(|at| pi_session_since(&r.cwd, at))
    })
}

/// Model and provider choices of a hand-started harness argv (no task, no
/// resume flags): an in-place resume repeats them after the default args.
pub fn passthrough(argv: &[String]) -> Vec<String> {
    const VALUED: &[&str] = &[
        "--model",
        "-m",
        "--provider",
        "--thinking",
        "--permission-mode",
        "--effort",
    ];
    let mut out = vec![];
    let mut i = 1;
    while i < argv.len() {
        let a = argv[i].as_str();
        if a.split_once('=').is_some_and(|(f, _)| VALUED.contains(&f)) {
            out.push(a.to_string());
        } else if VALUED.contains(&a) {
            if let Some(v) = argv.get(i + 1) {
                out.extend([a.to_string(), v.clone()]);
                i += 1;
            }
        }
        i += 1;
    }
    out
}

fn quote(s: &str) -> String {
    if !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_./=:,@%+".contains(c))
    {
        s.into()
    } else {
        format!("'{}'", s.replace('\'', r"'\''"))
    }
}

/// A shell-quoted manual fallback for a local close receipt.
pub fn invocation(kind: &str, session: Option<&str>) -> Result<String, Failure> {
    let args = resume_args(kind, session)?;
    Ok(std::iter::once(kind)
        .chain(args.iter().map(String::as_str))
        .map(quote)
        .collect::<Vec<_>>()
        .join(" "))
}

/// Change to the recorded cwd and resume the harness with its launch environment.
/// As on spawn, an approved `direnv exec .` wraps the harness inside any toolbox launcher.
pub fn command_line(r: &SpawnRecord, session: &str) -> Result<String, Failure> {
    #[cfg(unix)]
    if crate::builder::recovery(r, Some(session))? {
        return command_line_with(r, session, None, false);
    }
    command_line_with(
        r,
        session,
        crate::launch::toolbox_launcher().as_deref(),
        true,
    )
}

fn command_line_with(
    r: &SpawnRecord,
    session: &str,
    launcher: Option<&str>,
    allow_direnv: bool,
) -> Result<String, Failure> {
    let mut argv = if r.argv.is_empty() {
        let mut a = vec![r.kind.clone()];
        a.extend(
            crate::launch::default_args(&r.kind)
                .iter()
                .map(|s| s.to_string()),
        );
        a.extend(r.extra.iter().cloned());
        a
    } else {
        r.argv.clone()
    };
    argv.extend(resume_args(&r.kind, Some(session))?);
    if allow_direnv {
        #[cfg(unix)]
        crate::launch::apply_direnv(
            &mut argv,
            crate::launch::direnv_allowed(&r.kind, &r.cwd, launcher),
        );
    }
    let mut words = vec![];
    if let Some(l) = launcher {
        words.extend([quote(l), "env".into()]);
    }
    for var in &r.env {
        if let Some((k, v)) = var.split_once('=') {
            if !k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                words.push(format!("{k}={}", quote(v)));
            }
        }
    }
    words.extend(argv.iter().map(|a| quote(a)));
    Ok(format!("cd {} && {}", quote(&r.cwd), words.join(" ")))
}

/// The record of a terminal's current occupant (same address and name).
fn record_of<'a>(t: &Value, records: &'a [SpawnRecord]) -> Option<&'a SpawnRecord> {
    let address = t["address"].as_str()?;
    let name = t["name"].as_str().unwrap_or("");
    records
        .iter()
        .find(|r| r.backend == "hc" && r.pane == address && r.name == name)
}

/// Lost agents in a `terminal.list` result: local kept terminals at an idle
/// shell whose record has a session. Each with its session.
pub fn candidates(list: &Value, records: &[SpawnRecord]) -> Vec<(SpawnRecord, String)> {
    list["terminals"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|t| {
            t["address"].as_str().is_some_and(crate::pane::is_hc_id)
                && t["keep"] == true
                && shell_idle(t)
        })
        .filter_map(|t| record_of(t, records))
        .filter_map(|r| session_of(r).map(|s| (r.clone(), s)))
        .collect()
}

/// Type the resume command into `r`'s terminal after re-checking that it
/// still is the same terminal at an idle shell.
pub fn resume_in_place(r: &SpawnRecord, session: &str) -> Result<String, Failure> {
    if !crate::mux::current()?.caps().shell_recovery {
        return Err(Failure::new(
            "mux_unsupported",
            "shell recovery unavailable",
            "use vega mux spawn with the harness resume arguments",
        ));
    }
    let line = command_line(r, session)?;
    if !Path::new(&r.cwd).is_dir() {
        return Err(Failure::new(
            "cwd_gone",
            format!("recorded cwd {} no longer exists", r.cwd),
            "restore the directory or worktree before reopening",
        ));
    }
    let t = crate::hc::hc_local(&["get", &r.pane])?;
    if t["name"].as_str().unwrap_or("") != r.name || !shell_idle(&t) {
        return Err(Failure::new(
            "not_idle_shell",
            format!("{} is not at an idle shell", r.pane),
            &format!("inspect `vega mux show {}`", r.pane),
        ));
    }
    #[cfg(unix)]
    if crate::builder::local(false)? {
        crate::builder::core(crate::mux::current()?, None, false)?;
    }
    #[cfg(unix)]
    let admission = if let Some(context) = &r.steering {
        Some(crate::steering::guard::recovery(
            context,
            &r.pane,
            if context.dispatch.is_some() {
                "recover"
            } else {
                "resume"
            },
            serde_json::json!({}),
        )?)
    } else {
        None
    };
    // No caller: a shell gets the bare line, never a tagged message.
    crate::hc::rpc(
        "terminal.send",
        serde_json::json!({"terminal": r.pane, "text": line}),
        crate::DAEMON_CALL_TIMEOUT,
    )?;
    #[cfg(unix)]
    if let Some(context) = r.steering.as_ref().filter(|c| c.dispatch.is_some()) {
        crate::steering::guard::recovery(
            context,
            &r.pane,
            "recovered",
            serde_json::json!({"pane":r.pane,"nonce":admission.as_ref().and_then(|v|v["dispatch"]["nonce"].as_str())}),
        )?;
    }
    Ok(line)
}

/// The record and session for a kept terminal of this machine at an idle
/// shell, for `vega mux reopen <t>`; `None` when it is something else.
pub fn lost(target: &str) -> Option<(SpawnRecord, String)> {
    if !crate::mux::current().ok()?.caps().shell_recovery {
        return None;
    }
    let t = crate::hc::hc_local(&["get", target]).ok()?;
    if !shell_idle(&t) {
        return None;
    }
    let records = spawn_records();
    let r = record_of(&t, &records)?;
    session_of(r).map(|s| (r.clone(), s))
}

/// Capture a verified caller's current session, independent of --machine scope.
/// Existing launch records retain their argv, env, parent and selection metadata.
pub fn record_verified(t: &Value, session: Option<String>) -> Option<SpawnRecord> {
    let id = t["address"].as_str()?;
    let kind = live_kind(t)?;
    let name = t["name"].as_str().unwrap_or("");
    let old = crate::state::spawn_of_on(None, id, name, kind);
    let actor = env::var("BEADS_ACTOR").ok();
    let r = captured(t, session, actor.as_deref(), old.as_ref())?;
    if old.as_ref().is_none_or(|old| old.session != r.session) {
        crate::state::save_spawn_on(None, &r).ok()?;
    }
    Some(r)
}

pub(crate) fn live_kind(t: &Value) -> Option<&str> {
    if t["state"] != "live" || !t["address"].as_str().is_some_and(crate::pane::is_hc_id) {
        return None;
    }
    let program = t["foreground"]["argv"][0]
        .as_str()
        .and_then(|a| Path::new(a).file_name()?.to_str());
    match program.or(t["status"]["app"].as_str())? {
        "claude" | "claude-code" => Some("claude"),
        "codex" => Some("codex"),
        "pi" => Some("pi"),
        // Node-based harnesses identify themselves through hc's app detection.
        "node" => match t["status"]["app"].as_str()? {
            "claude-code" | "claude" => Some("claude"),
            "codex" => Some("codex"),
            _ => None,
        },
        _ => None,
    }
}

fn explicit_session(t: &Value, kind: &str) -> Option<String> {
    let argv = t["foreground"]["argv"].as_array()?;
    let flag = match kind {
        "claude" => "--resume",
        "codex" => "resume",
        _ => return None,
    };
    argv.windows(2).find_map(|w| {
        (w[0].as_str() == Some(flag))
            .then(|| w[1].as_str())
            .flatten()
            .filter(|s| !s.is_empty() && !s.starts_with('-'))
            .map(String::from)
    })
}

fn captured(
    t: &Value,
    session: Option<String>,
    actor: Option<&str>,
    old: Option<&SpawnRecord>,
) -> Option<SpawnRecord> {
    let kind = live_kind(t)?;
    let session = session
        .filter(|s| !s.is_empty())
        .or_else(|| old.and_then(|r| r.session.clone()))
        .or_else(|| explicit_session(t, kind));
    let mut r = if let Some(old) = old {
        old.clone()
    } else {
        if t["keep"] != true {
            return None;
        }
        let session = session.clone()?; // No cwd/newest-file guessing.
        let cwd = t["foreground"]["cwd"].as_str().or(t["cwd"].as_str())?;
        if cwd.is_empty() {
            return None;
        }
        let argv = t["foreground"]["argv"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .filter_map(|a| a.as_str().map(String::from))
            .collect::<Vec<_>>();
        let mut launch = vec![kind.to_string()];
        launch.extend(
            crate::launch::default_args(kind)
                .iter()
                .map(|a| a.to_string()),
        );
        launch.extend(passthrough(&argv));
        SpawnRecord {
            backend: "hc".into(),
            pane: t["address"].as_str()?.into(),
            name: t["name"].as_str().unwrap_or("").into(),
            kind: kind.into(),
            cwd: cwd.into(),
            mode: "headed".into(),
            session: Some(session),
            argv: launch,
            env: actor
                .filter(|a| !a.is_empty())
                .map(|a| format!("BEADS_ACTOR={a}"))
                .into_iter()
                .collect(),
            ..Default::default()
        }
    };
    if r.steering.is_none() {
        let meta = &t["labels"];
        if let Some(dispatch) = meta["vega.dispatch"].as_str() {
            r.steering = Some(crate::steering::Context {
                project: meta["vega.project"].as_str()?.into(),
                owner: meta["vega.owner"].as_str()?.into(),
                bead: meta["vega.bead"].as_str()?.into(),
                dispatch: Some(dispatch.into()),
            });
        }
    }
    r.session = session;
    Some(r)
}

/// The daemon scan only adopts explicit session argv, never guesses from cwd.
/// Existing records (including spawned agents) are left untouched.
pub fn record_scan(list: &Value) {
    for t in list["terminals"].as_array().into_iter().flatten() {
        let Some(kind) = live_kind(t) else { continue };
        let Some(id) = t["address"].as_str() else {
            continue;
        };
        if crate::state::state_file_on("spawns", None, id).is_some_and(|p| p.exists()) {
            continue;
        }
        if let Some(r) = captured(t, explicit_session(t, kind), None, None) {
            let _ = crate::state::save_spawn_on(None, &r);
        }
    }
}

/// Record explicit sessions from a typed local inventory, preserving scan policy.
pub fn record_terminals(terminals: &[crate::mux::Terminal]) {
    // Shell recovery is an hc facility; Rex has no proof for in-place recovery.
    if !crate::mux::current().is_ok_and(|m| m.caps().shell_recovery) {
        return;
    }
    for t in terminals {
        if t.id.machine.is_some() || t.state != crate::mux::State::Live {
            continue;
        }
        // Reuse the established capture policy within this crate. Consumers never
        // need the hc wire shape to record an explicit foreground resume argv.
        let value = serde_json::json!({
            "address": t.id.address(), "name": t.name, "state": "live", "keep": t.keep,
            "cwd": t.launch_cwd,
            "status": t.agent.as_ref().map(|a| serde_json::json!({"app": a.kind})),
            "foreground": t.foreground.as_ref().map(|p| serde_json::json!({
                "argv":p.argv, "name":p.name, "pid":p.pid, "cwd":t.cwd
            }))
        });
        record_scan(&serde_json::json!({"terminals":[value]}));
    }
}

/// `vega uac claim` shares automatic recording with every verified caller.
pub fn record_own(pane: &str) -> Option<String> {
    if !crate::mux::current().ok()?.caps().shell_recovery {
        return None;
    }
    let crate::Terminal::Hc(id) = crate::own_terminal().ok()?;
    if id != pane {
        return None;
    }
    let t = crate::hc::hc_local(&["get", &id]).ok()?;
    let kind = live_kind(&t)?;
    if kind == "pi" {
        let cwd = t["foreground"]["cwd"]
            .as_str()
            .or(t["cwd"].as_str())
            .unwrap_or("");
        let _ = record_verified(&t, pi_session_current(cwd));
    }
    let r = crate::state::spawn_of_on(None, &id, t["name"].as_str().unwrap_or(""), kind)?;
    Some(format!(
        "resume: recorded ({kind}, session {})",
        r.session.as_deref().unwrap_or("unknown")
    ))
}

/// This boot, as a string; `VEGA_BOOT_EPOCH` overrides it (tests).
pub fn boot_epoch() -> Option<String> {
    if let Some(e) = env::var("VEGA_BOOT_EPOCH").ok().filter(|s| !s.is_empty()) {
        return Some(e);
    }
    if let Ok(stat) = std::fs::read_to_string("/proc/stat") {
        return stat
            .lines()
            .find_map(|l| l.strip_prefix("btime "))
            .map(|s| s.trim().to_string());
    }
    let out = std::process::Command::new("sysctl")
        .args(["-n", "kern.boottime"])
        .output()
        .ok()?;
    // `{ sec = 1794216504, usec = 290222 } Mon Nov  9 10:28:24 2026`
    let text = String::from_utf8_lossy(&out.stdout);
    let sec = text.split("sec = ").nth(1)?.split(',').next()?.trim();
    (!sec.is_empty()).then(|| sec.to_string())
}

fn epoch_file() -> Option<PathBuf> {
    crate::platform::state_home().map(|d| d.join("vega/resume/epoch"))
}

/// What one recovery pass did.
#[derive(Debug, Default, PartialEq)]
pub struct Pass {
    /// Terminals typed into (auto).
    pub resumed: Vec<String>,
    /// Terminals offered in a note (offer).
    pub offered: Vec<String>,
    /// `<terminal>: <reason>` for those that failed.
    pub failed: Vec<String>,
}

/// A list can succeed before hc finishes restoring its kept terminals.
/// Old records also survive deliberate closes, so never wait indefinitely.
const RESTORE_GRACE: Duration = Duration::from_secs(120);

#[derive(Default)]
pub struct BootRecovery {
    epoch: epoch::Epoch,
    first_incomplete: Option<Instant>,
}

#[derive(Debug, PartialEq)]
pub enum BootPoll {
    AlreadyHandled,
    Restoring,
    Finished(Pass),
}

impl BootRecovery {
    /// Start the grace period on the first *successful* incomplete list.
    /// Use monotonic time even when wall time jumps during login.
    fn waiting(&mut self, now: Instant, list: &Value, records: &[SpawnRecord]) -> bool {
        let visible: std::collections::HashSet<_> = list["terminals"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|t| {
                t["state"] == "finished"
                    || (t["state"] == "live"
                        && t["foreground"]["pid"].as_u64().is_some_and(|p| p > 0))
            })
            .filter_map(|t| t["address"].as_str())
            .collect();
        let incomplete = records.iter().any(|r| {
            r.backend == "hc"
                && crate::pane::is_hc_id(&r.pane)
                && (r.session.as_ref().is_some_and(|s| !s.is_empty())
                    || (r.kind == "pi" && r.started_ms.is_some()))
                && !visible.contains(r.pane.as_str())
        });
        incomplete && now.duration_since(*self.first_incomplete.get_or_insert(now)) < RESTORE_GRACE
    }

    /// Check once without sleeping on the caller's thread. Incomplete lists
    /// produce neither input nor an epoch marker, even for a partial restore.
    pub fn poll(&mut self, mode: Mode) -> Result<BootPoll, Failure> {
        if !crate::mux::current()?.caps().shell_recovery {
            return Ok(BootPoll::AlreadyHandled);
        }
        let Some(epoch) = boot_epoch() else {
            return Ok(BootPoll::AlreadyHandled);
        };
        let file = epoch_file();
        if self.epoch.observe(epoch, mode, file.as_deref())? {
            self.first_incomplete = None;
        }
        if !self.epoch.pending() {
            return Ok(BootPoll::AlreadyHandled);
        }
        let pass = if mode == Mode::Off {
            Pass::default()
        } else {
            let list = crate::hc::terminal_list()?;
            let records = spawn_records();
            if self.waiting(Instant::now(), &list, &records) {
                return Ok(BootPoll::Restoring);
            }
            run_pass(mode, &list, &records)
        };
        self.epoch.finish(file.as_deref());
        self.first_incomplete = None;
        Ok(BootPoll::Finished(pass))
    }
}

fn run_pass(mode: Mode, list: &Value, records: &[SpawnRecord]) -> Pass {
    let mut pass = Pass::default();
    let found = candidates(list, records);
    match mode {
        Mode::Off => {}
        Mode::Auto => {
            for (r, session) in found {
                match resume_in_place(&r, &session) {
                    Ok(_) => pass.resumed.push(r.pane),
                    Err(f) => pass.failed.push(format!("{}: {}", r.pane, f.message)),
                }
            }
        }
        Mode::Offer => {
            pass.offered = found.into_iter().map(|(r, _)| r.pane).collect();
            if !pass.offered.is_empty() {
                offer(&pass.offered);
            }
        }
    }
    pass
}

/// One note for the Slayer naming the command that resumes them all.
fn offer(panes: &[String]) {
    let Some(store) = crate::notes::Store::local() else {
        return;
    };
    let cmd = format!("vega mux reopen {}", panes.join(" "));
    let note = crate::notes::Note {
        host: crate::state::post_host(),
        kind: "resume".into(),
        level: Some("action".into()),
        title: format!("{} agent(s) ready to resume", panes.len()),
        body: format!("resume them in place: {cmd}"),
        cmd: Some(cmd),
        ..Default::default()
    };
    let _ = store.add(note, crate::notes::now_ms());
}

/// Capture a verified caller's session from the typed mux contract. The legacy
/// capture policy stays centralized here while callers migrate independently.
pub fn record_terminal(t: &crate::mux::Terminal, session: Option<String>) -> Option<SpawnRecord> {
    if !crate::mux::current().ok()?.caps().shell_recovery {
        // Explicit harness hooks can supply session identity without shell recovery.
        if t.state != crate::mux::State::Live {
            return None;
        }
        let session = session.filter(|s| !s.is_empty())?;
        let kind = &t.agent.as_ref()?.kind;
        let mut record = crate::state::spawn_of_on(None, &t.id.record_address(), &t.name, kind)?;
        record.session = Some(session);
        crate::state::save_spawn(&record).ok()?;
        return Some(record);
    }
    let state = match t.state {
        crate::mux::State::Live => "live",
        crate::mux::State::Finished { .. } => "finished",
    };
    record_verified(
        &serde_json::json!({
            "address": t.id.address(), "name": t.name, "state": state, "keep": t.keep,
            "cwd": t.launch_cwd,
            "status": t.agent.as_ref().map(|a| serde_json::json!({
                "app": a.kind, "state": a.status.as_str()
            })),
            "foreground": t.foreground.as_ref().map(|p| serde_json::json!({
                "argv": p.argv, "name": p.name, "pid": p.pid, "cwd": t.cwd
            }))
        }),
        session,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn shell(address: &str, name: Option<&str>) -> Value {
        json!({"address":address,"name":name,"state":"live","keep":true,"pid":10,
            "argv":["claude","--dangerously-skip-permissions"],
            "foreground":{"argv":["-zsh"],"name":"zsh","pid":10,"cwd":"/home"},"status":null})
    }

    fn record(kind: &str, pane: &str, session: Option<&str>) -> SpawnRecord {
        SpawnRecord {
            backend: "hc".into(),
            pane: pane.into(),
            name: "fix".into(),
            kind: kind.into(),
            cwd: "/work tree".into(),
            mode: "headed".into(),
            session: session.map(String::from),
            extra: vec!["--model".into(), "m1".into()],
            ..Default::default()
        }
    }

    #[test]
    fn a_stale_record_cannot_hold_up_restored_shells_forever() {
        let now = Instant::now();
        let records = [record("codex", "t1", Some("s"))];
        let pending = json!({"terminals":[{"address":"t1","state":"live","foreground":null}]});
        let mut recovery = BootRecovery::default();
        assert!(recovery.waiting(now, &pending, &records));
        assert!(recovery.waiting(now + Duration::from_secs(119), &pending, &records));
        assert!(!recovery.waiting(now + RESTORE_GRACE, &pending, &records));
        let mut recovery = BootRecovery::default();
        assert!(!recovery.waiting(now, &pending, &[]));
        assert!(!recovery.waiting(now, &pending, &[record("codex", "peer/t2", Some("s"))]));
        assert!(!recovery.waiting(now, &pending, &[record("codex", "t2", None)]));
    }

    #[test]
    fn captured_dispatch_requires_complete_native_identity() {
        let mut t = json!({"address":"t1","name":"fix","state":"live","keep":true,
            "foreground":{"argv":["claude","--resume","explicit"],"cwd":"/work"},
            "labels":{"vega.dispatch":"d1"}});
        assert!(captured(&t, None, None, None).is_none());
        t["labels"] = json!({"vega.project":"host/repo","vega.owner":"owner","vega.bead":"a","vega.dispatch":"d1"});
        let r = captured(&t, None, None, None).unwrap();
        let context = r.steering.unwrap();
        assert_eq!(context.dispatch.as_deref(), Some("d1"));
        assert_eq!(context.bead, "a");
        assert_eq!(context.owner, "owner");
    }

    #[test]
    fn capture_requires_known_session_and_preserves_spawn_launch() {
        let mut t = json!({"address":"t1","name":"fix","state":"live","keep":true,
            "foreground":{"argv":["claude","--model","new","--resume","explicit"],"cwd":"/new"}});
        let r = captured(&t, None, Some("actor"), None).unwrap();
        assert_eq!(r.session.as_deref(), Some("explicit"));
        assert!(!r.argv.contains(&"explicit".into()));
        let old = record("claude", "t1", Some("old"));
        let refreshed =
            captured(&t, Some("current".into()), Some("new-actor"), Some(&old)).unwrap();
        let mut expected = old.clone();
        expected.session = Some("current".into());
        assert_eq!(
            serde_json::to_value(refreshed).unwrap(),
            serde_json::to_value(expected).unwrap()
        );
        t["foreground"]["argv"] = json!(["claude"]);
        assert!(captured(&t, None, None, None).is_none());
        t["keep"] = false.into();
        assert!(captured(&t, Some("s".into()), None, None).is_none());
        t["keep"] = true.into();
        t["address"] = "remote/t1".into();
        assert!(captured(&t, Some("s".into()), None, None).is_none());
        t["address"] = "t1".into();
        t["status"] = json!({"app":"claude-code"});
        t["foreground"]["argv"] = json!(["zsh"]);
        assert!(captured(&t, Some("s".into()), None, None).is_none());
    }

    #[test]
    fn resume_cli_syntax_per_kind() {
        assert_eq!(resume_args("claude", Some("u")).unwrap(), ["--resume", "u"]);
        assert_eq!(resume_args("codex", Some("u")).unwrap(), ["resume", "u"]);
        assert_eq!(resume_args("pi", Some("u")).unwrap(), ["--session", "u"]);
        assert_eq!(
            resume_args("agy", Some("u")).unwrap_err().code,
            "unsupported_kind"
        );
        assert_eq!(
            resume_args("claude", Some("")).unwrap_err().code,
            "no_session"
        );
    }

    #[test]
    fn command_lines_repeat_defaults_args_env_and_resume() {
        let mut r = record("claude", "t1", Some("s1"));
        r.env = vec!["BEADS_ACTOR=proteus/fix".into(), "BAD-KEY=x".into()];
        assert_eq!(
            command_line_with(&r, "s1", None, true).unwrap(),
            "cd '/work tree' && BEADS_ACTOR=proteus/fix claude --dangerously-skip-permissions --model m1 --resume s1"
        );
        let r = record("codex", "t1", None);
        assert_eq!(
            command_line_with(&r, "c1", None, true).unwrap(),
            "cd '/work tree' && codex --no-daemon --dangerously-bypass-approvals-and-sandbox -c check_for_update_on_startup=false --model m1 resume c1"
        );
        let mut r = record("pi", "t1", None);
        r.extra = vec![
            "--provider".into(),
            "zai".into(),
            "--model".into(),
            "glm".into(),
        ];
        assert_eq!(
            command_line_with(&r, "p1", None, true).unwrap(),
            "cd '/work tree' && pi --approve --provider zai --model glm --session p1"
        );
        // A recorded launch argv wins over defaults + extra.
        let mut r = record("codex", "t1", None);
        r.argv = vec![
            "codex".into(),
            "-c".into(),
            "shell_environment_policy.inherit=\"all\"".into(),
        ];
        assert_eq!(
            command_line_with(&r, "c1", None, true).unwrap(),
            r#"cd '/work tree' && codex -c 'shell_environment_policy.inherit="all"' resume c1"#
        );
    }

    #[test]
    fn launcher_wraps_the_resume_line_and_leaves_the_record_alone() {
        let mut r = record("claude", "t1", Some("s1"));
        r.env = vec!["BEADS_ACTOR=proteus/fix".into()];
        r.argv = vec!["claude".into(), "--x".into()];
        assert_eq!(
            command_line_with(&r, "s1", Some("/h/.local/bin/hc-toolbox-shell"), true).unwrap(),
            "cd '/work tree' && /h/.local/bin/hc-toolbox-shell env BEADS_ACTOR=proteus/fix claude --x --resume s1"
        );
        assert_eq!(
            command_line_with(&r, "s1", None, true).unwrap(),
            "cd '/work tree' && BEADS_ACTOR=proteus/fix claude --x --resume s1"
        );
        // The record keeps the harness argv: no launcher in it.
        assert_eq!(r.argv, ["claude", "--x"]);
    }

    #[test]
    fn idle_shell_only() {
        assert!(shell_idle(&shell("t1", None)));
        let mut child = shell("t1", None);
        child["foreground"]["pid"] = 11.into();
        assert!(!shell_idle(&child), "a program runs in the shell");
        let mut agent = shell("t1", None);
        agent["foreground"]["argv"] = json!(["claude"]);
        assert!(!shell_idle(&agent));
        let mut nu = shell("t1", None);
        nu["foreground"]["argv"] = json!(["/opt/bin/nu"]);
        assert!(!shell_idle(&nu), "no POSIX syntax");
        let mut app = shell("t1", None);
        app["status"] = json!({"app":"claude-code","state":"idle"});
        assert!(!shell_idle(&app));
        let mut bash = shell("t1", None);
        bash["foreground"]["argv"] = json!(["/bin/bash", "-l"]);
        assert!(shell_idle(&bash));
    }

    #[test]
    fn candidates_need_keep_record_name_and_session() {
        let list = json!({"terminals":[
            shell("t1", Some("fix")),
            shell("t2", Some("fix")),
            shell("t3", Some("other")),
            shell("vps/t4", Some("fix")),
            {"address":"t5","name":"fix","state":"live","keep":false,"pid":1,
             "foreground":{"argv":["zsh"],"pid":1}},
        ]});
        let records = vec![
            record("claude", "t1", Some("s1")),
            record("codex", "t2", None),
            record("claude", "t3", Some("s3")),
            record("claude", "vps/t4", Some("s4")),
            record("claude", "t5", Some("s5")),
        ];
        let found = candidates(&list, &records);
        assert_eq!(found.len(), 1);
        assert_eq!(
            (found[0].0.pane.as_str(), found[0].1.as_str()),
            ("t1", "s1")
        );
        let mut herdr = record("claude", "t1", Some("s1"));
        herdr.backend = "herdr".into();
        assert!(candidates(&list, &[herdr]).is_empty());
    }

    #[test]
    fn passthrough_keeps_model_choices_only() {
        let argv: Vec<String> = [
            "claude",
            "--dangerously-skip-permissions",
            "--model",
            "opus",
            "--resume",
            "old",
            "--permission-mode=bypassPermissions",
            "a task",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        assert_eq!(
            passthrough(&argv),
            ["--model", "opus", "--permission-mode=bypassPermissions"]
        );
        let pi: Vec<String> = [
            "pi",
            "--provider",
            "zai",
            "--model",
            "glm-5.3",
            "--session",
            "x",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        assert_eq!(
            passthrough(&pi),
            ["--provider", "zai", "--model", "glm-5.3"]
        );
    }

    #[test]
    fn mode_defaults_to_auto() {
        assert_eq!(parse_mode(""), Mode::Auto);
        assert_eq!(parse_mode("mode = \"offer\""), Mode::Offer);
        assert_eq!(parse_mode("mode = \"off\""), Mode::Off);
        assert_eq!(parse_mode("mode = \"bogus\""), Mode::Auto);
        assert_eq!(parse_mode("not toml ="), Mode::Auto);
    }

    #[test]
    fn pi_sessions_pick_the_spawns_own_file() {
        if env::var_os("VEGA_RESUME_PI_TEST").is_none() {
            let home = tempfile::tempdir().unwrap();
            let out = std::process::Command::new(env::current_exe().unwrap())
                .args([
                    "--exact",
                    "resume::tests::pi_sessions_pick_the_spawns_own_file",
                ])
                .env("VEGA_RESUME_PI_TEST", "1")
                .env(
                    if cfg!(windows) { "USERPROFILE" } else { "HOME" },
                    home.path(),
                )
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stdout)
            );
            return;
        }
        let cwd = "/Users/x/src/game";
        let dir = pi_dir(cwd).unwrap();
        assert!(dir.ends_with(".pi/agent/sessions/--Users-x-src-game--"));
        std::fs::create_dir_all(&dir).unwrap();
        let write = |name: &str, id: &str, ts: &str, cwd: &str| {
            std::fs::write(
                dir.join(name),
                format!(
                    "{}\n",
                    json!({"type":"session","version":3,"id":id,"timestamp":ts,"cwd":cwd})
                ),
            )
            .unwrap();
            std::thread::sleep(std::time::Duration::from_millis(20));
        };
        write("a.jsonl", "old", "2026-11-12T07:00:00.000Z", cwd);
        write("b.jsonl", "own", "2026-11-12T08:00:01.000Z", cwd);
        write("c.jsonl", "sim", "2026-11-12T08:05:00.000Z", cwd);
        write("d.jsonl", "elsewhere", "2026-11-12T08:00:00.500Z", "/other");
        let start = crate::capacity::parse_rfc3339("2026-11-12T08:00:00Z").unwrap() as u64 * 1000;
        assert_eq!(pi_session_since(cwd, start).as_deref(), Some("own"));
        assert_eq!(pi_session_current(cwd).as_deref(), Some("sim"));
        let mut r = record("pi", "t1", None);
        r.cwd = cwd.into();
        r.started_ms = Some(start);
        assert_eq!(session_of(&r).as_deref(), Some("own"));
    }
}
