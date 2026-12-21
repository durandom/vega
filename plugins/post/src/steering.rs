//! Manual Work steering and shared projection with a record-only preview worker.
pub mod dispatch;
mod intent;
mod operations;
mod selection;
mod store;
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::process::Command;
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

fn local_owner(project: &str) -> Result<vega_herdr::project::RepoLocation, ApiError> {
    if vega_herdr::state::project_uac_of(project)
        .is_none_or(|(_, host)| host != vega_herdr::state::post_host())
    {
        return Err(error("project owner is not this host"));
    }
    let location = vega_herdr::state::project_uac_location(project)
        .ok_or_else(|| error("no local owner checkout"))?;
    Ok(location)
}
fn command(project: &str) -> Result<Command, ApiError> {
    let location = local_owner(project)?;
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
        vega_bd_sync::bd::bd(&p, "steering-work")
    };
    command.current_dir(location.checkout);
    Ok(command)
}
struct Live<'a>(&'a str);
impl operations::Beads for Live<'_> {
    fn read(&mut self) -> Result<Vec<Value>, ApiError> {
        let out = vega_herdr::output_within(
            command(self.0)?.args(["list", "--all", "--limit", "0", "--json", "--readonly"]),
            Duration::from_secs(10),
        )
        .ok()
        .flatten()
        .filter(|o| o.status.success())
        .ok_or_else(|| error("Beads read failed"))?;
        let text = vega_plugin::unwrap_bd_envelope(&String::from_utf8_lossy(&out.stdout));
        let rows: Vec<Value> =
            serde_json::from_str(&text).map_err(|_| error("invalid Beads response"))?;
        let mut ids = BTreeSet::new();
        if rows.iter().any(|r| {
            !r.is_object()
                || r["id"]
                    .as_str()
                    .is_none_or(|id| id.is_empty() || !ids.insert(id))
        }) {
            return Err(error("invalid or duplicate Beads IDs"));
        }
        tracker(&rows)?;
        Ok(rows)
    }
    fn replace(&mut self, id: &str, old: &[String], new: &[String]) -> Result<(), ApiError> {
        if old == new {
            return Ok(());
        }
        owner_config(self.0)?;
        // Flags affect only the recorded namespace; never replace the full label set.
        let mut cmd = command(self.0)?;
        cmd.args(["update", id]);
        for label in old {
            cmd.args(["--remove-label", label]);
        }
        for label in new {
            cmd.args(["--add-label", label]);
        }
        let result = vega_herdr::output_within(&mut cmd, Duration::from_secs(10));
        result
            .ok()
            .flatten()
            .filter(|o| o.status.success())
            .map(|_| ())
            .ok_or_else(|| error("Beads label write failed or timed out"))
    }
}
fn owner_config(project: &str) -> Result<(), ApiError> {
    let cfg = vega_herdr::steering::settings(project)
        .map_err(|e| error(format!("invalid steering configuration: {e}")))?;
    if cfg.owner != vega_herdr::state::post_host() {
        return Err(error(
            "configure the matching owner in vega/steering.toml before steering",
        ));
    }
    Ok(())
}
#[cfg(test)]
fn configured_owner(
    doc: &toml_edit::DocumentMut,
    project: &str,
    host: &str,
) -> Result<(), ApiError> {
    if doc
        .get("projects")
        .and_then(|v| v.get(project))
        .and_then(|v| v.get("owner"))
        .and_then(toml_edit::Item::as_str)
        != Some(host)
    {
        return Err(error(
            "configured steering owner does not match this host's UAC checkout",
        ));
    }
    Ok(())
}
fn state_store() -> Result<store::Store, ApiError> {
    let file = vega_herdr::platform::state_home()
        .ok_or_else(|| error("no steering state directory"))?
        .join("vega/steering.sqlite");
    store::Store::open(&file)
}
pub fn get(params: &Value) -> Result<Value, ApiError> {
    use operations::Beads;
    let project = project_param(params)?;
    let _ = local_owner(project)?;
    let mut live = Live(project);
    let store = state_store()?;
    let rows = live.read()?;
    let events = operations::reconcile(&store, &rows, project)?;
    let mut value = project_board(
        project,
        &rows,
        params["bead"].as_str(),
        crate::now_ms() as u64,
        &events,
    )?;
    let unresolved: Vec<_> = events
        .iter()
        .filter(|e| matches!(e.outcome.as_str(), "pending" | "conflict"))
        .map(|e| json!({"id":e.id,"bead":e.plan.bead,"outcome":e.outcome,"actor":e.actor}))
        .collect();
    value["steering_blocked"] = json!(!unresolved.is_empty());
    value["unresolved_actions"] = json!(unresolved);
    if value["steering_blocked"] == true {
        if let Some(reasons) = value["reasons"].as_array_mut() {
            reasons.push(json!(
                "Project has unresolved steering; dispatch and landing must remain blocked"
            ));
        }
    }
    let cfg = vega_herdr::steering::settings(project).unwrap_or_default();
    let policy = owner_config(project);
    project_dispatch(
        &mut value,
        project,
        &cfg,
        policy.is_ok(),
        &store,
        crate::now_ms() as i64,
    )?;
    let available = policy.is_ok();
    value["controls_available"] = json!(available);
    if let Err(e) = policy {
        value["controls_error"] = json!(e.message);
    }
    if value["kind"] == "TicketV1" {
        value["can_steer"] = json!(available && intent::steerable(&value));
    }
    Ok(value)
}
fn project_dispatch(
    value: &mut Value,
    project: &str,
    cfg: &vega_herdr::steering::Settings,
    owner_matches: bool,
    store: &store::Store,
    now: i64,
) -> Result<(), ApiError> {
    let preview_enabled = cfg.mode == vega_herdr::steering::Mode::Preview && owner_matches;
    value["configured_mode"] = json!(cfg.mode.as_str());
    value["mode"] = json!(if preview_enabled { "preview" } else { "off" });
    value["dispatch_reason"] = json!(match cfg.mode {
        vega_herdr::steering::Mode::Live => "Live dispatch is unavailable; automation remains off",
        vega_herdr::steering::Mode::Preview if preview_enabled =>
            "Preview records only; no automatic starts",
        _ => "Automation is off",
    });
    value["dispatch_preview"] = json!(store.latest_scan(project, false)?);
    value["last_dispatch_success"] = json!(store
        .latest_scan(project, true)?
        .map(|s| s["at_ms"].clone()));
    value["next_check"] = json!(if preview_enabled {
        Some(dispatch::next_tick(project, now / 1000 + 1) * 1000)
    } else {
        None
    });
    value["dispatch_stale"] = json!(
        preview_enabled
            && value["last_dispatch_success"]
                .as_i64()
                .is_some_and(|at| now.saturating_sub(at) > 600_000)
    );
    Ok(())
}
pub fn request(method: &str, params: &Value) -> Result<Value, ApiError> {
    if method == "steering.get" {
        return get(params);
    }
    let allowed = if method == "steering.preview" {
        &["project", "bead", "action"][..]
    } else {
        &["project", "preview"][..]
    };
    let object = params
        .as_object()
        .ok_or_else(|| error("expected steering parameters"))?;
    if object.keys().any(|key| !allowed.contains(&key.as_str()))
        || allowed.iter().any(|key| {
            object
                .get(*key)
                .and_then(Value::as_str)
                .is_none_or(|s| s.is_empty())
        })
    {
        return Err(error(
            "expected project, bead and action for preview; project and preview ID for apply",
        ));
    }
    let project = params["project"]
        .as_str()
        .ok_or_else(|| error("full project ID required"))?;
    owner_config(project)?;
    // Validate ownership even if the target action is already applied.
    let _ = command(project)?;
    let store = state_store()?;
    let mut live = Live(project);
    match method {
        "steering.preview" => operations::preview(
            &store,
            &mut live,
            project,
            params["bead"].as_str().unwrap_or(""),
            intent::Action::parse(params["action"].as_str().unwrap_or(""))?,
        ),
        "steering.apply" => operations::apply(
            &store,
            &mut live,
            project,
            params["preview"].as_str().unwrap_or(""),
        ),
        _ => Err(error("unknown steering method")),
    }
}
fn tracker(rows: &[Value]) -> Result<&Value, ApiError> {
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
    Ok(tracker)
}

fn labelled(row: &Value, label: &str) -> bool {
    row["labels"]
        .as_array()
        .is_some_and(|ls| ls.iter().any(|l| l == label))
}
fn open(row: &Value) -> bool {
    row["status"] != "closed" && row["status"] != "tombstone"
}
#[cfg(test)]
fn board(project: &str, rows: &[Value], bead: Option<&str>, now: u64) -> Result<Value, ApiError> {
    project_board(project, rows, bead, now, &[])
}
fn project_board(
    project: &str,
    rows: &[Value],
    bead: Option<&str>,
    now: u64,
    events: &[store::Event],
) -> Result<Value, ApiError> {
    let revision = intent::revision(rows, events);
    let tracker = tracker(rows)?;
    let selected = selection::select(rows, events);
    let tickets: Vec<Value> = rows
        .iter()
        .map(|r| ticket(r, rows, &revision, events, &selected))
        .collect();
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
        "reasons":["Live dispatch is unavailable"],"tracker":tracker["id"],"card":card,
        "card_error":if card.is_none() {Some("Project card missing or invalid")} else {None},
        "last_successful_scan":now,"next_check":null,"decisions":decisions,"ready":ready,"active":active,"held":held,"qualified":selected.qualified}),
    )
}
fn ticket(
    row: &Value,
    rows: &[Value],
    revision: &str,
    events: &[store::Event],
    selected: &selection::Selection,
) -> Value {
    let effective = intent::effective(row, rows, events);
    let blockers = intent::blockers(row, rows);
    let mut reasons = effective.reasons;
    reasons.push("Live dispatch is unavailable".into());
    if !blockers.is_empty() {
        reasons.push("Unresolved blockers".into());
    }
    let mut t = row.clone();
    t["qualified"] = selected
        .tickets
        .get(row["id"].as_str().unwrap_or(""))
        .map(|s| s["eligible"].clone())
        .unwrap_or(json!(false));
    t["selection_reasons"] = selected
        .tickets
        .get(row["id"].as_str().unwrap_or(""))
        .map(|s| s["reasons"].clone())
        .unwrap_or(json!(["Unknown ticket"]));
    t["schema"] = json!(1);
    t["kind"] = json!("TicketV1");
    t["revision"] = json!(revision);
    t["mode"] = json!("off");
    t["effective_intent"] = json!(effective.value);
    t["intent_source"] = json!(effective.source);
    t["conflicts"] = json!(effective.conflicts);
    t["checkpoint_pending"] = json!(effective.checkpoint_pending);
    t["can_steer"] = json!(intent::steerable(row));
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
    #[test]
    fn steering_owner_configuration_requires_an_exact_project_and_host() {
        let doc = "[projects.\"full/project\"]\nowner = \"owner-host\"\nmode = \"off\"\n"
            .parse::<toml_edit::DocumentMut>()
            .unwrap();
        assert!(configured_owner(&doc, "full/project", "owner-host").is_ok());
        assert!(configured_owner(&doc, "full/project", "other-host").is_err());
        assert!(configured_owner(&doc, "other/project", "owner-host").is_err());
    }
    #[test]
    fn dispatcher_projection_keeps_live_off_and_staleness_at_ten_minutes() {
        use vega_herdr::steering::{Mode, Settings};
        let store = store::Store::memory();
        let project = "host/project";
        let mut v = json!({});
        let mut cfg = Settings {
            owner: "host".into(),
            mode: Mode::Preview,
        };
        project_dispatch(&mut v, project, &cfg, true, &store, 1_000_000).unwrap();
        assert_eq!(v["mode"], "preview");
        assert_eq!(v["configured_mode"], "preview");
        assert!(v["last_dispatch_success"].is_null());
        assert!(v["dispatch_preview"].is_null());
        assert_eq!(v["dispatch_stale"], false);
        assert_eq!(v["next_check"], dispatch::next_tick(project, 1001) * 1000);
        let event = vega_herdr::steering::Signal::now(
            project,
            vega_herdr::steering::Kind::Tick,
            "tick",
            "projection",
        );
        dispatch::record(
            Mode::Preview,
            &store,
            project,
            vec![event],
            1000,
            &mut || Ok(vec![]),
        )
        .unwrap();
        for (now, stale) in [(1_600_000, false), (1_600_001, true)] {
            project_dispatch(&mut v, project, &cfg, true, &store, now).unwrap();
            assert_eq!(v["last_dispatch_success"], 1_000_000);
            assert_eq!(v["dispatch_preview"]["at_ms"], 1_000_000);
            assert_eq!(v["dispatch_stale"], stale);
        }
        for mode in [Mode::Off, Mode::Live, Mode::Preview] {
            cfg.mode = mode;
            project_dispatch(
                &mut v,
                project,
                &cfg,
                mode != Mode::Preview,
                &store,
                2_000_000,
            )
            .unwrap();
            assert_eq!(v["configured_mode"], mode.as_str());
            assert_eq!(v["mode"], "off");
            assert!(v["next_check"].is_null());
            assert_eq!(v["dispatch_stale"], false);
            if mode == Mode::Live {
                assert_eq!(
                    v["dispatch_reason"],
                    "Live dispatch is unavailable; automation remains off"
                );
            } else {
                assert_eq!(v["dispatch_reason"], "Automation is off");
            }
        }
    }
}
