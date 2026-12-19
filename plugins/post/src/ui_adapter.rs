//! herdr-app layout adapter: shared spaces supply local project hints.
//! This enriches the existing inventory regardless of UI detection/startup state.
use serde_json::Value;
use std::time::Duration;

pub fn enrich(agents: &mut [Value]) {
    let timeout = if cfg!(all(unix, not(feature = "client-only"))) {
        Duration::from_secs(2)
    } else {
        Duration::from_secs(5)
    };
    if let Ok(doc) = vega_herdr::ui::herdr_app::document(timeout) {
        vega_herdr::ui::herdr_app::apply_spaces(agents, &doc);
    }
}

#[cfg(all(unix, not(feature = "client-only")))]
#[path = "ui_toasts.rs"]
pub mod toasts;

/// Focus and place detect reachability afresh. Toasts use the leased projection
/// reader and require its acknowledgement instead of calling the app CLI.
#[cfg(all(unix, not(feature = "client-only")))]
pub fn request(method: &str, params: &Value) -> Result<Value, vega_api::ApiError> {
    vega_herdr::ui::herdr_app::within(Duration::from_secs(3), || request_inner(method, params))
}

#[cfg(all(unix, not(feature = "client-only")))]
fn request_inner(method: &str, params: &Value) -> Result<Value, vega_api::ApiError> {
    use vega_herdr::{
        mux::{self, TerminalId},
        ui::{self, UiKind},
    };
    let id = params["terminal"]
        .as_str()
        .and_then(TerminalId::parse)
        .ok_or_else(|| crate::ui_registry::invalid("terminal must be a mux address"))?;
    let api_error = |f: vega_herdr::Failure| vega_api::ApiError {
        code: if f.is_unavailable() {
            "ui_unavailable".into()
        } else {
            f.code
        },
        message: f.message,
        hint: f.hint,
    };
    if method == "ui.owner_tab" {
        return ui::herdr_app::owner_tab(&id).map_err(api_error);
    }
    let ui = ui::detect(id.machine.as_deref());
    // An inherited caller space is useful on the old CLI path, but does not
    // make an offline app a registered UI.
    if ui.kind() != UiKind::HerdrApp || id.machine.is_none() && !ui::herdr_app::reachable() {
        return Err(crate::ui_registry::unavailable());
    }
    let run = || -> Result<Value, vega_herdr::Failure> {
        if method == "ui.focus" {
            ui.focus(&id)?;
            return Ok(serde_json::json!({"ok":true}));
        }
        let mux = mux::current()?;
        let terminal = mux.get(&id)?;
        let hint = &params["hint"];
        let place = match hint["kind"].as_str() {
            Some("space") => ui::Place::NewSpace {
                name: hint["name"].as_str().unwrap_or(&terminal.name).to_string(),
            },
            Some("background") => ui::Place::Background,
            _ => ui::Place::Tab,
        };
        let caller = hint["parent"].as_str().and_then(TerminalId::parse);
        ui::herdr_app::place_existing(&id, &place, caller.as_ref())
    };
    run().map_err(api_error)
}
