//! vegad's CI watch thread (docs/design/ci-watch.md): runs the poll cycle of
//! crates/vega-ci-watch every few seconds and hands the mails to the relay
//! loop, which publishes them into the watchers' inboxes. `gh` and `tea` calls block
//! for up to 30 s, so they run here, never on the relay loop.

use std::cell::OnceCell;
use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use tokio::sync::mpsc::UnboundedSender;
use vega_ci_watch::forge::Forge;
use vega_ci_watch::{gh, poll, store, tea, unix_now};

/// How often the thread looks at the watches; each target has its own poll
/// interval (30 s pending, 120 s settled).
const EVERY: Duration = Duration::from_secs(5);

/// The `Vega-From-Agent` of CI mail; it has no sender pane to reply to.
pub const AGENT: &str = "vega ci";

/// Local terminals observed by the event stream. Absence can mean a missed event.
pub type Live = Arc<Mutex<LiveState>>;

#[derive(Default)]
pub struct LiveState {
    pub panes: HashSet<String>,
    pub hc: bool,
}

impl LiveState {
    pub fn snapshot(&mut self, panes: impl Iterator<Item = String>) {
        self.panes
            .retain(|p| !crate::terminals::is_local_terminal(p));
        self.panes.extend(panes);
        self.hc = true;
    }

    /// An old pane id is never alive: its watch is stale. Absence from the
    /// local core says nothing about a remote-qualified watcher.
    fn alive(&self, pane: &str) -> bool {
        crate::terminals::is_terminal(pane)
            && (!crate::terminals::is_local_terminal(pane)
                || !self.hc
                || self.panes.contains(crate::terminals::bare(pane)))
    }
}

/// A live worker can register before its creation event arrives, or the
/// stream may miss it entirely. Before removing a local watch, confirm
/// absence with one complete list per poll cycle, outside the relay lock.
fn keep_watch(
    live: &Live,
    pane: &str,
    inventory: &OnceCell<Option<HashSet<String>>>,
    read: impl FnOnce() -> Option<HashSet<String>>,
) -> bool {
    if let Some(project) = pane.strip_prefix("steering:") {
        return crate::steering::dispatch::enabled(project);
    }
    if !crate::terminals::is_terminal(pane) {
        return false;
    }
    if live.lock().map(|g| g.alive(pane)).unwrap_or(true) {
        return true;
    }
    inventory
        .get_or_init(read)
        .as_ref()
        .is_none_or(|ids| ids.contains(crate::terminals::bare(pane)))
}

fn local_live() -> Option<HashSet<String>> {
    use vega_herdr::mux::{current, State};
    let rows = current().ok()?.list_for_cleanup().ok()?;
    Some(
        rows.into_iter()
            .filter(|t| t.id.machine.is_none() && t.state == State::Live)
            .map(|t| t.id.record_address())
            .collect(),
    )
}

/// (pane, text) mails and log lines for the relay loop.
pub enum Event {
    Change(poll::Change),
    Mail(String, String),
    Log(String),
}

pub fn spawn(tx: UnboundedSender<Event>, live: Live) {
    thread::spawn(move || loop {
        let now = unix_now();
        let inventory = OnceCell::new();
        let alive = |pane: &str| keep_watch(&live, pane, &inventory, local_live);
        let mut fetch = |forge: Forge, host: &str, path: &str, etag: Option<&str>| {
            let r = match forge {
                Forge::GitHub => gh::get(host, path, etag)?,
                // No ETags on Forgejo.
                Forge::Forgejo => tea::get(host, path)?,
            };
            store::note_rate(&r, unix_now());
            Ok(r)
        };
        let out = poll::cycle(now, &alive, &mut fetch);
        for change in out.changes {
            if tx.send(Event::Change(change)).is_err() {
                return;
            }
        }
        for l in out.log {
            if tx.send(Event::Log(l)).is_err() {
                return;
            }
        }
        for (pane, text) in out.mails {
            if tx.send(Event::Mail(pane, text)).is_err() {
                return;
            }
        }
        thread::sleep(EVERY);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn terminals_stay_live_until_the_first_snapshot_and_old_pane_ids_never_are() {
        let mut live = LiveState::default();
        assert!(live.alive("t7"));
        assert!(!live.alive("w1:p1"));
        live.snapshot(["t7".into()].into_iter());
        assert!(live.alive("hc:t7"));
        assert!(!live.alive("t8"));
        live.snapshot(std::iter::empty());
        assert!(!live.alive("t7"));
    }

    #[test]
    fn only_a_confirmed_local_absence_expires_a_watch() {
        let live = Live::default();
        live.lock().unwrap().snapshot(["t1".into()].into_iter());
        let inventory = OnceCell::new();
        for pane in ["t1", "hc:rhea/t34"] {
            assert!(keep_watch(&live, pane, &inventory, || panic!(
                "unexpected list"
            )));
        }
        assert!(!keep_watch(&live, "w1:p1", &inventory, || panic!(
            "obsolete id"
        )));
        assert!(keep_watch(&live, "hc:t34", &inventory, || {
            assert!(live.try_lock().is_ok());
            Some(HashSet::from(["t34".into()]))
        }));
        assert!(!keep_watch(&live, "t2", &inventory, || panic!(
            "second list"
        )));
        assert!(keep_watch(&live, "t2", &OnceCell::new(), || None));
    }

    #[test]
    fn local_snapshots_cannot_unwatch_a_worker_on_another_core() {
        let mut live = LiveState::default();
        live.snapshot(["t34".into()].into_iter());
        assert!(live.alive("hc:rhea/t34"));
        live.snapshot(std::iter::empty());
        assert!(!live.alive("t34"));
        assert!(live.alive("rhea/t34"));
        assert!(live.alive("hc:rhea/t34"));
    }
}
