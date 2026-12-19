//! Opt-in CLI routing. `api.toml` follows the per-service config file convention.
use super::Place;
use crate::{mux::TerminalId, Failure};
use serde_json::{json, Value};

/// `api.ui`: `$XDG_CONFIG_HOME/vega/api.toml`, `ui = true`. Off by default.
pub fn enabled() -> bool {
    let Some(root) = crate::platform::config_home() else {
        return false;
    };
    let Ok(text) = std::fs::read_to_string(root.join("vega/api.toml")) else {
        return false;
    };
    match text.parse::<toml_edit::DocumentMut>() {
        Ok(doc) => doc.get("ui").and_then(|v| v.as_bool()).unwrap_or(false),
        Err(e) => {
            eprintln!("warning: invalid vega/api.toml: {e}; using in-process UI");
            false
        }
    }
}

pub struct Session {
    #[cfg(unix)]
    client: vega_api::Client,
}

/// With the switch off this never connects or detects an app.
pub fn connect() -> Option<Session> {
    if !enabled() {
        return None;
    }
    #[cfg(unix)]
    {
        match vega_api::endpoint().and_then(|path| vega_api::Client::connect(&path)) {
            Ok(client) => Some(Session { client }),
            Err(e) => {
                eprintln!("warning: vegad UI API unavailable ({e}); using in-process UI");
                None
            }
        }
    }
    #[cfg(not(unix))]
    {
        eprintln!("warning: vegad UI API unavailable on this platform; using in-process UI");
        None
    }
}

impl Session {
    fn call(&mut self, method: &str, params: Value) -> Result<Value, Failure> {
        #[cfg(unix)]
        {
            self.client.call(method, params).map_err(|e| {
                if let Some(api) = e
                    .get_ref()
                    .and_then(|e| e.downcast_ref::<vega_api::ApiError>())
                {
                    Failure::new(&api.code, &api.message, &api.hint)
                } else {
                    Failure::new(
                        "api_unavailable",
                        e.to_string(),
                        "check vegad; set api.ui to false to use the in-process UI",
                    )
                }
            })
        }
        #[cfg(not(unix))]
        {
            let _ = (method, params);
            Err(Failure::new(
                "unsupported",
                "no vegad transport",
                "set api.ui to false",
            ))
        }
    }

    /// Placement is best effort. The mux terminal already exists.
    pub fn place(&mut self, id: &TerminalId, place: &Place, caller: Option<&TerminalId>) {
        let hint = match place {
            Place::Tab => json!({"kind":"tab"}),
            Place::NewSpace { name } => json!({"kind":"space", "name": name}),
            Place::Background => json!({"kind":"background"}),
        };
        let mut hint = hint;
        hint["parent"] = caller.map(TerminalId::record_address).into();
        if let Err(f) = self.call(
            "ui.place",
            json!({"terminal":id.record_address(), "hint":hint}),
        ) {
            // A lost reply can follow a completed mutation. Do not replay it
            // against another UI and accidentally create a second space.
            eprintln!(
                "warning: terminal {} placement was not confirmed ({}: {})",
                id.record_address(),
                f.code,
                f.message
            );
        }
    }
}

/// Ask only the owner's native app. The generic UI chosen by recency can
/// be on a different host and has no access to the owner's selected space.
pub fn owner_tab(id: &TerminalId) -> Result<(), Failure> {
    if let Some(mut session) = connect() {
        // Older servers treat unknown placement hints as ordinary tabs.
        // A separate method lets them refuse without moving the terminal.
        session.call("ui.owner_tab", json!({"terminal":id.record_address()}))?;
    } else {
        super::herdr_app::within(std::time::Duration::from_secs(3), || {
            super::herdr_app::owner_tab(id)
        })?;
    }
    Ok(())
}

pub fn focus(id: &TerminalId) -> Result<(), Failure> {
    if let Some(mut session) = connect() {
        match session.call("ui.focus", json!({"terminal": id.record_address()})) {
            Ok(_) => return Ok(()),
            Err(f) if f.code == "api_unavailable" => {
                eprintln!(
                    "warning: vegad UI API unavailable ({}); using in-process UI",
                    f.message
                );
            }
            Err(f) => return Err(f),
        }
    }
    super::detect(id.machine.as_deref()).focus(id)
}

/// Toasts always use the registry, independent of `api.ui`. No in-process UI can show one.
pub fn toast(title: &str, body: &str) -> Result<(), Failure> {
    #[cfg(unix)]
    {
        toast_at(
            &vega_api::endpoint().map_err(toast_unavailable)?,
            title,
            body,
        )
    }
    #[cfg(not(unix))]
    {
        let _ = (title, body);
        Err(Failure::new(
            "ui_unavailable",
            "no vegad transport",
            "use another notification channel",
        ))
    }
}

/// The full toast operation, including hello, has a five-second budget.
#[cfg(unix)]
pub fn toast_at(path: &std::path::Path, title: &str, body: &str) -> Result<(), Failure> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let mut client = vega_api::Client::connect_until(path, deadline).map_err(toast_unavailable)?;
    client
        .call("ui.toast", json!({"title":title,"body":body}))
        .map_err(toast_unavailable)?;
    Ok(())
}

#[cfg(unix)]
fn toast_unavailable(error: std::io::Error) -> Failure {
    Failure::new(
        "ui_unavailable",
        error.to_string(),
        "check vegad and registered toast UIs; use another channel",
    )
}
