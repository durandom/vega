//! After a boot: resume (or offer to resume) agents whose kept hc terminal
//! came back as a shell (vega_herdr::resume; docs/design/hc-migration-inventory.md).
use std::time::Duration;
use vega_herdr::resume::{BootPoll, BootRecovery};

/// Delay after a transport failure. A restoring core is checked more often.
const RETRY: Duration = Duration::from_secs(30);

pub fn spawn() {
    std::thread::spawn(|| {
        let mut logged = false;
        let mut recovery = BootRecovery::default();
        loop {
            let mode = vega_herdr::resume::mode();
            match recovery.poll(mode) {
                Ok(BootPoll::AlreadyHandled) => return,
                Ok(BootPoll::Restoring) => {
                    if !std::mem::replace(&mut logged, true) {
                        crate::log("resume: waiting for kept terminals to be restored");
                    }
                    std::thread::sleep(crate::pace::of(Duration::from_secs(5)));
                    continue;
                }
                Ok(BootPoll::Finished(pass)) => {
                    crate::log(&summary(mode, &pass));
                    return;
                }
                Err(f) if f.is_missing_backend() => return,
                Err(f) => {
                    if !std::mem::replace(&mut logged, true) {
                        crate::log(&format!("resume: waiting for hc ({})", f.message));
                    }
                }
            }
            std::thread::sleep(crate::pace::of(RETRY));
        }
    });
}

fn summary(mode: vega_herdr::resume::Mode, pass: &vega_herdr::resume::Pass) -> String {
    let list = |v: &[String]| {
        if v.is_empty() {
            "none".to_string()
        } else {
            v.join(" ")
        }
    };
    format!(
        "resume: boot pass ({mode:?}): resumed {}, offered {}, failed {}",
        list(&pass.resumed),
        list(&pass.offered),
        list(&pass.failed)
    )
}
