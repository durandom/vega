//! Windows hc server status is existing-only; never use hc connect for this probe.
use vega_herdr::{platform, Failure};

const RECOVERY: &str = "on Windows, stop the core with 'hc server stop' in an elevated terminal, then run 'hc server start' in a normal desktop terminal; coordinate active agents first; see docs/design/windows.md";

pub fn doctor() -> Result<(), Failure> {
    if !vega_herdr::ui::herdr_app::supported() {
        return Err(Failure::new("mux_unsupported", "hc core doctor unavailable for this mux", "use vega post relay check to inspect the configured mux"));
    }
    let pid = vega_herdr::mux::hc::core_status()?;
    let session = platform::session_id(pid)
        .map_err(|e| Failure::new("hc_core_probe", e.to_string(), "retry vega post doctor"))?;
    check_session(pid, session)?;
    println!("hc_core: pid {pid}, session {session} (desktop)");
    Ok(())
}

fn check_session(pid: u32, session: u32) -> Result<(), Failure> {
    if session == 0 {
        Err(Failure::new("hc_core_session_zero", format!("hc core pid {pid} runs in session 0 (Services); desktop pipe access and file ownership may be broken"), RECOVERY))
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reports_session_zero_and_accepts_desktop_sessions() {
        let pid = 123;
        assert_eq!(
            check_session(pid, 0).unwrap_err().code,
            "hc_core_session_zero"
        );
        assert!(check_session(pid, 1).is_ok());
        assert!(check_session(pid, 2).is_ok()); // RDP desktop
    }
}
