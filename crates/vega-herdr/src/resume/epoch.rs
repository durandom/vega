//! Same-boot hc process changes. The permanent core ID survives a restart
//! but changes when hc's state is replaced. Never treat a different core
//! or an invalid status response as proof that a session was lost.
use super::Mode;
use crate::Failure;
use std::fs;
use std::path::Path;

#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct Sample {
    boot: String,
    id: String,
    pid: u32,
    uptime_ms: u64,
}

impl Sample {
    fn current(boot: &str) -> Result<Self, Failure> {
        // The RPC validates the complete StatusResult against the pinned
        // schema. An older backend still gets OS boot recovery.
        let v = crate::hc::rpc(
            "server.status",
            serde_json::json!({}),
            crate::DAEMON_CALL_TIMEOUT,
        )?;
        let invalid = || {
            Failure::new(
                "hc_bad_output",
                "missing hc process identity",
                "check hc server status",
            )
        };
        let sample = Self {
            boot: boot.into(),
            id: v["core"]["id"].as_str().ok_or_else(invalid)?.into(),
            pid: u32::try_from(v["pid"].as_u64().ok_or_else(invalid)?).map_err(|_| invalid())?,
            uptime_ms: v["uptime_ms"].as_u64().ok_or_else(invalid)?,
        };
        sample.valid().then_some(sample).ok_or_else(invalid)
    }

    fn valid(&self) -> bool {
        !self.id.is_empty() && self.pid > 0
    }

    fn restarted(&self, next: &Self) -> bool {
        self.id == next.id && (self.pid != next.pid || self.uptime_ms > next.uptime_ms)
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Cause {
    Boot,
    Restart,
}

/// Keep the boot marker readable by older versions. The sidecar only
/// describes a completed pass or the first observation after an upgrade.
#[derive(Default)]
pub(super) struct Epoch {
    boot: String,
    last: Option<Sample>,
    pending: Option<Cause>,
}

impl Epoch {
    pub(super) fn pending(&self) -> bool {
        self.pending.is_some()
    }

    /// Returns true for a fresh restoration window. A pending pass stays
    /// pending across transient failures and even short uptime rollbacks.
    pub(super) fn observe(
        &mut self,
        boot: String,
        mode: Mode,
        file: Option<&Path>,
    ) -> Result<bool, Failure> {
        let changed_boot = self.boot != boot;
        if changed_boot {
            let handled = file
                .and_then(|f| fs::read_to_string(f).ok())
                .is_some_and(|s| s.trim() == boot);
            self.pending = (!handled).then_some(Cause::Boot);
            self.last = file
                .and_then(|f| fs::read(f.with_file_name("core.json")).ok())
                .and_then(|b| serde_json::from_slice::<Sample>(&b).ok())
                .filter(|s| s.boot == boot && s.valid());
            self.boot = boot;
        }
        if mode == Mode::Off {
            if self.last.take().is_some() {
                if let Some(f) = file {
                    let _ = fs::remove_file(f.with_file_name("core.json"));
                }
            }
            return Ok(changed_boot);
        }
        let now = match Sample::current(&self.boot) {
            Ok(now) => now,
            // Reconnection may produce only one snapshot. Retry an outage
            // without relying on another one. A pending same-boot restart
            // still needs a matching permanent identity before input.
            Err(f)
                if self.pending == Some(Cause::Restart)
                    || (self.pending.is_none() && f.is_unavailable()) =>
            {
                return Err(f)
            }
            Err(_) => {
                // OS boot recovery also works with older cores. Never record
                // a stale status from an earlier incomplete boot attempt.
                if self.pending == Some(Cause::Boot) {
                    self.last = None;
                }
                return Ok(changed_boot);
            }
        };
        let restarted = self.last.as_ref().is_some_and(|old| old.restarted(&now));
        if self.pending != Some(Cause::Boot) {
            if self.last.as_ref().is_some_and(|old| old.id != now.id) {
                self.pending = None;
            } else if restarted {
                self.pending = Some(Cause::Restart);
            }
        }
        let save = self
            .last
            .as_ref()
            .is_none_or(|old| old.id != now.id || old.uptime_ms / 60_000 != now.uptime_ms / 60_000);
        self.last = Some(now);
        // Keep a recent uptime across vegad re-execs without writing on
        // every snapshot. Do not mark an incomplete restore as handled.
        if save && !self.pending() {
            self.save_core(file);
        }
        Ok(changed_boot || restarted)
    }

    fn save_core(&self, file: Option<&Path>) {
        if let (Some(file), Some(last)) = (file, &self.last) {
            if let Ok(data) = serde_json::to_vec(last) {
                write(&file.with_file_name("core.json"), &data);
            }
        }
    }

    pub(super) fn finish(&mut self, file: Option<&Path>) {
        // Even a read-only state directory must not cause repeated input
        // on this running relay's next reconnect.
        self.pending = None;
        self.save_core(file);
        if let Some(file) = file {
            write(file, self.boot.as_bytes());
        }
    }
}

fn write(path: &Path, data: &[u8]) {
    let Some(dir) = path.parent() else { return };
    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
    if fs::create_dir_all(dir)
        .and_then(|_| fs::write(&tmp, data))
        .and_then(|_| crate::platform::replace(&tmp, path))
        .is_err()
    {
        let _ = fs::remove_file(tmp);
    }
}
