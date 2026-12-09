//! The newest human input any host published, for the Uber-UAC's engaged
//! window (docs/design/uber-uac.md §2, vega-lhc.209.12). A host's beat carries
//! its time as `human_at` (`vega_registry::beat`); vegad itself records none.

use vega_registry::uber_engaged;

/// On the Uber host (a local claim file): the newest `human_at` of any
/// host, for the capture hook's notice (`uber_engaged::SEEN`).
pub fn seen(host: &str, view: &vega_registry::View) {
    let Some(claim) = vega_registry::uber_state::file() else {
        return;
    };
    if vega_registry::uber_state::local(&claim, host).is_none() {
        return;
    }
    if let Some((h, at)) = view.human_at() {
        let file = claim.with_file_name(uber_engaged::SEEN);
        if let Err(e) = uber_engaged::write_seen(&file, h, at) {
            crate::log(&format!("human: cannot save {}: {e}", file.display()));
        }
    }
}
