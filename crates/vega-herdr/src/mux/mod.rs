//! Backend-independent terminal operations. See `docs/design/mux-decoupling.md`.

use crate::Failure;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fmt, time::Duration};

#[cfg(all(unix, feature = "attachment"))]
pub mod attachment;
pub mod declaration;
pub mod hc;
pub mod inventory;
pub mod live;
pub mod rex;
pub mod statusline;
pub use live::{live, Live};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Backend {
    Hc,
    Rex,
}

impl fmt::Display for Backend {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Hc => "hc",
            Self::Rex => "rex",
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct TerminalId {
    pub backend: Backend,
    pub machine: Option<String>,
    pub id: String,
}

impl TerminalId {
    /// Strict address parsing; names are looked up with `Mux::resolve`.
    pub fn parse(address: &str) -> Option<Self> {
        if let Some(address) = address.strip_prefix("rex:") {
            let (machine, id) = match address.split_once('/') {
                Some((machine, id)) if valid_machine(machine) => (Some(machine.to_owned()), id),
                Some(_) => return None,
                None => (None, address),
            };
            let uuid = id.strip_prefix("block:")?;
            // Rex returns a full UUID. A suffix is a lookup query, never identity.
            if uuid.len() != 36
                || !uuid.bytes().enumerate().all(|(i, b)| {
                    if matches!(i, 8 | 13 | 18 | 23) {
                        b == b'-'
                    } else {
                        b.is_ascii_hexdigit()
                    }
                })
            {
                return None;
            }
            return Some(Self {
                backend: Backend::Rex,
                machine,
                id: id.into(),
            });
        }
        if !crate::pane::is_address(address) {
            return None;
        }
        let address = crate::pane::parse(address)?;
        Some(Self {
            backend: Backend::Hc,
            machine: address.machine,
            id: address.pane,
        })
    }

    /// CLI targets keep hc's prose parsing; stored/wire identities use strict `parse`.
    pub fn parse_target(target: &str) -> Option<Self> {
        Self::parse(target).or_else(|| {
            let pane = crate::pane::parse(target)?;
            Some(Self {
                backend: Backend::Hc,
                machine: pane.machine,
                id: pane.pane,
            })
        })
    }

    /// Fill the owner at a host boundary. Never reinterpret an already qualified ID.
    pub fn on_owner(&self, machine: &str) -> Self {
        let mut id = self.clone();
        id.machine.get_or_insert_with(|| machine.to_owned());
        id
    }

    /// Owner-local lookups keep reading old bare hc records.
    pub fn local_on(&self, machine: &str) -> Self {
        let mut id = self.clone();
        if id.machine.as_deref() == Some(machine) {
            id.machine = None;
        }
        id
    }

    /// Apply a command's destination without losing an explicit host assertion.
    pub fn with_machine(&self, machine: Option<&str>) -> Result<Self, Failure> {
        if machine.is_some_and(|machine| !valid_machine(machine)) {
            return Err(Failure::new(
                "usage",
                "invalid machine name",
                "use the owner's registry machine name",
            ));
        }
        if self
            .machine
            .as_deref()
            .zip(machine)
            .is_some_and(|(a, b)| a != b)
        {
            return Err(Failure::new(
                "usage",
                "target and --machine name different machines",
                "use one machine for the target",
            ));
        }
        let mut id = self.clone();
        if id.machine.is_none() {
            id.machine = machine.map(str::to_owned);
        }
        Ok(id)
    }

    /// Address within this backend, including its machine when remote.
    pub fn address(&self) -> String {
        match &self.machine {
            Some(m) => format!("{m}/{}", self.id),
            None => self.id.clone(),
        }
    }

    /// Legacy hc policy records keep their spelling. New backends retain their prefix.
    pub fn record_address(&self) -> String {
        match self.backend {
            Backend::Hc => self.address(),
            Backend::Rex => self.to_string(),
        }
    }

    /// Stable, single-component storage key; existing hc keys remain valid.
    pub fn storage_token(&self) -> String {
        format!(
            "{}-{}",
            self.backend,
            crate::project::encode_component(&self.address())
        )
    }
}

fn valid_machine(machine: &str) -> bool {
    !machine.is_empty()
        && machine != "."
        && machine != ".."
        && machine
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}

impl fmt::Display for TerminalId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.backend, self.address())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum State {
    Live,
    Finished { exit_code: Option<i32> },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Idle,
    Working,
    Done,
    Blocked,
    Error,
    Unknown,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Working => "working",
            Self::Done => "done",
            Self::Blocked => "blocked",
            Self::Error => "error",
            Self::Unknown => "unknown",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Agent {
    pub kind: String,
    pub status: Status,
    pub turn: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Program {
    pub name: String,
    pub pid: Option<u32>,
    pub argv: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Terminal {
    pub id: TerminalId,
    pub name: String,
    pub state: State,
    pub agent: Option<Agent>,
    pub argv: Vec<String>,
    pub cwd: String,
    pub launch_cwd: String,
    pub pids: Vec<u32>,
    pub parent: Option<TerminalId>,
    pub meta: BTreeMap<String, String>,
    pub title: String,
    #[serde(default)]
    pub template: Option<String>,
    #[serde(default)]
    pub status_ms: Option<u64>,
    pub pid: Option<u32>,
    pub foreground: Option<Program>,
    pub first_message_sent: Option<bool>,
    #[serde(default)]
    pub keep: bool,
}

impl Terminal {
    pub fn launch_shell(&self) -> bool {
        self.pid.is_some() && self.pid == self.foreground.as_ref().and_then(|p| p.pid)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Machine {
    /// Permanent hc identity, only for a saved default session. Internal
    /// launch evidence, deliberately absent from the inventory contract.
    #[serde(skip)]
    pub default_core_id: Option<String>,
    pub name: String,
    pub target: String,
    pub host: String,
    pub via: bool,
    pub state: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Spawn {
    #[cfg(unix)]
    pub builder_route: Option<crate::builder::Route>,
    pub argv: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub cwd: Option<String>,
    pub name: Option<String>,
    pub machine: Option<String>,
    pub meta: BTreeMap<String, String>,
    /// None means no native parent; callers choose their verified parent explicitly.
    pub parent: Option<TerminalId>,
    pub outlive_parent: bool,
    pub wait: bool,
    pub keep: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Guard {
    None,
    IfIdle,
    Force,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sent {
    /// None means the backend did not report whether submission started a turn.
    pub started: Option<bool>,
    pub turn: u64,
    pub status: Option<Status>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lines {
    Visible,
    Last(u32),
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Until {
    Exit,
    Status(Status),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Exec {
    pub argv: Vec<String>,
    pub stdin: Option<Vec<u8>>,
    pub timeout: Duration,
}

impl Default for Exec {
    fn default() -> Self {
        Self {
            argv: vec![],
            stdin: None,
            timeout: Duration::from_secs(60),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecOutput {
    pub code: Option<i32>,
    pub signal: Option<i32>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub elapsed: Duration,
    pub truncated: bool,
    pub timed_out: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusCapability {
    Native,
    Reported,
    Unavailable,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Caps {
    pub native_meta: bool,
    pub native_parent: bool,
    pub child_bound_to_parent: bool,
    pub status: StatusCapability,
    pub atomic_idle_send: bool,
    pub merged_inventory: bool,
    pub first_turn_wait: bool,
    pub shell_recovery: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    Snapshot(Vec<Terminal>),
    Created(Terminal),
    Changed(Terminal),
    Finished(Terminal),
    Removed(TerminalId),
    Missed,
    Heartbeat,
}

pub trait Events {
    /// Block for at most timeout. None means no event before the deadline.
    /// A closed or invalid stream is a Failure; drop closes the subscription.
    fn next(&mut self, timeout: Duration) -> Result<Option<Event>, Failure>;
}

pub trait Mux {
    fn backend(&self) -> Backend;
    #[cfg(all(unix, feature = "attachment"))]
    fn attach(
        &self,
        _view: attachment::View,
    ) -> attachment::Pending<'static, Box<dyn attachment::Channel>> {
        Box::pin(async {
            Err(Failure::new(
                "mux_unsupported",
                "terminal attachment is not available on this mux",
                "use a supported local terminal",
            ))
        })
    }
    fn caps(&self) -> Caps;
    fn own(&self) -> Result<Option<TerminalId>, Failure>;
    /// Identity-sensitive commands may search a local process tree when
    /// the agent's tool shell lost its terminal ID.
    fn agent_caller(&self) -> Result<Option<TerminalId>, Failure> {
        self.own()
    }
    fn machines(&self) -> Result<Vec<Machine>, Failure>;
    fn list(&self) -> Result<Vec<Terminal>, Failure>;
    /// A bounded inventory read for health probes.
    fn list_within(&self, _timeout: Duration) -> Result<Vec<Terminal>, Failure> {
        self.list()
    }
    /// Cleanup callers must not silently omit an unrecognized live row.
    /// Known retired backend records may still be discarded by the adapter.
    fn list_for_cleanup(&self) -> Result<Vec<Terminal>, Failure> {
        self.list()
    }
    fn get(&self, id: &TerminalId) -> Result<Terminal, Failure>;
    /// A bounded liveness read; adapters with transport deadlines override this.
    fn get_within(&self, id: &TerminalId, _timeout: Duration) -> Result<Terminal, Failure> {
        self.get(id)
    }
    fn resolve(&self, name_or_id: &str, machine: Option<&str>) -> Result<Terminal, Failure>;
    fn spawn(&self, spec: &Spawn) -> Result<Terminal, Failure>;
    fn send(&self, id: &TerminalId, text: &str, guard: Guard) -> Result<Sent, Failure>;
    fn keys(&self, id: &TerminalId, keys: &[&str]) -> Result<(), Failure>;
    fn read(&self, id: &TerminalId, lines: Lines) -> Result<String, Failure>;
    fn wait(&self, id: &TerminalId, until: Until, timeout: Duration) -> Result<Terminal, Failure>;
    fn kill(&self, id: &TerminalId) -> Result<(), Failure>;
    fn remove(&self, id: &TerminalId) -> Result<(), Failure>;
    fn set_meta(&self, id: &TerminalId, changes: &[(&str, Option<&str>)]) -> Result<(), Failure>;
    /// Bounded metadata write for an adapter with a single placement deadline.
    fn set_meta_within(
        &self,
        id: &TerminalId,
        changes: &[(&str, Option<&str>)],
        _timeout: Duration,
    ) -> Result<(), Failure> {
        self.set_meta(id, changes)
    }
    fn events(&self) -> Result<Box<dyn Events>, Failure>;
    fn exec(&self, machine: Option<&str>, cmd: &Exec) -> Result<ExecOutput, Failure>;
}

/// The single selection seam. Callers never choose an adapter by mux kind.
pub fn current() -> Result<&'static dyn Mux, Failure> {
    let declaration = declaration::load()?;
    match declaration.backend {
        Backend::Hc => Ok(&hc::Hc),
        Backend::Rex => Ok(&rex::Rex),
    }
}
