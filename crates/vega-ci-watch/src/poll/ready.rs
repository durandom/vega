//! A draft-to-ready transition starts CI on the same head on some projects.
//! The run list has the event family but no pull_request activity subtype.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{iso, Got, PollError, Req};
use crate::store::State;

const READY_WAIT: i64 = 5 * 60;
const PAGE_SIZE: usize = 100;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Ready {
    // The last observed draft poll bounds the time of this ready event.
    after: String,
    observed_at: i64,
    at: Option<String>,
    page: usize,
}

impl Ready {
    pub(crate) fn has_run(&self, latest: Option<&str>) -> bool {
        latest.is_some_and(|created| {
            self.at.as_ref().map_or_else(
                || created >= iso(self.observed_at).as_str(),
                |at| created >= at.as_str(),
            )
        })
    }

    pub(crate) fn expired(&self, now: i64) -> bool {
        self.at.as_ref().map_or_else(
            || now >= self.observed_at.saturating_add(READY_WAIT),
            |at| at <= &iso(now.saturating_sub(READY_WAIT)),
        )
    }
}

pub(super) fn observe(s: &mut State, body: &Value, now: i64) -> bool {
    let Some(draft) = body["draft"].as_bool() else {
        return false;
    };
    let previous = s.pr_draft.replace(draft);
    if draft {
        s.ready = None;
    } else if previous == Some(true) {
        s.ready = Some(Ready {
            after: iso(s.polled),
            observed_at: now,
            at: None,
            page: 1,
        });
        s.notified.clear();
    }
    previous != Some(draft)
}

/// Only queried for an observed transition, until its timestamp is known.
/// Start on the stored page and follow at most one link to the latest page.
pub(super) fn probe(s: &mut State, path: &str, now: i64, req: &mut Req) -> Result<bool, PollError> {
    let Some(ready) = &mut s.ready else {
        return Ok(false);
    };
    if ready.at.is_some() || ready.expired(now) {
        return Ok(false);
    }
    for _ in 0..2 {
        let base = format!("{path}?per_page={PAGE_SIZE}");
        let path = if ready.page == 1 {
            base
        } else {
            format!("{base}&page={}", ready.page)
        };
        let response = match req.get(path.clone()) {
            Ok(Got::Fresh(response)) => response,
            Err(error @ PollError::Limited(_)) => return Err(error),
            // Discovery is retried while settling. A timeline failure alone
            // must not suppress a red verdict or extend the fallback.
            _ => return Ok(false),
        };
        if response.has_next_page {
            ready.page = response.last_page.unwrap_or(ready.page.saturating_add(1));
            continue;
        }
        let Ok(events) = serde_json::from_str::<Vec<Value>>(&response.body) else {
            req.used.remove(&path);
            return Ok(false);
        };
        ready.at = events
            .iter()
            .filter(|event| event["event"].as_str() == Some("ready_for_review"))
            .filter_map(|event| event["created_at"].as_str())
            .filter(|created| *created >= ready.after.as_str())
            .max()
            .map(String::from);
        if ready.at.is_none() && events.len() == PAGE_SIZE {
            // A new event could open a new page without changing this body.
            req.used.remove(&path);
        }
        return Ok(ready.at.is_some());
    }
    Ok(false)
}
