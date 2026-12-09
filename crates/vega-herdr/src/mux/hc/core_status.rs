//! Existing-only Windows hc core diagnostic; this never opens a connection.
use crate::{output_within, Failure};
use std::{process::Command, time::Duration};

const RECOVERY: &str = "on Windows, stop the core with 'hc server stop' in an elevated terminal, then run 'hc server start' in a normal desktop terminal; coordinate active agents first; see docs/design/windows.md";

pub fn core_status() -> Result<u32, Failure> {
    let output = output_within(
        Command::new("hc.exe").args(["server", "status", "--json"]),
        Duration::from_secs(5),
    )
    .map_err(|e| Failure::new("hc_core_probe", e.to_string(), "install hc.exe on PATH"))?
    .ok_or_else(|| Failure::new("hc_core_probe", "hc server status timed out", RECOVERY))?;
    status_pid(output.status.success(), &output.stdout, &output.stderr)
}

fn status_pid(success: bool, stdout: &[u8], stderr: &[u8]) -> Result<u32, Failure> {
    if !success {
        let detail = format!(
            "{} {}",
            String::from_utf8_lossy(stdout),
            String::from_utf8_lossy(stderr)
        );
        let denied = detail.to_ascii_lowercase().contains("access is denied")
            || detail.contains("os error 5");
        return Err(Failure::new(
            if denied {
                "hc_core_access_denied"
            } else {
                "hc_core_unavailable"
            },
            if denied {
                "hc core pipe access denied; an elevated or session-0 core may be running"
            } else {
                "hc core is not reachable (no core started by this probe)"
            },
            if denied {
                RECOVERY
            } else {
                "run 'hc server start' in a normal Windows desktop terminal; then retry vega post doctor"
            },
        ));
    }
    serde_json::from_slice::<serde_json::Value>(stdout)
        .ok()
        .and_then(|v| v["pid"].as_u64())
        .and_then(|pid| u32::try_from(pid).ok())
        .filter(|pid| *pid != 0)
        .ok_or_else(|| {
            Failure::new(
                "hc_core_probe",
                "hc server status returned no valid core PID",
                "update hc, then retry vega post doctor",
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn status_is_existing_only_and_uses_core_pid() {
        assert_eq!(
            status_pid(true, br#"{"pid":123,"holder":{"pid":456}}"#, b"").unwrap(),
            123
        );
        assert!(status_pid(true, br#"{"pid":null}"#, b"").is_err());
        assert_eq!(
            status_pid(false, b"", b"Access is denied (os error 5)")
                .unwrap_err()
                .code,
            "hc_core_access_denied"
        );
        assert_eq!(
            status_pid(false, b"", b"missing").unwrap_err().code,
            "hc_core_unavailable"
        );
    }
}
