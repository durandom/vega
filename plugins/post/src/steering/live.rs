//! Live decisions use current owner Beads/journal facts. A hint is never approval.
use super::{
    error, intent,
    live_store::{Ack, Dispatch, Request, CONCURRENT, DAILY, RETRIES},
    selection,
    store::{Event, Store},
};
use serde_json::{json, Value};
use vega_api::ApiError;
use vega_herdr::{
    capacity,
    steering::{Kind, Signal},
};

pub fn headroom(sample: &capacity::Sample, now: i64) -> Result<f64, ApiError> {
    let rows: Vec<_> = sample
        .readings
        .iter()
        .filter(|r| r.provider == "codex" && r.scope.binds())
        .collect();
    if rows.is_empty()
        || rows.iter().any(|r| {
            !r.left.is_finite()
                || !(0.0..=100.0).contains(&r.left)
                || r.observed_at
                    .is_none_or(|at| at > now || now.saturating_sub(at) > capacity::STALE_SECS)
        })
    {
        return Err(error(
            "fresh Codex headroom is unknown; automatic launch blocked",
        ));
    }
    let left = capacity::for_provider(sample, "codex", now)
        .ok_or_else(|| error("Codex headroom is unknown"))?
        .left;
    if left < 20.0 {
        return Err(error(
            "automatic launch requires at least 20% unrounded Codex headroom",
        ));
    }
    Ok(left)
}
pub fn tier(row: &Value, requested: &str) -> Result<(), ApiError> {
    vega_herdr::steering::bead_tier(row).map_err(|e| error(e.message))?;
    if !["budget", "balanced", "flagship"].contains(&requested) {
        return Err(error("unknown dispatch tier"));
    }
    if requested == "flagship"
        && !row["labels"]
            .as_array()
            .is_some_and(|ls| ls.iter().any(|v| v == "tier:flagship"))
    {
        return Err(error(
            "automatic flagship requires the explicit tier:flagship bead label",
        ));
    }
    Ok(())
}
pub fn held_or_unknown(rows: &[Value], events: &[Event], bead: &str) -> Result<(), ApiError> {
    let row = rows
        .iter()
        .find(|r| r["id"] == bead)
        .ok_or_else(|| error("bead is unknown; retain its claim and receipt"))?;
    let effective = intent::effective(row, rows, events);
    if effective.value == "hold" {
        return Err(error(
            "Hold is effective; checkpoint the worker and retain its claim",
        ));
    }
    if !effective.conflicts.is_empty()
        || events
            .iter()
            .any(|e| matches!(e.outcome.as_str(), "pending" | "conflict"))
    {
        return Err(error(
            "unresolved steering; launch, resume and landing blocked",
        ));
    }
    Ok(())
}
pub fn launch_inputs(
    rows: &[Value],
    events: &[Event],
    bead: &str,
    actor: &str,
    requested_tier: &str,
    sample: &capacity::Sample,
    now: i64,
) -> Result<(), ApiError> {
    held_or_unknown(rows, events, bead)?;
    let row = rows
        .iter()
        .find(|r| r["id"] == bead)
        .ok_or_else(|| error("unknown bead"))?;
    if row["status"] != "in_progress" || row["assignee"] != actor || actor.is_empty() {
        return Err(error(
            "the current UAC must claim this bead before mux launch",
        ));
    }
    tier(row, requested_tier)?;
    // Test the same queue rules after verifying the UAC's existing claim.
    let mut unowned = rows.to_vec();
    for row in &mut unowned {
        if row["id"] == bead {
            row["status"] = json!("open");
            row["assignee"] = json!("");
        }
    }
    if !selection::select(&unowned, events)
        .qualified
        .iter()
        .any(|id| id == bead)
    {
        return Err(error("bead no longer qualifies for automatic work"));
    }
    headroom(sample, now)?;
    Ok(())
}
pub fn qualified(
    store: &Store,
    project: &str,
    rows: &[Value],
    events: &[Event],
) -> Result<selection::Selection, ApiError> {
    let mut selected = selection::select(rows, events);
    for dispatch in store
        .dispatches(project)?
        .into_iter()
        .filter(Dispatch::unsettled)
    {
        selected.qualified.retain(|id| id != &dispatch.bead);
        if let Some(ticket) = selected.tickets.get_mut(&dispatch.bead) {
            ticket["eligible"] = json!(false);
            if let Some(reasons) = ticket["reasons"].as_array_mut() {
                reasons.push(json!(
                    "Unsettled dispatch; inspect pane, mail and branch before retrying"
                ));
            }
        }
    }
    Ok(selected)
}
/// Coalesce onto one sequence. Fresh authoritative events have already been
/// validated by the worker; previously acknowledged event IDs cannot wake again.
pub fn review(
    store: &Store,
    project: &str,
    owner: &str,
    rows: &[Value],
    events: &[Event],
    signals: Vec<Signal>,
    now: i64,
) -> Result<Option<Request>, ApiError> {
    let candidates = qualified(store, project, rows, events)?.qualified;
    let source_revision = intent::revision(rows, events);
    let mut incoming = vec![];
    for event in signals.into_iter().filter(|e| e.kind != Kind::Tick) {
        if !store.seen_live_signal(project, &event.id)?
            && !incoming.iter().any(|s: &Signal| s.id == event.id)
        {
            incoming.push(event);
        }
    }
    incoming.sort_by(|a, b| a.id.cmp(&b.id));
    let old = store.request(project, None)?;
    let admission = store.latest_scan(project,false)?.map(|s| json!({
        "would_start":s["would_start"],"start_status":s["start_status"],"launch_reasons":s["launch_reasons"]
    })).unwrap_or(Value::Null);
    if old.is_none()
        && incoming.is_empty()
        && store.latest_request(project)?.is_some_and(|last| {
            last.state == "acknowledged"
                && last.owner == owner
                && last.source_revision == source_revision
                && last.candidates == candidates
                && last.admission == admission
        })
    {
        return Ok(None);
    }
    if candidates.is_empty() && incoming.is_empty() {
        if let Some(mut old) = old {
            old.state = "withdrawn".into();
            old.updated = now;
            store.save_request(old)?;
        }
        return Ok(None);
    }
    let mut request = old.unwrap_or_else(|| Request {
        sequence: 0,
        project: project.into(),
        revision: String::new(),
        state: "pending".into(),
        owner: owner.into(),
        candidates: vec![],
        reasons: vec![],
        events: vec![],
        source_revision: String::new(),
        admission: Value::Null,
        created: now,
        updated: now,
        delivery: "unsent".into(),
        attempts: 0,
        retry_at: None,
        missing_ack: false,
        ack: None,
    });
    if request.admission != admission
        || request.source_revision != source_revision
        || request.candidates != candidates
        || request.events.iter().map(|s| &s.id).collect::<Vec<_>>()
            != incoming.iter().map(|s| &s.id).collect::<Vec<_>>()
        || request.owner != owner
    {
        if request.owner != owner {
            request.delivery = "unsent".into();
            request.attempts = 0;
            request.retry_at = None;
        }
        request.revision = nuid::next().to_string();
        request.updated = now;
        request.owner = owner.into();
        request.candidates = candidates;
        request.source_revision = source_revision;
        request.admission = admission;
        request.events = incoming;
        request.reasons = if request.candidates.is_empty() {
            vec!["Explicit authoritative event needs UAC review".into()]
        } else {
            vec!["Ready work with verified effective Go".into()]
        };
    }
    request.missing_ack = now.saturating_sub(request.created) >= 600;
    Ok(Some(store.save_request(request)?))
}
#[derive(Clone, Debug)]
pub struct Mail {
    pub project: String,
    pub sequence: i64,
    pub revision: String,
    pub pane: String,
    pub id: String,
    pub text: String,
    pub attempt: usize,
    pub stop_notice: bool,
}
pub fn mail(store: &Store, project: &str, now: i64) -> Result<Option<Mail>, ApiError> {
    let Some(mut request) = store.request(project, None)? else {
        return Ok(None);
    };
    // Answer and done mail already wake the UAC. Its home view exposes the
    // pending sequence; a second dispatcher mail would duplicate that wake.
    if request.delivery == "unsent"
        && !request.events.is_empty()
        && request.events.iter().all(|e| {
            matches!(
                e.kind,
                Kind::DecisionAnswered | Kind::SentinelDone | Kind::SentinelBlocked
            )
        })
    {
        request.delivery = "existing_wake".into();
        store.save_request(request)?;
        return Ok(None);
    }
    let due = request.delivery == "unsent"
        || (request.delivery == "failed"
            && request.attempts <= RETRIES.len()
            && request.retry_at.is_some_and(|at| now >= at));
    if !due {
        return Ok(None);
    };
    request.delivery = "attempting".into();
    request.attempts += 1;
    request.retry_at = RETRIES.get(request.attempts - 1).map(|delay| now + delay);
    let mail = Mail {stop_notice: request.source_revision=="stop",attempt:request.attempts,project:project.into(),sequence:request.sequence,revision:request.revision.clone(),pane:request.owner.clone(),id:format!("steering:{project}:{}:{}",request.sequence,request.revision),text:format!("Steering review {} revision {}: {}\nRun vega uac dispatch, reread the authoritative ticket, then ack the current sequence/revision with a start or refusal reason. Inbox reads are not acknowledgments. This review request neither claims nor starts work.",request.sequence,request.revision,request.reasons.join("; "))};
    store.save_request(request)?;
    Ok(Some(mail))
}
pub fn delivered(
    store: &Store,
    project: &str,
    sequence: i64,
    revision: &str,
    attempt: usize,
    outcome: &str,
    now: i64,
) -> Result<(), ApiError> {
    if !["accepted", "failed", "unknown"].contains(&outcome) {
        return Err(error("unknown delivery evidence"));
    }
    let Some(mut request) = store.request(project, Some(sequence))? else {
        return Ok(());
    };
    if request.state != "pending" || request.revision != revision || request.attempts != attempt {
        return Ok(());
    };
    request.delivery = outcome.into();
    request.updated = now;
    store.save_request(request)?;
    Ok(())
}
pub fn limits(store: &Store, project: &str, now: i64, reserving: bool) -> Result<(), ApiError> {
    let count = store
        .dispatches(project)?
        .iter()
        .filter(|d| d.unsettled())
        .count();
    if count > CONCURRENT || store.day_starts(project, now)? > DAILY {
        return Err(error("automatic dispatch accounting invariant violated"));
    }
    if reserving && count >= CONCURRENT {
        return Err(error(
            "two automatic sentinel slots already occupied or uncertain",
        ));
    }
    if reserving && store.day_starts(project, now)? >= DAILY {
        return Err(error(
            "eight automatic starts already reserved for this UTC day",
        ));
    }
    Ok(())
}
pub fn validate_ack(ack: &Ack) -> Result<(), ApiError> {
    match ack.action.as_str() {
        "start"
            if ack.bead.as_ref().is_some_and(|s| !s.is_empty())
                && ack
                    .tier
                    .as_deref()
                    .is_some_and(|t| ["flagship", "balanced", "budget"].contains(&t))
                && ack.reason.is_none()
                && ack.dispatch.is_none() =>
        {
            Ok(())
        }
        "refuse"
            if ack.reason.as_ref().is_some_and(|s| !s.trim().is_empty())
                && ack.bead.is_none()
                && ack.tier.is_none()
                && ack.dispatch.is_none() =>
        {
            Ok(())
        }
        _ => Err(error("ack needs start + bead + tier, or refuse + reason")),
    }
}

#[cfg(test)]
#[path = "live_test.rs"]
mod tests;
