//! Owner socket boundary for UAC requests and mux/landing guards.
use super::{
    error, intent, live,
    live_store::{Ack, Dispatch, Request},
    operations,
    store::Store,
};
use serde_json::{json, Value};
use vega_api::ApiError;
use vega_herdr::{state, steering::Mode};

fn text<'a>(p: &'a Value, key: &str) -> Result<&'a str, ApiError> {
    p[key]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| error(format!("nonempty {key} required")))
}
fn current_uac(project: &str, caller: &Value) -> Result<String, ApiError> {
    let (pane, host) =
        state::project_uac_of(project).ok_or_else(|| error("no current project UAC"))?;
    if host != state::post_host()
        || caller["host"] != host
        || caller["pane"]
            .as_str()
            .is_none_or(|p| crate::terminals::bare(p) != crate::terminals::bare(&pane))
    {
        return Err(error(
            "only the current owner UAC may acknowledge or control dispatch",
        ));
    }
    Ok(pane)
}
fn can_resume(project: &str, dispatch: &Dispatch, caller: &Value) -> Result<(), ApiError> {
    if current_uac(project, caller).is_ok() {
        return Ok(());
    }
    let child = dispatch.pane.as_deref().is_some_and(|pane| {
        let same = caller["pane"]
            .as_str()
            .and_then(vega_herdr::mux::TerminalId::parse)
            .zip(vega_herdr::mux::TerminalId::parse(pane))
            .is_some_and(|(a, b)| a.backend == b.backend && a.id == b.id);
        same && caller["host"]
            == dispatch
                .machine
                .as_deref()
                .unwrap_or(state::post_host().as_str())
    });
    if child {
        Ok(())
    } else {
        Err(error("resume caller does not own this dispatch"))
    }
}
fn live_mode(store: &Store, project: &str) -> Result<(), ApiError> {
    if let Some(reason) = store.stopped(project)? {
        return Err(error(format!("automation stopped: {reason}")));
    }
    if vega_herdr::steering::settings(project)
        .map_err(|e| error(e.to_string()))?
        .mode
        != Mode::Live
    {
        return Err(error(
            "live dispatch is off; only the UAC enables it after the preview pilot",
        ));
    }
    Ok(())
}
pub fn kill(
    store: &Store,
    project: &str,
    owner: &str,
    reason: &str,
    now: i64,
) -> Result<(), ApiError> {
    store.stop(project, reason, now)?;
    if let Err(e) = vega_herdr::steering::force_off(project) {
        crate::log(&format!(
            "steering {project}: database stop is durable; config off write failed: {e}"
        ));
    }
    ensure_stop_request(store, project, owner, now)
}
pub fn ensure_stop_request(
    store: &Store,
    project: &str,
    owner: &str,
    now: i64,
) -> Result<(), ApiError> {
    let Some(reason) = store.stopped(project)? else {
        return Ok(());
    };
    if store.stop_sequence(project)?.is_some() {
        return Ok(());
    };
    if let Some(mut pending) = store.request(project, None)? {
        if pending.source_revision == "stop" {
            return store.set_stop_sequence(project, pending.sequence);
        }
        pending.state = "withdrawn".into();
        pending.updated = now;
        store.save_request(pending)?;
    }
    let request=store.save_request(Request {sequence:0,project:project.into(),revision:nuid::next().to_string(),state:"pending".into(),owner:owner.into(),candidates:vec![],reasons:vec![format!("Automation stopped: {reason}. Preserve claims and inspect dispatch receipts before resetting.")],events:vec![],source_revision:"stop".into(),admission:Value::Null,created:now,updated:now,delivery:"unsent".into(),attempts:0,retry_at:None,missing_ack:false,ack:None})?;
    store.set_stop_sequence(project, request.sequence)
}
pub fn request(method: &str, params: &Value) -> Result<Value, ApiError> {
    let project = text(params, "project")?;
    let allowed: &[&str] = match method {
        "steering.dispatch" => &["project"],
        "steering.ack" => &["project", "caller", "sequence", "revision", "ack"],
        "steering.stop" | "steering.reset" => &["project", "caller", "reason"],
        _ => &[
            "project", "bead", "dispatch", "phase", "caller", "tier", "name", "machine", "branch",
            "pane", "nonce", "result",
        ],
    };
    if params
        .as_object()
        .is_none_or(|m| m.keys().any(|k| !allowed.contains(&k.as_str())))
    {
        return Err(error("unknown dispatch parameter"));
    }
    super::owner_config(project)?;
    let location = super::local_owner(project)?;
    let now = vega_ci_watch::unix_now();
    if method == "steering.dispatch" {
        return super::state_store()?.live_view(project, now);
    }
    if matches!(method, "steering.stop" | "steering.reset") {
        let owner = current_uac(project, &params["caller"])?;
        let reason = text(params, "reason")?;
        let store = super::state_store()?;
        if method == "steering.stop" {
            kill(&store, project, &owner, reason, now)?;
        } else {
            if vega_herdr::steering::settings(project)
                .map_err(|e| error(e.to_string()))?
                .mode
                != Mode::Off
            {
                return Err(error(
                    "set mode off before resetting the stop latch; reset does not enable live",
                ));
            }
            if let Some(mut pending) = store.request(project, None)? {
                if pending.source_revision == "stop" {
                    pending.state = "acknowledged".into();
                    pending.updated = now;
                    pending.ack = Some(Ack {
                        action: "refuse".into(),
                        bead: None,
                        tier: None,
                        reason: Some(reason.into()),
                        dispatch: None,
                    });
                    store.save_request(pending)?;
                }
            }
            store.reset_stop(project, reason, now)?;
        }
        return store.live_view(project, now);
    }
    if method == "steering.ack" {
        let owner = current_uac(project, &params["caller"])?;
        let sequence = params["sequence"]
            .as_i64()
            .filter(|s| *s > 0)
            .ok_or_else(|| error("positive request sequence required"))?;
        let revision = text(params, "revision")?;
        let ack: Ack = serde_json::from_value(params["ack"].clone())
            .map_err(|_| error("invalid acknowledgment action"))?;
        live::validate_ack(&ack)?;
        // A replay only returns the original receipt; it never reclaims/restarts.
        {
            let store = super::state_store()?;
            let old = store
                .request(project, Some(sequence))?
                .ok_or_else(|| error("unknown request sequence"))?;
            if old.owner != owner {
                return Err(error(
                    "request belongs to an earlier UAC; wait for its current revision",
                ));
            }
            if old.revision == revision && old.ack.as_ref().is_some_and(|a| a.same_action(&ack)) {
                return Ok(
                    json!({"schema":1,"sequence":sequence,"revision":revision,"ack":old.ack,"replay":true}),
                );
            }
            if ack.action == "refuse" {
                let saved = store.acknowledge(project, sequence, revision, ack, now)?;
                return Ok(
                    json!({"schema":1,"sequence":sequence,"revision":revision,"ack":saved,"replay":false}),
                );
            }
        }
        let (store, rows) = super::scan(project)?;
        let rows = rows?;
        super::owner_config(project)?;
        let _ = super::local_owner(project)?;
        current_uac(project, &params["caller"])?;
        live_mode(&store, project)?;
        let events = operations::reconcile(&store, &rows, project)?;
        let old = store
            .request(project, Some(sequence))?
            .ok_or_else(|| error("unknown request sequence"))?;
        if old.source_revision != intent::revision(&rows, &events) {
            return Err(error(
                "authoritative work changed; await or request a fresh review revision",
            ));
        }
        let bead = ack
            .bead
            .as_deref()
            .ok_or_else(|| error("start needs a bead"))?;
        if !live::qualified(&store, project, &rows, &events)?
            .qualified
            .iter()
            .any(|id| id == bead)
        {
            return Err(error("bead no longer qualifies; no reservation made"));
        }
        live::tier(
            rows.iter()
                .find(|r| r["id"] == bead)
                .ok_or_else(|| error("unknown bead"))?,
            ack.tier.as_deref().unwrap_or(""),
        )?;
        live::headroom(&vega_herdr::capacity::read().map_err(error)?, now)?;
        live::limits(&store, project, now, true)?;
        let saved = store.acknowledge(project, sequence, revision, ack, now)?;
        return Ok(
            json!({"schema":1,"sequence":sequence,"revision":revision,"ack":saved,"replay":false}),
        );
    }
    let bead = text(params, "bead")?;
    let phase = text(params, "phase")?;
    let (store, rows) = super::scan(project)?;
    let rows = rows?;
    super::owner_config(project)?;
    let _ = super::local_owner(project)?;
    let events = operations::reconcile(&store, &rows, project)?;
    let active = store
        .dispatches(project)?
        .into_iter()
        .find(|d| d.bead == bead && d.unsettled());
    let id = params["dispatch"].as_str().or_else(|| {
        matches!(phase, "merge" | "push" | "close" | "landed")
            .then(|| active.as_ref().map(|d| d.id.as_str()))
            .flatten()
    });
    if active.as_ref().is_some_and(|d| Some(d.id.as_str()) != id) {
        return Err(error(
            "bead has an unsettled dispatch; its ID is required, never start a replacement",
        ));
    }
    let mut dispatch = match id {
        Some(id) => Some(store.dispatch(project, id)?),
        None => None,
    };
    let owner = state::project_uac_of(project)
        .ok_or_else(|| error("no current project UAC"))?
        .0;
    if dispatch
        .as_ref()
        .is_some_and(|d| d.bead != bead || d.owner != owner)
    {
        return Err(error("dispatch does not match the bead/current UAC"));
    }
    if matches!(phase, "receipt" | "recovered") {
        if phase == "receipt" {
            current_uac(project, &params["caller"])?;
        } else {
            can_resume(
                project,
                dispatch
                    .as_ref()
                    .ok_or_else(|| error("recovery receipt requires dispatch"))?,
                &params["caller"],
            )?;
        }
        let d = dispatch
            .as_mut()
            .ok_or_else(|| error("receipt needs a dispatch ID"))?;
        let pane = text(params, "pane")?;
        let valid_phase = if phase == "receipt" {
            matches!(
                d.phase.as_str(),
                "launching" | "running" | "checkpoint_pending"
            )
        } else {
            matches!(d.phase.as_str(), "recovering" | "running")
        };
        if !valid_phase || d.nonce.is_none() || params["nonce"].as_str() != d.nonce.as_deref() {
            return Err(error("receipt nonce changed; retain the uncertain slot"));
        }
        if let Err(e) = verify_receipt(d, pane) {
            if e.code == "steering_violation" {
                d.result = Some(format!("{}: reported pane {pane}", e.message));
                store.save_dispatch(d)?;
                kill(&store, project, &owner, &e.message, now)?;
            }
            return Err(e);
        }
        if d.pane.as_ref().is_some_and(|old| old != pane) {
            d.result = Some(format!(
                "Duplicate receipt: existing {}, reported {pane}",
                d.pane.as_deref().unwrap_or("unknown")
            ));
            store.save_dispatch(d)?;
            kill(
                &store,
                project,
                &owner,
                "duplicate start receipt for one dispatch",
                now,
            )?;
            return Err(error(
                "duplicate launch observed; automation stopped and both panes require inspection",
            ));
        }
        d.pane = Some(pane.into());
        d.phase = "running".into();
        if phase == "recovered" {
            d.result = Some("resume input accepted; assignment slot retained".into());
        }
        if let Err(e) = live::held_or_unknown(&rows, &events, bead) {
            d.phase = "checkpoint_pending".into();
            d.result = Some(e.message.clone());
            store.save_dispatch(d)?;
            kill(
                &store,
                project,
                &owner,
                "Hold or steering uncertainty arrived during launch; checkpoint required",
                now,
            )?;
            return Err(e);
        }
        store.save_dispatch(d)?;
        return Ok(json!({"schema":1,"dispatch":d}));
    }
    if phase == "failed" {
        current_uac(project, &params["caller"])?;
        let d = dispatch
            .as_mut()
            .ok_or_else(|| error("failure receipt needs a dispatch ID"))?;
        d.result = Some(
            params["result"]
                .as_str()
                .unwrap_or("launch receipt uncertain")
                .into(),
        );
        store.save_dispatch(d)?;
        return Ok(json!({"schema":1,"dispatch":d,"retained":true}));
    }
    live::held_or_unknown(&rows, &events, bead)?;
    if matches!(phase, "merge" | "push" | "close" | "landed") {
        current_uac(project, &params["caller"])?;
        if phase == "landed" {
            let row = rows
                .iter()
                .find(|r| r["id"] == bead)
                .ok_or_else(|| error("unknown landed bead"))?;
            if row["status"] != "closed" {
                return Err(error(
                    "landing receipt requires the closed authoritative bead",
                ));
            }
            if let Some(d) = dispatch.as_mut() {
                d.phase = "landed".into();
                d.result = Some(text(params, "result")?.into());
                store.save_dispatch(d)?;
            }
        }
        return Ok(json!({"schema":1,"allowed":true}));
    }
    if !matches!(phase, "check_launch" | "launch" | "resume" | "recover") {
        return Err(error("unknown guard phase"));
    }
    if let Some(d) = dispatch.as_mut() {
        live_mode(&store, project)?;
        if let Err(e) = live::limits(&store, project, now, false) {
            kill(&store, project, &owner, &e.message, now)?;
            return Err(e);
        }
        if matches!(phase, "resume" | "recover") {
            can_resume(project, d, &params["caller"])?;
            if !matches!(
                d.phase.as_str(),
                "running" | "checkpoint_pending" | "parked"
            ) {
                return Err(error(
                    "missing launch receipt; inspect pane, mail and branch before resuming",
                ));
            }
            verify_receipt(
                d,
                d.pane
                    .as_deref()
                    .ok_or_else(|| error("missing pane receipt"))?,
            )?;
            if phase == "recover" {
                let actor = d
                    .actor
                    .as_deref()
                    .ok_or_else(|| error("missing claim owner receipt"))?;
                live::launch_inputs(
                    &rows,
                    &events,
                    bead,
                    actor,
                    &d.tier,
                    &vega_herdr::capacity::read().map_err(error)?,
                    now,
                )?;
                *d = store.begin_recovery(d.clone(), now)?;
            }
        } else {
            current_uac(project, &params["caller"])?;
            let actor = format!(
                "{}/{}",
                state::post_host(),
                location
                    .checkout
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
            );
            let sample = vega_herdr::capacity::read().map_err(error)?;
            live::launch_inputs(&rows, &events, bead, &actor, &d.tier, &sample, now)?;
            if params["tier"].as_str() != Some(d.tier.as_str()) {
                return Err(error("mux tier differs from the reserved tier"));
            }
            if phase == "launch" {
                d.name = Some(text(params, "name")?.into());
                d.machine = Some(
                    params["machine"]
                        .as_str()
                        .unwrap_or(state::post_host().as_str())
                        .into(),
                );
                d.branch = params["branch"].as_str().map(String::from);
                d.actor = Some(actor);
                *d = store.begin_launch(d.clone(), now)?;
            }
        }
    } else {
        if id.is_some() {
            return Err(error("unknown dispatch"));
        }
        if !matches!(phase, "resume" | "recover") {
            current_uac(project, &params["caller"])?;
        }
    }
    Ok(json!({"schema":1,"allowed":true,"dispatch":dispatch}))
}
fn verify_receipt(dispatch: &Dispatch, pane: &str) -> Result<(), ApiError> {
    let mux = vega_herdr::mux::current().map_err(|e| error(e.message))?;
    let terminal = mux
        .resolve(
            pane,
            dispatch
                .machine
                .as_deref()
                .filter(|host| *host != state::post_host()),
        )
        .map_err(|_| error("pane receipt is unverified; retain the slot"))?;
    if vega_herdr::mux::TerminalId::parse(pane)
        .is_none_or(|id| id.backend != terminal.id.backend || id.id != terminal.id.id)
    {
        return Err(error(
            "native pane response does not match the requested receipt; retain the slot",
        ));
    }
    if Some(terminal.name.as_str()) != dispatch.name.as_deref()
        || terminal.meta.get("vega.dispatch").map(String::as_str) != Some(dispatch.id.as_str())
        || terminal.meta.get("vega.bead").map(String::as_str) != Some(dispatch.bead.as_str())
    {
        let mut e = error("dispatch receipt identity changed; automation requires UAC review");
        e.code = "steering_violation".into();
        return Err(e);
    }
    if terminal.state != vega_herdr::mux::State::Live {
        return Err(error(
            "terminal no longer live; retain the uncertain dispatch slot",
        ));
    }
    Ok(())
}
