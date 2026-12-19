//! Typed mux events, with bounded silence and
//! polling fallback. Only local terminals enter this host's relay/registry.
use std::collections::HashMap;
use std::sync::mpsc::SyncSender;
use std::thread;
use std::time::{Duration, Instant};

use crate::agents::{Event, POLL_EVERY, STREAM_RETRY};
use crate::terminals;
use serde_json::Value;
use tokio::sync::mpsc::UnboundedSender;

type Panes = HashMap<String, String>;

pub fn spawn(tx: UnboundedSender<Event>, resume: SyncSender<()>) {
    thread::spawn(move || {
        while !tx.is_closed() {
            match stream(&tx, &resume) {
                Ok(()) => thread::sleep(Duration::from_millis(100)),
                Err(why) => {
                    let _ = tx.send(Event::HcMode(format!("poll (terminal.list; {why})")));
                    let until = Instant::now() + STREAM_RETRY;
                    // Sample the first successful fallback inventory per
                    // retry window, not every three-second poll.
                    let mut first = true;
                    while !tx.is_closed() && Instant::now() < until {
                        if let Ok(agents) = terminals::hc_list() {
                            if std::mem::take(&mut first) {
                                let _ = resume.try_send(());
                            }
                            terminals::native_parents(&agents);
                            let _ = tx.send(Event::HcSnapshot(statuses(&agents)));
                        }
                        thread::sleep(POLL_EVERY);
                    }
                }
            }
        }
    });
}

fn statuses(agents: &[Value]) -> Panes {
    agents
        .iter()
        .filter_map(|a| {
            Some((
                a["pane_id"].as_str()?.into(),
                a["agent_status"].as_str()?.into(),
            ))
        })
        .collect()
}

fn stream(tx: &UnboundedSender<Event>, resume: &SyncSender<()>) -> Result<(), String> {
    let mux = vega_herdr::mux::current().map_err(|e| e.message)?;
    let mut events = mux.events().map_err(|e| e.message)?;
    loop {
        if tx.is_closed() {
            return Err("relay stopped".into());
        }
        let Some(event) = events.next(STREAM_RETRY).map_err(|e| e.message)? else {
            return Err("timed out waiting on channel".into());
        };
        if matches!(event, vega_herdr::mux::Event::Missed) {
            // Preserve the relay's resubscribe policy, including compatible
            // transports that report missed without a replacement snapshot.
            return Ok(());
        }
        if let Some(event) = relay_event(event) {
            let snapshot = matches!(event, Event::HcSnapshot(_));
            let _ = tx.send(event);
            if snapshot {
                let _ = resume.try_send(());
                let _ = tx.send(Event::HcMode("stream (hc events.subscribe)".into()));
            }
        }
    }
}

fn relay_event(event: vega_herdr::mux::Event) -> Option<Event> {
    use vega_herdr::mux::{Event as MuxEvent, State};
    match event {
        MuxEvent::Snapshot(ts) => {
            let agents = terminals::agents(&ts);
            terminals::native_parents(&agents);
            Some(Event::HcSnapshot(statuses(&agents)))
        }
        MuxEvent::Created(t) | MuxEvent::Changed(t) | MuxEvent::Finished(t)
            if t.id.machine.is_none() =>
        {
            if t.state != State::Live {
                Some(Event::Gone(t.id.record_address()))
            } else {
                let agents = terminals::agents(&[t]);
                terminals::native_parents(&agents);
                let a = &agents[0];
                Some(Event::Status(
                    a["pane_id"].as_str()?.into(),
                    a["agent_status"].as_str()?.into(),
                ))
            }
        }
        MuxEvent::Removed(id) if id.machine.is_none() => Some(Event::Gone(id.record_address())),
        // Stream framing and sequence suppression belong to the adapter.
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use vega_herdr::mux::{self, Event as MuxEvent};

    #[test]
    fn snapshot_filters_remote_finished_and_normalizes_kinds() {
        let ts = [
            json!({"address":"t1","state":"live","status":{"app":"claude-code","state":"idle"}}),
            json!({"address":"io/t1","state":"live","status":{"state":"working"}}),
            json!({"address":"t2","state":"finished"}),
            json!({"address":"t3","state":"live","parent":"peer/t1"}),
        ]
        .iter()
        .map(|t| mux::hc::terminal(t).unwrap())
        .collect();
        assert_eq!(
            relay_event(MuxEvent::Snapshot(ts)),
            Some(Event::HcSnapshot(HashMap::from([
                ("t1".into(), "idle".into()),
                ("t3".into(), "unknown".into()),
            ])))
        );
    }

    #[test]
    fn missed_is_handled_by_stream_and_remote_events_are_ignored() {
        assert_eq!(relay_event(MuxEvent::Missed), None);
        assert_eq!(
            relay_event(MuxEvent::Removed(mux::TerminalId::parse("io/t1").unwrap())),
            None
        );
        assert_eq!(
            relay_event(MuxEvent::Removed(mux::TerminalId::parse("t1").unwrap())),
            Some(Event::Gone("t1".into()))
        );
    }
}
