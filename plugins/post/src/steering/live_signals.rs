//! Re-read authoritative facts and derive their IDs; sender-supplied hint IDs
//! cannot mint repeated live requests or serve as approval for a start.
use super::{error, live_store::Request};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::sync::Mutex;
use vega_api::ApiError;
use vega_herdr::{
    state,
    steering::{Kind, Signal},
};

static REGISTRY: Mutex<Option<vega_registry::View>> = Mutex::new(None);
pub fn registry(view: &vega_registry::View) {
    if let Ok(mut snapshot) = REGISTRY.lock() {
        *snapshot = Some(view.clone());
    }
}
fn canonical(hint: &Signal, fact: impl serde::Serialize) -> Result<Signal, ApiError> {
    let bytes = serde_json::to_vec(&fact)
        .map_err(|_| error("cannot identify authoritative review fact"))?;
    let mut signal = hint.clone();
    signal.id = format!("{:?}:{:x}", hint.kind, Sha256::digest(bytes));
    Ok(signal)
}
pub fn decision(
    hint: &Signal,
    rows: &[Value],
    comments: &Value,
) -> Result<Option<Signal>, ApiError> {
    let bead = rows.iter().find(|r| r["id"] == hint.reference);
    if bead.is_none_or(|r| {
        r["status"] == "closed"
            || !r["labels"]
                .as_array()
                .is_some_and(|ls| ls.iter().any(|l| l == "slayer-decision"))
    }) {
        return Ok(None);
    }
    let last = comments
        .as_array()
        .ok_or_else(|| error("decision comments unavailable"))?
        .last();
    let Some(last) = last.filter(|c| {
        c["author"] == "Slayer" && c["text"].as_str().is_some_and(|s| !s.trim().is_empty())
    }) else {
        return Ok(None);
    };
    canonical(
        hint,
        (
            &hint.project,
            &hint.reference,
            &last["id"],
            &last["created_at"],
            &last["text"],
        ),
    )
    .map(Some)
}
fn comments(project: &str, bead: &str) -> Result<Value, ApiError> {
    let out = vega_herdr::output_within(
        super::command(project)?.args(["comments", bead, "--json", "--readonly"]),
        std::time::Duration::from_secs(10),
    )
    .ok()
    .flatten()
    .filter(|o| o.status.success())
    .ok_or_else(|| error("cannot revalidate the decision answer"))?;
    serde_json::from_str(&vega_plugin::unwrap_bd_envelope(&String::from_utf8_lossy(
        &out.stdout,
    )))
    .map_err(|_| error("invalid decision comments"))
}
fn steering_change(
    hint: &Signal,
    rows: &[Value],
    events: &[super::store::Event],
) -> Result<Option<Signal>, ApiError> {
    let Some(event) = super::intent::latest(events, &hint.reference)
        .filter(|e| e.outcome == "applied" && e.actor == "Slayer via Work")
    else {
        return Ok(None);
    };
    if !rows
        .iter()
        .any(|r| r["id"] == hint.reference && super::intent::labels(r) == event.plan.new_labels)
    {
        return Ok(None);
    }
    canonical(hint, (&hint.project, &event.id, &event.plan.new_labels)).map(Some)
}
pub fn validate(
    project: &str,
    rows: &[Value],
    hints: &[Signal],
    pending: Option<&Request>,
    now: i64,
) -> Result<Vec<Signal>, ApiError> {
    let mut valid = vec![];
    for hint in hints
        .iter()
        .chain(pending.into_iter().flat_map(|r| r.events.iter()))
    {
        if hint.project != project || !hint.valid() {
            continue;
        }
        let fact = match hint.kind {
            Kind::Tick => None,
            Kind::SteeringChanged => {
                steering_change(hint, rows, &super::state_store()?.events(project)?)?
            }
            Kind::DecisionAnswered => decision(hint, rows, &comments(project, &hint.reference)?)?,
            Kind::MainRed => {
                let Some((host, repo)) = project.split_once('/') else {
                    continue;
                };
                let mut target = vega_ci_watch::target::Target::branch(host, repo, "main");
                if host != vega_ci_watch::target::GITHUB {
                    let forges = vega_ci_watch::store::load_forges();
                    let Some(forge) = forges.get(host) else {
                        continue;
                    };
                    target.forge = *forge;
                }
                match vega_ci_watch::store::load_state(&target).filter(|s| {
                    s.error.is_none()
                        && s.polled <= now
                        && now.saturating_sub(s.polled) <= 300
                        && s.head.as_deref() == Some(hint.reference.as_str())
                        && s.summary().verdict == vega_ci_watch::checks::Verdict::Red
                }) {
                    Some(state) => Some(canonical(
                        hint,
                        (&hint.project, &state.head, state.transition_at),
                    )?),
                    None => None,
                }
            }
            Kind::SentinelDone => {
                let Some((address, outcome)) = hint.reference.rsplit_once(": ") else {
                    continue;
                };
                let Some((host, pane)) = address.split_once('/') else {
                    continue;
                };
                let Some((uac, owner)) = state::project_uac_of(project) else {
                    continue;
                };
                let child = state::children().into_iter().find(|c| {
                    c.pane == pane
                        && c.machine.as_deref().unwrap_or(owner.as_str()) == host
                        && c.parent.host == owner
                        && c.parent.pane == uac
                });
                let Some(child) = child else { continue };
                match state::done_of(child.machine.as_deref(), pane)
                    .filter(|d| d.outcome.as_str() == outcome)
                {
                    Some(done) => Some(canonical(
                        hint,
                        (
                            &hint.project,
                            host,
                            pane,
                            done.outcome.as_str(),
                            &done.summary,
                            state::brief_of(child.machine.as_deref(), pane),
                        ),
                    )?),
                    None => None,
                }
            }
            Kind::SentinelBlocked => {
                let owner = state::post_host();
                let (host, pane) = hint
                    .reference
                    .split_once('/')
                    .unwrap_or((&owner, &hint.reference));
                let Some((uac, uac_host)) = state::project_uac_of(project) else {
                    continue;
                };
                if host == owner {
                    let ledger = vega_herdr::waiting::read();
                    let waiting = ledger.panes.get(pane).filter(|w| w.status == "blocked");
                    let parent = state::children().into_iter().any(|c| {
                        c.machine.is_none()
                            && c.pane == pane
                            && c.parent.host == uac_host
                            && c.parent.pane == uac
                    });
                    let current = vega_herdr::mux::current()
                        .ok()
                        .and_then(|m| m.resolve(pane, None).ok())
                        .is_some_and(|t| {
                            t.agent
                                .as_ref()
                                .is_some_and(|a| a.status == vega_herdr::mux::Status::Blocked)
                        });
                    match waiting.filter(|_| parent && current) {
                        Some(w) => Some(canonical(hint, (&hint.project, host, pane, w.since))?),
                        None => None,
                    }
                } else {
                    let snapshot = REGISTRY.lock().ok().and_then(|v| v.clone());
                    let entry = snapshot
                        .as_ref()
                        .and_then(|v| v.agent(host, pane))
                        .filter(|a| {
                            a["project"] == project
                                && a["status"] == "blocked"
                                && a["waiting"]["status"] == "blocked"
                                && a["lineage"]["host"] == uac_host
                                && a["lineage"]["pane"] == uac
                        });
                    match entry {
                        Some(e) => Some(canonical(
                            hint,
                            (&hint.project, host, pane, &e["waiting"]["since"]),
                        )?),
                        None => None,
                    }
                }
            }
        };
        if let Some(fact) = fact {
            if !valid.iter().any(|e: &Signal| e.id == fact.id) {
                valid.push(fact);
            }
        }
    }
    Ok(valid)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn steering_hints_require_the_latest_applied_work_event_and_matching_labels() {
        let store = super::super::store::Store::memory();
        let mut rows =
            vec![serde_json::json!({"id":"a","status":"open","issue_type":"task","labels":[]})];
        let event = store
            .preview(
                super::super::intent::prepare(
                    "host/project",
                    "a",
                    super::super::intent::Action::Hold,
                    &rows,
                    &[],
                )
                .unwrap(),
            )
            .unwrap();
        let hint = Signal::now("host/project", Kind::SteeringChanged, "a", "untrusted-id");
        assert!(
            steering_change(&hint, &rows, &store.events("host/project").unwrap())
                .unwrap()
                .is_none()
        );
        rows[0]["labels"] = serde_json::json!(["steer:hold"]);
        store.applied(&event).unwrap();
        let events = store.events("host/project").unwrap();
        let one = steering_change(&hint, &rows, &events).unwrap().unwrap();
        let mut another = hint.clone();
        another.id = "another-id".into();
        assert_eq!(
            one.id,
            steering_change(&another, &rows, &events)
                .unwrap()
                .unwrap()
                .id
        );
        rows[0]["labels"] = serde_json::json!([]);
        assert!(steering_change(&hint, &rows, &events).unwrap().is_none());
    }
    #[test]
    fn sender_hint_ids_cannot_invent_answers_or_repeat_one_authoritative_comment() {
        let rows = vec![json!({"id":"decision","status":"open","labels":["slayer-decision"]})];
        let mut hint = Signal::now(
            "host/project",
            Kind::DecisionAnswered,
            "decision",
            "sender-one",
        );
        assert!(decision(&hint, &rows, &json!([])).unwrap().is_none());
        assert!(decision(
            &hint,
            &rows,
            &json!([{"id":1,"author":"agent","text":"yes"}])
        )
        .unwrap()
        .is_none());
        let comments =
            json!([{"id":1,"author":"Slayer","text":"yes","created_at":"2026-01-01T00:00:00Z"}]);
        let one = decision(&hint, &rows, &comments).unwrap().unwrap();
        hint.id = "forged-new-hint-id".into();
        let same = decision(&hint, &rows, &comments).unwrap().unwrap();
        assert_eq!(one.id, same.id);
        assert_ne!(one.id, hint.id);
        let mut closed = rows.clone();
        closed[0]["status"] = json!("closed");
        assert!(decision(&hint, &closed, &comments).unwrap().is_none());
        let mut ordinary = rows.clone();
        ordinary[0]["labels"] = json!([]);
        assert!(decision(&hint, &ordinary, &comments).unwrap().is_none());
        assert!(
            decision(&hint, &rows, &json!([{"id":2,"author":"Slayer","text":""}]))
                .unwrap()
                .is_none()
        );
        assert!(decision(&hint, &rows, &json!({"error":"unavailable"})).is_err());
        let later = json!([comments[0].clone(),{"id":2,"author":"agent","text":"question"}]);
        assert!(decision(&hint, &rows, &later).unwrap().is_none());
        let changed = json!([{"id":3,"author":"Slayer","text":"later answer"}]);
        assert_ne!(
            one.id,
            decision(&hint, &rows, &changed).unwrap().unwrap().id
        );
    }
}
