//! Shared projection and confirmation rules. Labels authorize nothing without a receipt.
use super::store::Event;
use super::{error, labelled, open};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use vega_api::ApiError;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Action {
    Go,
    Hold,
    Clear,
}
impl Action {
    pub fn parse(value: &str) -> Result<Self, ApiError> {
        match value {
            "go" => Ok(Self::Go),
            "hold" => Ok(Self::Hold),
            "clear" => Ok(Self::Clear),
            _ => Err(error("action must be go, hold or clear")),
        }
    }
    pub fn labels(self) -> Vec<String> {
        match self {
            Self::Go => vec!["steer:go".into()],
            Self::Hold => vec!["steer:hold".into()],
            Self::Clear => vec![],
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Grant {
    pub id: String,
    pub closed_at: Value,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Plan {
    pub schema: u32,
    pub project: String,
    pub bead: String,
    pub action: Action,
    pub revision: String,
    pub target_closed_at: Value,
    pub old_labels: Vec<String>,
    pub new_labels: Vec<String>,
    pub children: Vec<Grant>,
    pub exclusions: Vec<Value>,
    pub batch_exclusions: Vec<String>,
    pub blockers: Vec<Value>,
    pub running_workers: Vec<Value>,
    pub reemerging_go: Vec<Value>,
    #[serde(default)]
    pub unresolved_actions: Vec<Value>,
}
#[derive(Clone, Debug, Default)]
pub struct Intent {
    pub value: String,
    pub source: String,
    pub reasons: Vec<String>,
    pub conflicts: Vec<String>,
    pub checkpoint_pending: bool,
}

pub fn labels(row: &Value) -> Vec<String> {
    let mut labels: Vec<_> = row["labels"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|s| s.starts_with("steer:"))
        .map(str::to_owned)
        .collect();
    labels.sort();
    labels.dedup();
    labels
}
pub fn steerable(row: &Value) -> bool {
    open(row)
        && matches!(
            row["issue_type"].as_str(),
            Some("task" | "bug" | "feature" | "chore" | "epic")
        )
        && !labelled(row, "uac-tracker")
        && !labelled(row, "slayer-decision")
}
fn parent(row: &Value) -> Option<&str> {
    row["dependencies"]
        .as_array()
        .and_then(|ds| ds.iter().find(|d| d["type"] == "parent-child"))
        .and_then(|d| d["depends_on_id"].as_str())
        .or_else(|| row["parent"].as_str())
}
pub fn ancestors<'a>(row: &'a Value, rows: &'a [Value]) -> Vec<&'a str> {
    let mut out = vec![];
    let mut current = row;
    while let Some(p) = parent(current) {
        if out.contains(&p) {
            break;
        }
        out.push(p);
        let Some(next) = rows.iter().find(|r| r["id"] == p) else {
            break;
        };
        current = next;
    }
    out
}
pub fn latest<'a>(events: &'a [Event], id: &str) -> Option<&'a Event> {
    events
        .iter()
        .rev()
        .find(|e| e.plan.bead == id && e.outcome == "applied")
}
fn unresolved(e: &Event) -> bool {
    matches!(e.outcome.as_str(), "pending" | "conflict")
}
pub fn revision(rows: &[Value], events: &[Event]) -> String {
    let sorted: BTreeMap<_, _> = rows
        .iter()
        .filter_map(|r| Some((r["id"].as_str()?, r)))
        .collect();
    let state: Vec<_> = events
        .iter()
        .filter(|e| e.outcome != "preview" && e.outcome != "superseded")
        .collect();
    // Stable across restarts/releases; clocks and unconfirmed previews are excluded.
    let bytes = serde_json::to_vec(&(sorted, state)).unwrap_or_default();
    format!("{:x}", Sha256::digest(bytes))
}
fn grant_live(e: &Event, id: &str, row: &Value) -> bool {
    !e.retired.iter().any(|r| r == id || r == &e.plan.bead)
        && open(row)
        && if id == e.plan.bead {
            e.plan.target_closed_at == row["closed_at"]
        } else {
            e.plan
                .children
                .iter()
                .find(|c| c.id == id)
                .is_some_and(|c| c.closed_at == row["closed_at"])
        }
}

pub fn effective(row: &Value, rows: &[Value], events: &[Event]) -> Intent {
    let id = row["id"].as_str().unwrap_or("");
    let mut lineage = ancestors(row, rows);
    lineage.insert(0, id);
    let mut out = Intent {
        value: "unknown".into(),
        source: "unknown".into(),
        ..Default::default()
    };
    let mut hold = None;
    for id in &lineage {
        let current = rows.iter().find(|r| r["id"] == *id);
        let observed = current.map(labels).unwrap_or_default();
        let applied = latest(events, id);
        let expected = applied
            .map(|e| e.plan.new_labels.clone())
            .unwrap_or_default();
        if observed != expected
            || observed
                .iter()
                .any(|l| l != "steer:go" && l != "steer:hold")
            || observed.len() > 1
        {
            out.conflicts.push(format!(
                "{id}: steering labels do not match an applied event"
            ));
        }
        if observed.iter().any(|l| l == "steer:hold") || expected.iter().any(|l| l == "steer:hold")
        {
            hold = Some((*id).to_owned());
        }
        for e in events
            .iter()
            .filter(|e| e.plan.bead == *id && unresolved(e))
        {
            out.conflicts
                .push(format!("{id}: action {} is {}", e.id, e.outcome));
            if e.plan
                .old_labels
                .iter()
                .chain(&e.plan.new_labels)
                .any(|l| l == "steer:hold")
            {
                hold = Some((*id).to_owned());
            }
        }
    }
    if let Some(source) = hold {
        out.value = "hold".into();
        out.source = source;
        out.checkpoint_pending = row["status"] == "in_progress"
            || row["assignee"].as_str().is_some_and(|s| !s.is_empty());
        out.reasons.push(
            if out.checkpoint_pending {
                "Hold; worker checkpoint pending"
            } else {
                "Direct or inherited Hold"
            }
            .into(),
        );
    } else if !out.conflicts.is_empty() {
        out.value = "conflict".into();
    } else if open(row) {
        let direct = latest(events, id);
        if let Some(e) = direct.filter(|e| e.plan.action == Action::Go) {
            if grant_live(e, id, row) {
                out.value = "go".into();
                out.source = id.into();
            }
        }
        if out.value != "go" {
            // Epic Go is a recorded membership set, not a live traversal.
            for e in events.iter().rev().filter(|e| {
                e.outcome == "applied"
                    && e.plan.action == Action::Go
                    && e.plan.bead != id
                    && e.plan.children.iter().any(|c| c.id == id)
            }) {
                if latest(events, &e.plan.bead).is_none_or(|last| last.id != e.id) {
                    continue;
                }
                if direct.is_some_and(|d| d.plan.action == Action::Go && e.seq <= d.seq) {
                    continue;
                }
                let batch = rows.iter().find(|r| r["id"] == e.plan.bead);
                if batch.is_none_or(|r| !open(r) || labels(r) != e.plan.new_labels) {
                    out.conflicts.push(format!(
                        "{}: batch labels do not match its event",
                        e.plan.bead
                    ));
                    continue;
                }
                if events
                    .iter()
                    .any(|other| other.plan.bead == e.plan.bead && unresolved(other))
                {
                    out.conflicts
                        .push(format!("{}: batch has an unfinished action", e.plan.bead));
                    continue;
                }
                if direct.is_some_and(|d| {
                    d.plan.action == Action::Clear && d.plan.batch_exclusions.contains(&e.id)
                }) {
                    continue;
                }
                if grant_live(e, id, row) {
                    out.value = "go".into();
                    out.source = e.plan.bead.clone();
                    break;
                }
            }
        }
    }
    if !out.conflicts.is_empty() && out.value != "hold" {
        out.value = "conflict".into();
    }
    if out.value == "unknown" {
        out.reasons.push("Awaiting Go or manual triage".into());
    }
    out.reasons.extend(out.conflicts.clone());
    out
}
pub fn blockers(row: &Value, rows: &[Value]) -> Vec<Value> {
    row["dependencies"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|d| d["type"] == "blocks")
        .filter(|d| {
            rows.iter()
                .find(|r| r["id"] == d["depends_on_id"])
                .is_none_or(open)
        })
        .map(|d| d["depends_on_id"].clone())
        .collect()
}
pub fn prepare(
    project: &str,
    id: &str,
    action: Action,
    rows: &[Value],
    events: &[Event],
) -> Result<Plan, ApiError> {
    let target = rows
        .iter()
        .find(|r| r["id"] == id)
        .ok_or_else(|| error("unknown steering target"))?;
    if !steerable(target) {
        return Err(error(
            "only open tasks and epics can be steered; trackers and decisions are excluded",
        ));
    }
    let mut children = vec![];
    let mut exclusions = vec![];
    if target["issue_type"] == "epic" {
        for r in rows {
            let is_child = if action == Action::Go {
                parent(r) == Some(id)
            } else {
                ancestors(r, rows).contains(&id)
            };
            if !is_child {
                continue;
            }
            if action == Action::Go && (!steerable(r) || r["issue_type"] == "epic") {
                exclusions.push(
                    json!({"id":r["id"],"reason":"closed, nested epic, tracker or decision"}),
                );
            } else if let Some(child) = r["id"].as_str() {
                children.push(Grant {
                    id: child.into(),
                    closed_at: r["closed_at"].clone(),
                });
            }
        }
    }
    if action == Action::Clear && target["issue_type"] == "epic" {
        if let Some(batch) = latest(events, id).filter(|e| e.plan.action == Action::Go) {
            for member in &batch.plan.children {
                if !children.iter().any(|c| c.id == member.id) {
                    children.push(Grant {
                        id: member.id.clone(),
                        closed_at: rows
                            .iter()
                            .find(|r| r["id"] == member.id)
                            .map(|r| r["closed_at"].clone())
                            .unwrap_or_else(|| member.closed_at.clone()),
                    });
                }
            }
        }
    }
    children.sort_by(|a, b| a.id.cmp(&b.id));
    exclusions.sort_by_key(|r| r["id"].as_str().unwrap_or("").to_string());
    let batch_exclusions = if action == Action::Clear {
        events
            .iter()
            .filter(|e| {
                e.outcome == "applied"
                    && e.plan.action == Action::Go
                    && e.plan.bead != id
                    && e.plan.children.iter().any(|c| c.id == id)
            })
            .map(|e| e.id.clone())
            .collect()
    } else {
        vec![]
    };
    let affected: BTreeSet<_> = children
        .iter()
        .map(|c| c.id.clone())
        .chain(std::iter::once(id.to_owned()))
        .collect();
    let mut plan = Plan {
        schema: 1,
        project: project.into(),
        bead: id.into(),
        action,
        revision: revision(rows, events),
        target_closed_at: target["closed_at"].clone(),
        old_labels: labels(target),
        new_labels: action.labels(),
        children,
        exclusions,
        batch_exclusions,
        blockers: rows
            .iter()
            .filter(|r| affected.contains(r["id"].as_str().unwrap_or("")))
            .filter_map(|r| {
                let b = blockers(r, rows);
                (!b.is_empty()).then(|| json!({"id":r["id"],"blockers":b}))
            })
            .collect(),
        running_workers: rows
            .iter()
            .filter(|r| {
                affected.contains(r["id"].as_str().unwrap_or(""))
                    && (r["status"] == "in_progress"
                        || r["assignee"].as_str().is_some_and(|s| !s.is_empty()))
            })
            .map(|r| json!({"id":r["id"],"owner":r["assignee"],"status":r["status"]}))
            .collect(),
        reemerging_go: vec![],
        unresolved_actions: events
            .iter()
            .filter(|e| unresolved(e))
            .map(|e| json!({"id":e.id,"bead":e.plan.bead,"outcome":e.outcome,"actor":e.actor}))
            .collect(),
    };
    let mut future_rows = rows.to_vec();
    if let Some(r) = future_rows.iter_mut().find(|r| r["id"] == id) {
        replace_labels(r, &plan.new_labels);
    }
    let mut future = events.to_vec();
    future.retain(|e| e.plan.bead != id || !unresolved(e));
    future.push(Event {
        id: "preview".into(),
        seq: i64::MAX,
        at: String::new(),
        actor: "Slayer via Work".into(),
        outcome: "applied".into(),
        plan: plan.clone(),
        retired: vec![],
    });
    plan.reemerging_go = rows
        .iter()
        .filter(|r| r["id"] != id && effective(r, rows, events).value != "go")
        .filter_map(|r| {
            let after = effective(r, &future_rows, &future);
            (after.value == "go").then(|| json!({"id":r["id"],"source":after.source}))
        })
        .collect();
    Ok(plan)
}
pub fn observation(project: &str, row: &Value, rows: &[Value], events: &[Event]) -> Plan {
    let id = row["id"].as_str().unwrap_or("");
    let actual = labels(row);
    let action = if actual.iter().any(|l| l == "steer:hold") {
        Action::Hold
    } else if actual.iter().any(|l| l == "steer:go") {
        Action::Go
    } else {
        Action::Clear
    };
    Plan {
        schema: 1,
        project: project.into(),
        bead: id.into(),
        action,
        revision: revision(rows, events),
        target_closed_at: row["closed_at"].clone(),
        old_labels: latest(events, id)
            .map(|e| e.plan.new_labels.clone())
            .unwrap_or_default(),
        new_labels: actual,
        children: vec![],
        exclusions: vec![],
        batch_exclusions: vec![],
        blockers: vec![],
        running_workers: vec![],
        reemerging_go: vec![],
        unresolved_actions: vec![],
    }
}
pub fn replace_labels(row: &mut Value, new: &[String]) {
    let keep: Vec<_> = row["labels"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|v| v.as_str().is_none_or(|s| !s.starts_with("steer:")))
        .cloned()
        .chain(new.iter().map(|s| json!(s)))
        .collect();
    row["labels"] = json!(keep);
}
