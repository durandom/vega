//! Slice one is a read path only. No labels, claims, mail or models are written.
use serde_json::{json, Value};
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::time::Duration;
use vega_api::ApiError;

fn error(message: impl Into<String>) -> ApiError {
    ApiError {
        code: "steering_unavailable".into(),
        message: message.into(),
        hint: "check the owner checkout, vega bd status and the one open uac-tracker epic".into(),
    }
}

fn project_param(params: &Value) -> Result<&str, ApiError> {
    let project = params["project"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| error("full project ID required"))?;
    if params
        .as_object()
        .is_none_or(|m| m.keys().any(|k| k != "project" && k != "bead"))
        || params
            .get("bead")
            .is_some_and(|b| b.as_str().is_none_or(|s| s.is_empty()))
    {
        return Err(error("expected project and optional bead ID"));
    }
    Ok(project)
}

pub fn get(params: &Value) -> Result<Value, ApiError> {
    let project = project_param(params)?;
    if vega_herdr::state::project_uac_of(project)
        .is_none_or(|(_, host)| host != vega_herdr::state::post_host())
    {
        return Err(error("project owner is not this host"));
    }
    let location = vega_herdr::state::project_uac_location(project)
        .ok_or_else(|| error("no local owner checkout"))?;
    let here = vega_herdr::project::resolve(&location.checkout, &vega_herdr::state::post_host())
        .map_err(|_| error("cannot validate checkout"))?;
    if here.id.as_str() != project || here.location.common_dir != location.common_dir {
        return Err(error("owner checkout identity changed"));
    }
    let mut command = if vega_herdr::service_config::central_bd_path().is_some() {
        crate::central_reads::command()
    } else {
        let p = vega_bd_sync::store::project(project, &location.common_dir)
            .ok_or_else(|| error("Beads checkout is not registered"))?;
        let state = vega_bd_sync::store::state(project, &location.common_dir);
        if state.label(&p) != "ok" {
            return Err(error("Beads sync is unhealthy"));
        }
        vega_bd_sync::bd::bd(&p, "steering-read")
    };
    let out = vega_herdr::output_within(
        command.current_dir(&location.checkout).args([
            "list",
            "--all",
            "--limit",
            "0",
            "--json",
            "--readonly",
        ]),
        Duration::from_secs(10),
    )
    .ok()
    .flatten()
    .filter(|o| o.status.success())
    .ok_or_else(|| error("Beads read failed"))?;
    let text = vega_plugin::unwrap_bd_envelope(&String::from_utf8_lossy(&out.stdout));
    let rows: Vec<Value> =
        serde_json::from_str(&text).map_err(|_| error("invalid Beads response"))?;
    board(
        project,
        &rows,
        params["bead"].as_str(),
        crate::now_ms() as u64,
    )
}

fn labelled(row: &Value, label: &str) -> bool {
    row["labels"]
        .as_array()
        .is_some_and(|ls| ls.iter().any(|l| l == label))
}
fn open(row: &Value) -> bool {
    row["status"] != "closed" && row["status"] != "tombstone"
}
fn board(project: &str, rows: &[Value], bead: Option<&str>, now: u64) -> Result<Value, ApiError> {
    // Revision detects changes within this build; it is not a cross-release identity.
    let mut hash = DefaultHasher::new();
    serde_json::to_string(rows)
        .unwrap_or_default()
        .hash(&mut hash);
    let revision = format!("{:016x}", hash.finish());
    let trackers: Vec<_> = rows
        .iter()
        .filter(|r| open(r) && r["issue_type"] == "epic" && labelled(r, "uac-tracker"))
        .collect();
    let [tracker] = trackers.as_slice() else {
        return Err(error(format!(
            "expected one open tracker, found {}",
            trackers.len()
        )));
    };
    let tickets: Vec<Value> = rows.iter().map(|r| ticket(r, rows, &revision)).collect();
    if let Some(id) = bead {
        return tickets
            .into_iter()
            .find(|r| r["id"] == id)
            .ok_or_else(|| error("unknown bead ID"));
    }
    let mut decisions = vec![];
    let mut ready = vec![];
    let mut active = vec![];
    let mut held = vec![];
    for (row, t) in rows.iter().zip(tickets) {
        if !open(row) || labelled(row, "uac-tracker") {
            continue;
        }
        if labelled(row, "slayer-decision") {
            decisions.push(t);
        } else if t["effective_intent"] == "hold" || t["effective_intent"] == "conflict" {
            held.push(t);
        } else if row["status"] == "in_progress"
            || row["assignee"].as_str().is_some_and(|s| !s.is_empty())
        {
            active.push(t);
        } else if row["issue_type"] != "epic"
            && row["status"] == "open"
            && t["blockers"].as_array().is_some_and(Vec::is_empty)
        {
            ready.push(t);
        }
    }
    let card = tracker["metadata"]["vega_card"].clone();
    let card = serde_json::from_value::<vega_api::ProjectCardV1>(card)
        .ok()
        .filter(|c| c.schema == 1);
    Ok(
        json!({"schema":1,"kind":"BoardV1","project":project,"revision":revision,"mode":"off",
        "reasons":["Read-only slice; dispatch is disabled"],"tracker":tracker["id"],"card":card,
        "card_error":if card.is_none() {Some("Project card missing or invalid")} else {None},
        "last_successful_scan":now,"next_check":null,"decisions":decisions,"ready":ready,"active":active,"held":held}),
    )
}
fn ticket(row: &Value, rows: &[Value], revision: &str) -> Value {
    let mut ancestors = vec![row];
    let mut visited = vec![];
    let mut current = row;
    // Parent-child dependencies point from a child to its parent.
    loop {
        let parent = current["dependencies"]
            .as_array()
            .and_then(|ds| ds.iter().find(|d| d["type"] == "parent-child"))
            .and_then(|d| d["depends_on_id"].as_str());
        let Some(id) = parent else { break };
        if visited.contains(&id) {
            break;
        }
        visited.push(id);
        let Some(p) = rows.iter().find(|r| r["id"] == id) else {
            break;
        };
        ancestors.push(p);
        current = p;
    }
    let hold = ancestors.iter().find(|r| labelled(r, "steer:hold"));
    let conflict = ancestors
        .iter()
        .any(|r| labelled(r, "steer:go") && labelled(r, "steer:hold"))
        || row["labels"].as_array().is_some_and(|ls| {
            ls.iter()
                .filter_map(Value::as_str)
                .any(|l| l.starts_with("steer:") && l != "steer:go" && l != "steer:hold")
        });
    let blockers: Vec<Value> = row["dependencies"]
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
        .collect();
    let mut reasons = vec!["Dispatch disabled in read-only slice"];
    if hold.is_some() {
        reasons.push("Direct or inherited Hold");
    }
    if conflict {
        reasons.push("Conflicting steering labels");
    }
    if labelled(row, "steer:go") {
        reasons.push("Go label is unverified in this read-only slice");
    }
    if !blockers.is_empty() {
        reasons.push("Unresolved blockers");
    }
    let mut t = row.clone();
    t["schema"] = json!(1);
    t["kind"] = json!("TicketV1");
    t["revision"] = json!(revision);
    t["mode"] = json!("off");
    t["effective_intent"] = json!(if hold.is_some() {
        "hold"
    } else if conflict {
        "conflict"
    } else {
        "unknown"
    });
    t["intent_source"] = hold.map(|r| r["id"].clone()).unwrap_or(json!("unknown"));
    t["blockers"] = json!(blockers);
    t["reasons"] = json!(reasons);
    t["owner"] = row["assignee"]
        .as_str()
        .filter(|s| !s.is_empty())
        .unwrap_or("unknown")
        .into();
    for field in [
        "branch",
        "head",
        "last_action",
        "gate_verdict",
        "tested_sha",
    ] {
        t[field] = json!("unknown");
    }
    t
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reads_preserve_card_cursor_and_separate_holds() {
        let rows = vec![
            json!({"id":"tracker","issue_type":"epic","status":"open","labels":["uac-tracker"],"metadata":{"last_status":"untouched"}}),
            json!({"id":"ready","status":"open","issue_type":"task"}),
            json!({"id":"held","status":"open","labels":["steer:hold"]}),
            json!({"id":"decision","status":"open","labels":["slayer-decision"]}),
        ];
        let before = rows.clone();
        for now in [10, 20] {
            let b = board("full/project", &rows, None, now).unwrap();
            assert_eq!(b["ready"][0]["id"], "ready");
            assert_eq!(b["held"][0]["id"], "held");
            assert_eq!(b["decisions"][0]["id"], "decision");
            assert_eq!(b["mode"], "off");
        }
        assert_eq!(rows, before);
        assert_eq!(
            board("full/project", &rows, Some("tracker"), 30).unwrap()["metadata"]["last_status"],
            "untouched"
        );
        assert!(board("p", &[], None, 0).is_err());
    }
    #[test]
    fn holds_inherit_and_blocked_work_remains_addressable() {
        let rows = vec![
            json!({"id":"tracker","issue_type":"epic","status":"open","labels":["uac-tracker"],"metadata":{"last_status":"cursor", "vega_card":{"schema":1,"eli5":"Simple","tldr":"Summary","evidence":"vega-bead:parent","next_decision":"None","editor":"uac","edited_at":"2026-01-01T00:00:00Z"}}}),
            json!({"id":"parent","issue_type":"epic","status":"open","labels":["steer:hold"]}),
            json!({"id":"child","issue_type":"task","status":"open","labels":["steer:go"],"dependencies":[{"type":"parent-child","depends_on_id":"parent"}]}),
            json!({"id":"blocked","issue_type":"task","status":"open","dependencies":[{"type":"blocks","depends_on_id":"missing"}]}),
            json!({"id":"worker","status":"in_progress","assignee":"host/worker"}),
            json!({"id":"closed","status":"closed"}),
        ];
        let first = board("project", &rows, None, 10).unwrap();
        let second = board("project", &rows, None, 20).unwrap();
        assert_eq!(first["card"], second["card"]);
        assert_eq!(first["revision"], second["revision"]);
        assert_eq!(second["card"]["edited_at"], "2026-01-01T00:00:00Z");
        assert_eq!(second["active"][0]["id"], "worker");
        assert!(second["ready"].as_array().unwrap().is_empty());
        let child = board("project", &rows, Some("child"), 30).unwrap();
        assert_eq!(child["effective_intent"], "hold");
        assert_eq!(child["intent_source"], "parent");
        let blocked = board("project", &rows, Some("blocked"), 30).unwrap();
        assert_eq!(blocked["blockers"], json!(["missing"]));
        let mut duplicate = rows.clone();
        duplicate.push(rows[0].clone());
        assert!(board("project", &duplicate, None, 30).is_err());
    }
    #[test]
    fn params_reject_unknown_keys_and_invalid_values_before_any_read() {
        for p in [
            json!({}),
            json!([]),
            json!({"project":""}),
            json!({"project":7}),
            json!({"project":"p","bead":""}),
            json!({"project":"p","bead":null}),
            json!({"project":"p","extra":true}),
        ] {
            assert_eq!(project_param(&p).unwrap_err().code, "steering_unavailable");
        }
        assert_eq!(
            project_param(&json!({"project":"full/project","bead":"id"})).unwrap(),
            "full/project"
        );
    }
}
