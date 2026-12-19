//! The newest human input any host published, for the Uber-UAC's engaged
//! window (docs/design/uber-uac.md §2, vega-lhc.209.12). A host's beat carries
//! its time as `human_at` (`vega_registry::beat`). UI and gated desktop
//! events share a single maximum here.

use std::{path::PathBuf, sync::Mutex};
use vega_api::ApiError;
use vega_registry::uber_engaged;

mod desktop;

/// Paired counter and elapsed seconds since the latest HID input.
/// A new counter is evidence of activity. Elapsed time alone is insufficient:
/// jitter, a clock adjustment or a source stuck at zero could invent activity.
#[derive(Clone, Copy)]
struct Sample {
    events: u32,
    seconds: f64,
    now: u64,
}

impl Sample {
    fn time(self) -> Option<u64> {
        if self.events == 0 || !self.seconds.is_finite() || self.seconds < 0.0 {
            return None;
        }
        self.now.checked_sub((self.seconds * 1000.0).ceil() as u64)
    }
}

impl Input {
    /// Called by the coalescing registry-tick worker. An explicit UI event
    /// does not arm this source or require either rollout switch.
    pub fn sample(&self, registered: bool) -> Result<(), ApiError> {
        self.sample_with(registered, desktop::read)
    }

    fn sample_with(
        &self,
        registered: bool,
        read: impl FnOnce() -> Option<Sample>,
    ) -> Result<(), ApiError> {
        use vega_herdr::ui::{api, herdr_app};
        self.observe(
            api::enabled(),
            registered,
            || herdr_app::within(std::time::Duration::from_millis(250), herdr_app::reachable),
            read,
        )
    }

    fn observe(
        &self,
        enabled: bool,
        registered: bool,
        reachable: impl FnOnce() -> bool,
        read: impl FnOnce() -> Option<Sample>,
    ) -> Result<(), ApiError> {
        let sample = if enabled && (registered || reachable()) {
            read()
        } else {
            None
        };
        let mut baseline = self.baseline.lock().unwrap();
        let Some((current, at)) = sample.and_then(|s| Some((s, s.time()?))) else {
            *baseline = None;
            return Ok(());
        };
        // Require two eligible observations in succession. A first
        // sample, server restart, long outage or clock rollback only re-arms.
        if let Some(old) = *baseline {
            if current.events > old.events
                && at >= old.now
                && current.now.saturating_sub(old.now) <= 60_000
            {
                // Keep the old baseline if persistence fails, for the next tick.
                self.record(at)?;
            }
        }
        *baseline = Some(current);
        Ok(())
    }
}

/// One writer per API server. Keep milliseconds for UI ordering, but publish
/// seconds to the existing beat readers. Older events never rewrite the file.
pub struct Input {
    file: PathBuf,
    latest: Mutex<Option<u64>>,
    baseline: Mutex<Option<Sample>>,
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
            baseline: Mutex::new(None),
        }
    }

    /// Called only from blocking tasks, off the relay and API executors.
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
    fn desktop_source_gate_uses_a_live_window_and_publishes_to_the_beat() {
        use std::{fs, os::unix::net::UnixListener, process::Command};
        const CHILD: &str = "VEGA_INPUT_TEST";
        if std::env::var_os(CHILD).is_none() {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path();
            let check=Command::new(std::env::current_exe().unwrap())
                .args(["--exact","human::tests::desktop_source_gate_uses_a_live_window_and_publishes_to_the_beat","--nocapture"])
                .env_clear().env(CHILD,"1").env("HOME",root)
                .env("XDG_CONFIG_HOME", root.join("config"))
                .env("XDG_STATE_HOME", root.join("state"))
                .env("HERDR_APP_HOME",root)
                .output().unwrap();
            assert!(check.status.success(), "{check:?}");
            assert_eq!(
                uber_engaged::read_at(&root.join("state/vega/uber/human.json")),
                Some(175)
            );
            return;
        }
        let root = PathBuf::from(std::env::var_os("HOME").unwrap());
        let cfg = root.join("config/vega");
        fs::create_dir_all(&cfg).unwrap();
        let input = Input::new(root.join("state/vega"));
        let disabled = || panic!("must not read any desktop input");
        let socket = UnixListener::bind(root.join("herdr-app.sock")).unwrap();
        input.sample_with(false, disabled).unwrap();
        fs::write(cfg.join("api.toml"), "ui = true\n").unwrap();
        let tick = |events, now| {
            input
                .sample_with(false, || {
                    Some(Sample {
                        events,
                        seconds: 0.5,
                        now,
                    })
                })
                .unwrap()
        };
        tick(10, 100_000);
        assert!(vega_registry::beat().get("human_at").is_none());
        tick(11, 115_000);
        assert_eq!(vega_registry::beat()["human_at"], 114);
        drop(socket); // The socket path still exists but no app accepts.
        input.sample_with(false, disabled).unwrap();
        assert_eq!(vega_registry::beat()["human_at"], 114);
        // Registration alone is sufficient, but still requires a new baseline.
        for (events, now) in [(12, 130_000), (13, 145_000)] {
            input
                .sample_with(true, || {
                    Some(Sample {
                        events,
                        seconds: 0.5,
                        now,
                    })
                })
                .unwrap();
            if events == 12 {
                assert_eq!(vega_registry::beat()["human_at"], 114);
            }
        }
        assert_eq!(vega_registry::beat()["human_at"], 144);
        fs::write(cfg.join("api.toml"), "ui = false\n").unwrap();
        input.sample_with(true, disabled).unwrap();
        input.record(175_000).unwrap();
        assert_eq!(vega_registry::beat()["human_at"], 175);
    }

    #[test]
    fn desktop_samples_both_clocks_for_the_same_hardware_input_set() {
        let sample = desktop::hid(
            |state, event| {
                assert_eq!((state, event), (1, u32::MAX));
                u32::MAX
            },
            |state, event| {
                assert_eq!((state, event), (1, u32::MAX));
                0.125
            },
        )
        .unwrap();
        assert_eq!(sample.events, u32::MAX);
        assert_eq!(sample.time(), sample.now.checked_sub(125));
    }

    #[test]
    fn desktop_input_needs_fresh_counter_evidence_and_keeps_the_ui_maximum() {
        let dir = tempfile::tempdir().unwrap();
        let input = Input::new(dir.path().into());
        let tick = |events, seconds, now| {
            input
                .observe(
                    true,
                    true,
                    || panic!("registered UI"),
                    || {
                        Some(Sample {
                            events,
                            seconds,
                            now,
                        })
                    },
                )
                .unwrap()
        };
        let latest = || uber_engaged::read_at(&input.file);
        tick(100, 8.0, 100_000); // first sample is a baseline
        tick(100, 0.0, 115_000); // idle clock stuck at zero
        assert_eq!(latest(), None);
        tick(101, 2.3, 130_000); // keyboard, with the read model off
        assert_eq!(latest(), Some(127));
        tick(101, 17.0, 145_000); // rounding drift is not input
        assert_eq!(latest(), Some(127));
        input.record(159_999).unwrap(); // a later ui.event wins
        tick(102, 4.0, 160_000);
        assert_eq!(latest(), Some(159));
        tick(109, 0.3, 175_000); // pointer activity
        input.record(140_000).unwrap();
        assert_eq!(latest(), Some(174));
        tick(1, 0.0, 190_000); // counter reset
        tick(2, 30.0, 205_000); // stale input
        tick(3, 0.0, 180_000); // wall clock rollback
        tick(4, 0.0, 310_000); // resumed after a long gap
        assert_eq!(latest(), Some(174));
    }

    #[test]
    fn no_source_offline_or_invalid_sample_cannot_manufacture_activity() {
        let dir = tempfile::tempdir().unwrap();
        let input = Input::new(dir.path().into());
        let visible = |events, seconds, now| {
            input
                .observe(
                    true,
                    false,
                    || true,
                    || {
                        Some(Sample {
                            events,
                            seconds,
                            now,
                        })
                    },
                )
                .unwrap()
        };
        visible(4, 5.0, 10_000);
        input
            .observe(false, true, || panic!("disabled"), || panic!("disabled"))
            .unwrap();
        visible(5, 0.0, 20_000);
        input
            .observe(true, false, || false, || panic!("UI-less"))
            .unwrap();
        visible(6, 0.0, 30_000);
        input.observe(true, false, || true, || None).unwrap();
        visible(7, 0.0, 40_000);
        for seconds in [f64::NAN, f64::INFINITY, -1.0, 500.0] {
            visible(8, seconds, 50_000);
            visible(9, 0.0, 51_000);
        }
        visible(0, 0.0, 52_000);
        visible(80, 0.0, 53_000);
        assert!(!input.file.exists());
        visible(81, 1.0, 65_000);
        assert_eq!(uber_engaged::read_at(&input.file), Some(64));
        input.observe(false, false, || false, || None).unwrap();
        input.record(70_000).unwrap();
        assert_eq!(uber_engaged::read_at(&input.file), Some(70));
        #[cfg(not(target_os = "macos"))]
        assert!(desktop::read().is_none());
    }
    #[test]
    fn failed_desktop_write_preserves_the_evidence_until_the_next_tick() {
        let dir = tempfile::tempdir().unwrap();
        let input = Input::new(dir.path().into());
        let tick = |events, seconds, now| {
            input.observe(
                true,
                true,
                || false,
                || {
                    Some(Sample {
                        events,
                        seconds,
                        now,
                    })
                },
            )
        };
        tick(1, 1.0, 100_000).unwrap();
        let blocked = dir.path().join("uber");
        std::fs::write(&blocked, "file").unwrap();
        assert_eq!(tick(2, 2.0, 115_000).unwrap_err().code, "human_unavailable");
        std::fs::remove_file(blocked).unwrap();
        tick(2, 17.0, 130_000).unwrap();
        assert_eq!(uber_engaged::read_at(&input.file), Some(113));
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
