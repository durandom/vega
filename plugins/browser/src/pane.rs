//! Whether an owner pane still exists (design, decision 4). `None` means
//! this host cannot tell; callers then keep the session (fail safe: cleanup
//! never kills what it cannot attribute to a dead owner).

use vega_herdr::hc_local;

/// The pane id of a record on this host, resolved against the hc daemon.
/// Any other id (a stored `w1:p2` of the removed herdr TUI) is unknown.
pub fn alive(pane: &str) -> Option<bool> {
    let pane = pane.strip_prefix("hc:").unwrap_or(pane);
    if !vega_herdr::pane::is_hc_id(pane) || pane.contains('/') {
        return None;
    }
    match hc_local(&["get", pane]) {
        // The terminal still exists; it may sit at an idle, kept shell.
        Ok(_) => Some(true),
        Err(f) if f.code == "pane_not_found" => Some(false),
        Err(_) => None,
    }
}
