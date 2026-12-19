//! Connection-owned UI registrations. All forwarding runs off the relay loops.
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};
use tokio::sync::{mpsc, oneshot, Semaphore};
use vega_api::ApiError;

pub const WAIT: Duration = Duration::from_secs(4);
pub type Result = std::result::Result<Value, ApiError>;

pub fn unavailable() -> ApiError {
    ApiError {
        code: "ui_unavailable".into(),
        message: "no registered UI completed the request".into(),
        hint: "connect a UI with the required capability".into(),
    }
}
pub fn invalid(message: &str) -> ApiError {
    ApiError {
        code: "invalid_params".into(),
        message: message.into(),
        hint: "see `vega api --help` for the UI protocol".into(),
    }
}

#[derive(Deserialize)]
pub struct Registration {
    kind: String,
    host: String,
    can: Vec<String>,
}

struct Ui {
    _kind: String,
    _host: String,
    can: Vec<String>,
    human: u64,
    sequence: u64,
    placed: Option<Value>,
    sender: mpsc::Sender<Command>,
}

pub struct Command {
    pub method: String,
    pub params: Value,
    pub reply: oneshot::Sender<Result>,
}

pub struct Registry {
    uis: Mutex<BTreeMap<u64, Ui>>,
    adapter: bool,
    next_registration: AtomicU64,
    adapter_slot: Arc<Semaphore>,
    toasts: Arc<crate::ui_adapter::toasts::Projection>,
    human: Arc<crate::human::Input>,
}
impl Registry {
    pub fn new(adapter: bool, model: crate::read_model::Shared, root: std::path::PathBuf) -> Self {
        Self {
            uis: Mutex::new(BTreeMap::new()),
            adapter,
            next_registration: AtomicU64::new(1),
            adapter_slot: Arc::new(Semaphore::new(1)),
            human: Arc::new(crate::human::Input::new(root.clone())),
            toasts: Arc::new(crate::ui_adapter::toasts::Projection::new(root, model)),
        }
    }

    pub fn register(&self, id: u64, params: Value, sender: mpsc::Sender<Command>) -> Result {
        let registration: Registration = serde_json::from_value(params)
            .map_err(|_| invalid("expected kind, host and can array"))?;
        if registration.kind.trim().is_empty()
            || registration.host.trim().is_empty()
            || registration
                .can
                .iter()
                .any(|c| !matches!(c.as_str(), "focus" | "place" | "toast"))
        {
            return Err(invalid(
                "kind and host must be nonempty; can contains toast, focus or place",
            ));
        }
        self.uis.lock().unwrap().insert(
            id,
            Ui {
                _kind: registration.kind,
                _host: registration.host,
                can: registration.can,
                human: 0,
                sequence: self.next_registration.fetch_add(1, Ordering::Relaxed),
                placed: None,
                sender,
            },
        );
        Ok(json!({"ui":id,"sub":2}))
    }

    fn has_ui(&self) -> bool {
        self.uis
            .lock()
            .unwrap()
            .values()
            .any(|ui| !ui.sender.is_closed())
    }

    pub fn sample_desktop(&self) -> std::result::Result<(), ApiError> {
        self.human.sample(self.has_ui())
    }

    pub fn remove(&self, id: u64) {
        self.uis.lock().unwrap().remove(&id);
    }

    pub fn toast_ack(&self, params: &Value) -> Result {
        self.toasts.ack(params)
    }

    pub async fn event(&self, id: u64, params: &Value) -> Result {
        if params["event"] == "human" {
            let at = params["at"]
                .as_u64()
                .filter(|at| u128::from(*at) <= crate::now_ms().saturating_add(5000))
                .ok_or_else(|| invalid("human requires at as Unix milliseconds, at most 5 s in the future"))?;
            let human = self.human.clone();
            tokio::task::spawn_blocking(move || human.record(at))
                .await
                .map_err(|_| unavailable())??;
            // A one-shot caller reports host input without claiming a UI's
            // identity or capabilities. Registered UIs also update selection.
            if let Some(ui) = self.uis.lock().unwrap().get_mut(&id) {
                ui.human = ui.human.max(at);
            }
            return Ok(json!({"ok":true}));
        }
        let mut uis = self.uis.lock().unwrap();
        let ui = uis
            .get_mut(&id)
            .ok_or_else(|| invalid("ui.register is required on this connection"))?;
        match params["event"].as_str() {
            Some("placed") => {
                if params["terminal"]
                    .as_str()
                    .and_then(vega_herdr::mux::TerminalId::parse)
                    .is_none()
                    || params.get("where").is_none()
                {
                    return Err(invalid("placed requires terminal and where"));
                }
                ui.placed = Some(params.clone());
            }
            Some("done") => (),
            _ => return Err(invalid("event must be human, placed or done")),
        }
        Ok(json!({"ok":true}))
    }

    pub async fn route(&self, method: String, params: Value) -> Result {
        let capability = method.strip_prefix("ui.").unwrap_or("");
        if capability != "toast" {
            if params["terminal"]
                .as_str()
                .and_then(vega_herdr::mux::TerminalId::parse)
                .is_none()
            {
                return Err(invalid("terminal must be a mux address"));
            }
            if capability == "place" && !params["hint"].is_object() {
                return Err(invalid("place requires a hint object"));
            }
        }
        // An owner_tab asks for the native app on the terminal's machine.
        // Generic placement by UI recency could open it on another desktop.
        let owner_tab = method == "ui.owner_tab";
        let mut targets: Vec<_> = self
            .uis
            .lock()
            .unwrap()
            .values()
            .filter(|ui| !owner_tab && ui.can.iter().any(|c| c == capability))
            .map(|ui| (ui.human, ui.sequence, ui.sender.clone()))
            .collect();
        targets.sort_by_key(|(human, id, _)| (*human, *id));
        if capability != "toast" {
            targets = targets.into_iter().rev().take(1).collect();
        }
        if targets.is_empty() && capability != "toast" {
            if self.adapter {
                let slot = self
                    .adapter_slot
                    .clone()
                    .try_acquire_owned()
                    .map_err(|_| unavailable())?;
                return tokio::time::timeout(
                    WAIT,
                    tokio::task::spawn_blocking(move || {
                        let _slot = slot;
                        crate::ui_adapter::request(&method, &params)
                    }),
                )
                .await
                .ok()
                .and_then(|r| r.ok())
                .unwrap_or_else(|| Err(unavailable()));
            }
            return Err(unavailable());
        }
        let forwarding = futures_util::future::join_all(targets.into_iter().map(|(_, _, sender)| {
            let method = method.clone();
            let params = params.clone();
            async move {
                let (reply, result) = oneshot::channel();
                sender
                    .try_send(Command {
                        method,
                        params,
                        reply,
                    })
                    .map_err(|_| unavailable())?;
                tokio::time::timeout(WAIT, result)
                    .await
                    .ok()
                    .and_then(|r| r.ok())
                    .unwrap_or_else(|| Err(unavailable()))
            }
        }));
        // The projection participates in toast fanout, even with socket UIs.
        // One deadline covers both; an absent reader adds no wait or file I/O.
        let projection = async {
            if self.adapter && capability == "toast" {
                tokio::time::timeout(WAIT, self.toasts.clone().deliver(params.clone())).await
                    .unwrap_or_else(|_| Err(unavailable()))
            } else { Err(unavailable()) }
        };
        let (replies, projected) = tokio::join!(forwarding, projection);
        if capability != "toast" {
            return replies
                .into_iter()
                .next()
                .unwrap_or_else(|| Err(unavailable()));
        }
        // Toast fanout is best effort; one working UI is sufficient.
        replies
            .into_iter()
            .find(|r| r.is_ok())
            .or_else(|| projected.is_ok().then_some(projected))
            .unwrap_or_else(|| Err(unavailable()))
    }
}

/// Removes the registration even if the connection task is aborted.
pub struct Connection {
    pub id: u64,
    pub registry: Arc<Registry>,
}
impl Drop for Connection {
    fn drop(&mut self) {
        self.registry.remove(self.id);
    }
}

#[cfg(test)]
#[test]
fn desktop_presence_follows_registration_without_a_read_model_lease() {
    let dir = tempfile::tempdir().unwrap();
    let registry = Registry::new(false, Default::default(), dir.path().into());
    let params = json!({"kind":"fixture","host":"test","can":[]});
    assert!(!registry.has_ui());
    let (sender, receiver) = mpsc::channel(1);
    registry.register(1, params.clone(), sender.clone()).unwrap();
    assert!(registry.has_ui());
    registry.register(1, params.clone(), sender.clone()).unwrap();
    registry.remove(1);
    assert!(!registry.has_ui());
    registry.register(2, params, sender).unwrap();
    assert!(registry.has_ui());
    drop(receiver);
    assert!(!registry.has_ui());
}
