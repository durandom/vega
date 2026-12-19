//! Recover kept terminals after boot and after an observed hc core restart.
use std::sync::mpsc::{sync_channel, SyncSender};
use std::time::Duration;
use vega_herdr::resume::{BootPoll, BootRecovery, Mode};
use vega_herdr::Failure;

/// Delay after a transport failure. A restoring core is checked more often.
const RETRY: Duration = Duration::from_secs(30);
const RESTORING: Duration = Duration::from_secs(5);

/// A new inventory is a reason to check hc's process, never proof of a restart.
/// Coalesce notifications so a slow resume cannot block the inventory watcher.
pub fn spawn() -> SyncSender<()> {
    let (wake, snapshots) = sync_channel(1);
    std::thread::spawn(move || {
        let mut recovery = BootRecovery::default();
        observe(
            || {
                let mode = vega_herdr::resume::mode();
                (mode, recovery.poll(mode))
            },
            |delay| match delay {
                Some(delay) => {
                    std::thread::sleep(crate::pace::of(delay));
                    true
                }
                None => snapshots.recv().is_ok(),
            },
            crate::log,
        );
    });
    wake
}

fn observe(
    mut poll: impl FnMut() -> (Mode, Result<BootPoll, Failure>),
    mut wait: impl FnMut(Option<Duration>) -> bool,
    mut log: impl FnMut(&str),
) {
    let (mut restoring, mut outage) = (false, false);
    loop {
        let (mode, result) = poll();
        let delay = match result {
            Ok(BootPoll::AlreadyHandled) => None,
            Ok(BootPoll::Finished(pass)) => {
                log(&summary(mode, &pass));
                None
            }
            Ok(BootPoll::Restoring) => {
                if !std::mem::replace(&mut restoring, true) {
                    log("resume: waiting for kept terminals to be restored");
                }
                Some(RESTORING)
            }
            Err(f) if f.is_missing_backend() => return,
            Err(f) => {
                if !std::mem::replace(&mut outage, true) {
                    log(&format!("resume: waiting for hc ({})", f.message));
                }
                Some(RETRY)
            }
        };
        if delay.is_none() {
            (restoring, outage) = (false, false);
        }
        if !wait(delay) {
            return;
        }
    }
}

fn summary(mode: Mode, pass: &vega_herdr::resume::Pass) -> String {
    let list = |v: &[String]| {
        if v.is_empty() {
            "none".to_string()
        } else {
            v.join(" ")
        }
    };
    format!(
        "resume: recovery pass ({mode:?}): resumed {}, offered {}, failed {}",
        list(&pass.resumed),
        list(&pass.offered),
        list(&pass.failed)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn observer_reports_both_outage_and_restore_then_waits_for_snapshots() {
        let outage = || Err(Failure::new("hc_unavailable", "offline", ""));
        let mut results = [
            Ok(BootPoll::Restoring),
            outage(),
            Ok(BootPoll::Restoring),
            outage(),
            Ok(BootPoll::Finished(Default::default())),
            Ok(BootPoll::AlreadyHandled),
            Ok(BootPoll::Restoring),
            Err(Failure::new("hc_not_found", "missing", "")),
        ]
        .into_iter();
        let mut waits = vec![];
        let mut logs = vec![];
        observe(
            || (Mode::Auto, results.next().unwrap()),
            |delay| {
                waits.push(delay);
                true
            },
            |text| logs.push(text.to_string()),
        );
        assert_eq!(
            waits,
            [
                Some(RESTORING),
                Some(RETRY),
                Some(RESTORING),
                Some(RETRY),
                None,
                None,
                Some(RESTORING)
            ]
        );
        assert_eq!(logs.len(), 4);
        assert!(logs[0].contains("kept terminals"));
        assert!(logs[1].contains("offline"));
        assert!(logs[2].contains("recovery pass"));
        assert_eq!(logs[0], logs[3]);
    }
}
