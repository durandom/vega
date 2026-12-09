//! Whether an owner pane still exists (design, decision 4). `None` means
//! this host cannot tell; callers then keep the session (fail safe: cleanup
//! never kills what it cannot attribute to a dead owner).

use vega_herdr::mux::{self, TerminalId};

/// The pane id of a record on this host, resolved against the hc daemon.
/// Any other id (a stored `w1:p2` of the removed herdr TUI) is unknown.
pub fn alive(pane: &str) -> Option<bool> {
    let pane = pane.strip_prefix("hc:").unwrap_or(pane);
    if !vega_herdr::pane::is_hc_id(pane) || pane.contains('/') {
        return None;
    }
    match mux::current()
        .and_then(|mux| mux.get(&TerminalId::parse(pane).expect("validated terminal ID")))
    {
        // The terminal still exists; it may sit at an idle, kept shell.
        Ok(_) => Some(true),
        Err(f) if f.is_not_found() => Some(false),
        Err(_) => None,
    }
}
