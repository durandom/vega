//! Agent status for the relay: which terminals are free (`idle`/`done`),
//! which are busy, which closed. `hc_agents.rs` is the watcher that sends
//! these events.

use std::collections::HashMap;
use std::time::Duration;

pub const POLL_EVERY: Duration = Duration::from_secs(3);
pub const STREAM_RETRY: Duration = Duration::from_secs(30);

/// What the watcher tells the relay.
#[derive(Debug, PartialEq)]
pub enum Event {
    /// Full picture: every live local hc terminal and its agent status.
    /// Terminals not in it are gone.
    HcSnapshot(HashMap<String, String>),
    HcMode(String),
    /// One pane's agent status changed.
    Status(String, String),
    /// The pane closed or its process exited.
    Gone(String),
}
