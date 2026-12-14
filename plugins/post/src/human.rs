//! The newest human input any host published, for the Uber-UAC's engaged
//! window (docs/design/uber-uac.md §2, vega-lhc.209.12). A host's beat carries
//! its time as `human_at` (`vega_registry::beat`). UI events persist it here.

use std::{path::PathBuf, sync::Mutex};
use vega_api::ApiError;
use vega_registry::uber_engaged;

/// One writer per API server. Keep milliseconds for UI ordering, but publish
/// seconds to the existing beat readers. Older events never rewrite the file.
pub struct Input {
    file: PathBuf,
    latest: Mutex<Option<u64>>,
}
impl Input {
    pub fn new(root: PathBuf) -> Self {
        let file = root.join("uber/human.json");
        let latest = uber_engaged::read_at(&file)
            .and_then(|at| u64::try_from(at).ok())
            .map(|at| at.saturating_mul(1000));
        Self {
            file,
            latest: Mutex::new(latest),
        }
    }

    /// Called in a blocking API task, never on a relay loop or async executor.
    pub fn record(&self, at: u64) -> Result<(), ApiError> {
        let mut latest = self.latest.lock().unwrap();
        if latest.is_some_and(|latest| at <= latest) {
            return Ok(());
        }
        if latest.is_none_or(|latest| at / 1000 > latest / 1000) {
            uber_engaged::write_at(&self.file, (at / 1000) as i64).map_err(|e| ApiError {
                code: "human_unavailable".into(),
                message: format!("cannot save human input: {e}"),
                hint: "check the vegad state directory permissions".into(),
            })?;
        }
        *latest = Some(at);
        Ok(())
    }
}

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_is_monotonic_persistent_and_coalesces_within_a_second() {
        let dir = tempfile::tempdir().unwrap();
        let input = Input::new(dir.path().into());
        input.record(42_100).unwrap();
        assert_eq!(uber_engaged::read_at(&input.file), Some(42));
        // Removing the file proves a same-second event does not rewrite it.
        std::fs::remove_file(&input.file).unwrap();
        input.record(42_900).unwrap();
        input.record(41_000).unwrap();
        assert!(!input.file.exists());
        input.record(43_000).unwrap();
        let restarted = Input::new(dir.path().into());
        restarted.record(40_000).unwrap();
        assert_eq!(uber_engaged::read_at(&input.file), Some(43));
    }

    #[test]
    fn failed_write_can_be_retried() {
        let dir = tempfile::tempdir().unwrap();
        let input = Input::new(dir.path().into());
        std::fs::write(dir.path().join("uber"), "file").unwrap();
        assert_eq!(input.record(42_000).unwrap_err().code, "human_unavailable");
        std::fs::remove_file(dir.path().join("uber")).unwrap();
        input.record(42_000).unwrap();
        assert_eq!(uber_engaged::read_at(&input.file), Some(42));
    }
}
