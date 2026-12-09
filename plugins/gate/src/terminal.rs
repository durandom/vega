//! Gate terminal identity; stale context is an error, not absence.
use vega_herdr::own_terminal;
use vega_herdr::pane::Backend;

pub fn own() -> Result<Option<(Backend, String)>, String> {
    if !std::env::var("HC_TERMINAL_ID").is_ok_and(|s| !s.is_empty()) {
        return Ok(None);
    }
    own_terminal()
        .map(|t| Some((Backend::Hc, t.pane().to_string())))
        .map_err(|e| e.message)
}

pub fn get(pane: &str) -> Result<serde_json::Value, String> {
    vega_herdr::hc_on(
        None,
        &["get", pane],
        Some(std::time::Duration::from_secs(5)),
    )
    .map_err(|e| e.message)
}
