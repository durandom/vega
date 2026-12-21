//! JSON-lines contract and bounded client for the local vegad endpoint.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::PathBuf;

pub const SCHEMA: u32 = 1;
pub const MAX_LINE: usize = 1024 * 1024;
pub const METHODS: &[&str] = &[
    "hello",
    "health",
    "health.watch",
    "delivery.probe",
    "inventory.get",
    "inventory.watch",
    "attention.get",
    "attention.watch",
    "machines.get",
    "machines.watch",
    "project.overview",
    "steering.get",
    "steering.preview",
    "steering.apply",
    "steering.dispatch",
    "steering.ack",
    "steering.guard",
    "steering.stop",
    "steering.reset",
    "notes.list",
    "notes.read",
    "notes.clear",
    "notes.watch",
    "terminal.attach",
    "terminal.input",
    "terminal.resize",
    "terminal.detach",
    "ui.want",
    "ui.register",
    "ui.event",
    "ui.toast",
    "ui.toast.ack",
    "ui.focus",
    "ui.place",
    "ui.owner_tab",
];

pub fn endpoint() -> std::io::Result<PathBuf> {
    endpoint_from(
        std::env::var_os("XDG_RUNTIME_DIR"),
        std::env::var_os("XDG_STATE_HOME"),
        std::env::var_os("HOME"),
    )
}

fn endpoint_from(
    runtime: Option<std::ffi::OsString>,
    state: Option<std::ffi::OsString>,
    home: Option<std::ffi::OsString>,
) -> std::io::Result<PathBuf> {
    let nonempty =
        |value: Option<std::ffi::OsString>| value.filter(|v| !v.is_empty()).map(PathBuf::from);
    let root = nonempty(runtime)
        .or_else(|| nonempty(state))
        .or_else(|| nonempty(home).map(|p| p.join(".local/state")))
        .ok_or_else(|| std::io::Error::other("set HOME or XDG_STATE_HOME"))?;
    Ok(root.join("vega/vegad.sock"))
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Request {
    pub id: Value,
    pub method: String,
    #[serde(default = "empty_params")]
    pub params: Value,
}
fn empty_params() -> Value {
    serde_json::json!({})
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ApiError {
    pub code: String,
    pub message: String,
    pub hint: String,
}
impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}; {}", self.code, self.message, self.hint)
    }
}
impl std::error::Error for ApiError {}

#[derive(Debug, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Reply {
    Success { id: Value, result: Value },
    Error { id: Value, error: ApiError },
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Event {
    pub event: String,
    pub sub: u64,
    pub data: Value,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Hello {
    pub version: String,
    pub schema: u32,
    pub methods: Vec<String>,
    /// Canonical post host of this vegad. Absent on older schema-1 servers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Health {
    pub version: String,
    pub uptime_ms: u64,
    pub broker: String,
    pub mux: String,
    pub inventory_age_ms: Option<u64>,
    pub last_loop_at_ms: Option<u64>,
    pub last_loop_ms: Option<u64>,
}

#[cfg(unix)]
mod client;
#[cfg(unix)]
pub use client::Client;
#[cfg(unix)]
pub mod terminal;

/// UAC-authored text. Scan freshness is deliberately outside this document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectCardV1 {
    pub schema: u32,
    pub eli5: String,
    pub tldr: String,
    pub evidence: String,
    pub next_decision: String,
    pub editor: String,
    pub edited_at: String,
}

impl ProjectCardV1 {
    /// Parse `metadata.vega_card`. bd stores metadata values as JSON strings;
    /// an inline object is accepted too. Only schema 1 is valid.
    pub fn from_metadata(value: &Value) -> Option<Self> {
        let card: Self = match value.as_str() {
            Some(text) => serde_json::from_str(text).ok()?,
            None => serde_json::from_value(value.clone()).ok()?,
        };
        (card.schema == 1).then_some(card)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_card_reads_bd_string_and_inline_object() {
        let card = serde_json::json!({"schema":1,"eli5":"e","tldr":"t","evidence":"v",
            "next_decision":"n","editor":"ganymede/t1","edited_at":"2026-12-21T00:00:00Z"});
        let stored = Value::String(card.to_string());
        let parsed = ProjectCardV1::from_metadata(&stored).unwrap();
        assert_eq!(Some(parsed), ProjectCardV1::from_metadata(&card));
        let mut old = card.clone();
        old["schema"] = 2.into();
        assert_eq!(ProjectCardV1::from_metadata(&old), None);
        assert_eq!(
            ProjectCardV1::from_metadata(&Value::String("{".into())),
            None
        );
        assert_eq!(ProjectCardV1::from_metadata(&Value::Null), None);
    }

    #[test]
    fn hello_accepts_old_and_additive_identity_fields() {
        let old: Hello = serde_json::from_value(
            serde_json::json!({"version":"old","schema":1,"methods":["health"]}),
        )
        .unwrap();
        assert!(old.host.is_none());
        let new: Hello = serde_json::from_value(serde_json::json!({"version":"new","schema":1,"methods":METHODS,"host":"fixture","future":true})).unwrap();
        assert_eq!(new.host.as_deref(), Some("fixture"));
    }

    #[test]
    fn endpoint_prefers_runtime_then_state_then_home_and_ignores_empty_vars() {
        let root = tempfile::tempdir().unwrap();
        let runtime = root.path().join("run");
        let state = root.path().join("state");
        let home = root.path().join("home");
        assert_eq!(
            endpoint_from(
                Some(runtime.clone().into()),
                Some(state.clone().into()),
                Some(home.clone().into())
            )
            .unwrap(),
            runtime.join("vega/vegad.sock")
        );
        assert_eq!(
            endpoint_from(
                Some("".into()),
                Some(state.clone().into()),
                Some(home.clone().into())
            )
            .unwrap(),
            state.join("vega/vegad.sock")
        );
        assert_eq!(
            endpoint_from(None, Some("".into()), Some(home.clone().into())).unwrap(),
            home.join(".local/state/vega/vegad.sock")
        );
        assert!(endpoint_from(None, None, None).is_err());
    }
}
