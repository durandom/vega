//! Confirmed manual actions. All calls run on a worker under Store's host lock.
use super::intent::{self, Action};
use super::store::{Event, Store};
use super::{error, open};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use vega_api::ApiError;

pub trait Beads {
    fn read(&mut self) -> Result<Vec<Value>, ApiError>;
    fn replace(&mut self, id: &str, old: &[String], new: &[String]) -> Result<(), ApiError>;
}

/// Reconcile by saved action ID, never by creating a replacement action.
/// Reads never write Beads. A failed/missing receipt keeps the previous Hold.
pub fn reconcile(store: &Store, rows: &[Value], project: &str) -> Result<Vec<Event>, ApiError> {
    let events = store.events(project)?;
    let mut seen = BTreeSet::new();
    for e in events
        .iter()
        .rev()
        .filter(|e| e.outcome != "preview" && e.outcome != "superseded")
    {
        if !seen.insert(e.plan.bead.clone()) {
            continue;
        }
        if e.outcome == "pending" {
            match rows.iter().find(|r| r["id"] == e.plan.bead) {
                Some(r) if intent::labels(r) == e.plan.new_labels => store.applied(e)?,
                Some(r) if intent::labels(r) == e.plan.old_labels => {}
                _ => store.outcome(&e.id, "conflict")?,
            }
        }
    }
    let events = store.events(project)?;
    for row in rows {
        let id = row["id"].as_str().unwrap_or("");
        let observed = intent::labels(row);
        let expected = intent::latest(&events, id)
            .map(|e| e.plan.new_labels.clone())
            .unwrap_or_default();
        if observed != expected
            && !events.iter().any(|e| {
                e.plan.bead == id
                    && e.actor == "unknown"
                    && e.outcome == "conflict"
                    && e.plan.new_labels == observed
            })
        {
            store.observed(intent::observation(project, row, rows, &events))?;
        }
    }
    let events = store.events(project)?;
    for e in events
        .iter()
        .filter(|e| e.outcome == "applied" && e.plan.action == Action::Go)
    {
        let mut retired = e.retired.clone();
        for (id, closed_at) in std::iter::once((&e.plan.bead, &e.plan.target_closed_at))
            .chain(e.plan.children.iter().map(|c| (&c.id, &c.closed_at)))
        {
            if rows
                .iter()
                .find(|r| r["id"] == *id)
                .is_none_or(|r| !open(r) || r["closed_at"] != *closed_at)
                && !retired.contains(id)
            {
                retired.push(id.clone());
            }
        }
        retired.sort();
        retired.dedup();
        if retired != e.retired {
            store.retire(e, &retired)?;
        }
    }
    store.events(project)
}
fn view(e: &Event, status: &str) -> Result<Value, ApiError> {
    let mut value =
        serde_json::to_value(&e.plan).map_err(|_| error("cannot encode steering preview"))?;
    value["kind"] = json!("SteeringPreviewV1");
    value["id"] = json!(e.id);
    value["status"] = json!(status);
    value["actor"] = json!(e.actor);
    value["label_diff"] = json!({"remove":e.plan.old_labels,"add":e.plan.new_labels});
    Ok(value)
}
pub fn preview(
    store: &Store,
    backend: &mut dyn Beads,
    project: &str,
    id: &str,
    action: Action,
) -> Result<Value, ApiError> {
    let rows = backend.read()?;
    let events = reconcile(store, &rows, project)?;
    let plan = intent::prepare(project, id, action, &rows, &events)?;
    view(&store.preview(plan)?, "preview")
}
pub fn apply(
    store: &Store,
    backend: &mut dyn Beads,
    project: &str,
    id: &str,
) -> Result<Value, ApiError> {
    let rows = backend.read()?;
    let events = reconcile(store, &rows, project)?;
    let event = events
        .iter()
        .find(|e| e.id == id)
        .ok_or_else(|| error("unknown preview; request a fresh preview"))?;
    if event.outcome == "applied" {
        return view(event, "applied");
    }
    if event.outcome == "superseded" {
        return Err(error("action was superseded; request a fresh preview"));
    }
    let without: Vec<_> = events.iter().filter(|e| e.id != id).cloned().collect();
    let current = intent::prepare(
        project,
        &event.plan.bead,
        event.plan.action,
        &rows,
        &without,
    )?;
    if event.outcome == "preview"
        && (event.plan.revision != current.revision || event.plan.children != current.children)
    {
        return view(&store.preview(current)?, "changed");
    }
    if event.outcome != "preview"
        && (event.outcome != "pending"
            || event.plan.revision != current.revision
            || event.plan.children != current.children)
    {
        return Err(error(
            "uncertain action changed; use a fresh preview to resolve it explicitly",
        ));
    }
    // Autocommit is intentional: a crash must retain pending before labels change.
    store.outcome(id, "pending")?;
    let write = backend.replace(
        &event.plan.bead,
        &event.plan.old_labels,
        &event.plan.new_labels,
    );
    let after = match backend.read() {
        Ok(rows) => rows,
        Err(_) => {
            let mut value = view(event, "pending")?;
            value["message"] =
                json!("write outcome unknown; recheck this action ID before retrying");
            return Ok(value);
        }
    };
    let labels = after
        .iter()
        .find(|r| r["id"] == event.plan.bead)
        .map(intent::labels);
    let status = if labels.as_ref() == Some(&event.plan.new_labels) {
        store.applied(event)?;
        "applied"
    } else if labels.as_ref() == Some(&event.plan.old_labels) {
        "pending"
    } else {
        store.outcome(id, "conflict")?;
        // Persist any newly observed Hold before another actor can remove it.
        reconcile(store, &after, project)?;
        "conflict"
    };
    let mut value = view(event, status)?;
    if write.is_err() && status != "applied" {
        value["message"] = json!("Beads write failed; intent remains blocked until reconciled");
    }
    Ok(value)
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
