//! Gate terminal identity; stale context is an error, not absence.
use vega_herdr::mux::{self, Terminal, TerminalId};
use vega_herdr::pane::Backend;

pub fn own() -> Result<Option<(Backend, String)>, String> {
    if !std::env::var("HC_TERMINAL_ID").is_ok_and(|s| !s.is_empty()) {
        return Ok(None);
    }
    mux::current()
        .and_then(|mux| mux.own())
        .and_then(|t| {
            t.map(|id| Some((Backend::Hc, id.address())))
                .ok_or_else(|| {
                    vega_herdr::Failure::new(
                        "not_in_terminal",
                        "no terminal hosts this process",
                        "run this from a terminal with its context and process ancestry intact",
                    )
                })
        })
        .map_err(|e| e.message)
}

pub fn get(pane: &str) -> Result<Terminal, String> {
    mux::current()
        .and_then(|mux| mux.resolve(pane, None))
        .map_err(|e| e.message)
}

pub fn id(pane: &str) -> Option<TerminalId> {
    TerminalId::parse(pane)
}
