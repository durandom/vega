//! One conservative qualification function shared by Work and preview scans.
use super::{intent, store::Event};
use serde_json::{json, Value};
use std::collections::BTreeMap;
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Selection {
    pub qualified: Vec<String>,
    pub tickets: BTreeMap<String, Value>,
}
fn created(row: &Value) -> Option<i128> {
    time::OffsetDateTime::parse(
        row["created_at"].as_str()?,
        &time::format_description::well_known::Rfc3339,
    )
    .ok()
    .map(|t| t.unix_timestamp_nanos())
}
pub fn select(rows: &[Value], events: &[Event]) -> Selection {
    let blocked = events
        .iter()
        .any(|e| matches!(e.outcome.as_str(), "pending" | "conflict"));
    let mut qualified: Vec<String> = vec![];
    let mut tickets = BTreeMap::new();
    for r in rows {
        let Some(id) = r["id"].as_str() else { continue };
        if !super::open(r) {
            tickets.insert(
                id.into(),
                json!({"eligible":false,"reasons":["Status is not open"]}),
            );
            continue;
        }
        let intent = intent::effective(r, rows, events);
        let mut reasons = intent.reasons;
        if blocked {
            reasons.push("Project has unresolved steering".into());
        }
        if r["status"] != "open" {
            reasons.push("Status is not open".into());
        }
        if r["assignee"].as_str().is_some_and(|s| !s.is_empty()) {
            reasons.push("Already owned".into());
        }
        if !intent::steerable(r) || r["issue_type"] == "epic" {
            reasons.push("Not a runnable task".into());
        }
        if !intent::blockers(r, rows).is_empty() {
            reasons.push("Unresolved blockers".into());
        }
        if intent.value != "go" {
            reasons.push("No effective Go".into());
        }
        if r["priority"].as_u64().is_none_or(|p| p > 4) {
            reasons.push("Priority unknown".into());
        }
        if created(r).is_none() {
            reasons.push("Creation time unknown".into());
        }
        let eligible = reasons.is_empty();
        if eligible {
            qualified.push(id.into());
        }
        tickets.insert(id.into(), json!({"eligible":eligible,"reasons":reasons}));
    }
    qualified.sort_by(|a, b| {
        let row = |id: &str| rows.iter().find(|r| r["id"] == id);
        let key = |id: &str| {
            row(id).map(|r| {
                (
                    r["priority"].as_u64().unwrap_or(5),
                    created(r).unwrap_or(i128::MAX),
                    id.to_owned(),
                )
            })
        };
        key(a).cmp(&key(b))
    });
    Selection { qualified, tickets }
}
