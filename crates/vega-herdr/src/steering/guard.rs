//! Trusted local CLI calls; remote resumes route to the saved owner, never a clone.
use crate::{mux, state, Failure};
use serde_json::{json, Value};
use std::{
    path::Path,
    time::{Duration, Instant},
};

pub use super::Context;
fn unavailable(reason: impl ToString) -> Failure {
    Failure::new(
        "steering_unavailable",
        reason.to_string(),
        "retain claims and receipts; inspect Work and vega uac dispatch on the owner host",
    )
}
pub fn context(
    dir: &Path,
    bead: Option<&str>,
    dispatch: Option<&str>,
) -> Result<Option<Context>, Failure> {
    let Some(bead) = bead else {
        if dispatch.is_some() {
            return Err(unavailable("--dispatch requires --bead"));
        }
        return Ok(None);
    };
    let Some(project) = crate::project::resolve_optional(dir, &state::post_host())? else {
        if dispatch.is_some() {
            return Err(unavailable("dispatch requires a project repository"));
        }
        return Ok(None);
    };
    let project = project.id.to_string();
    let settings = super::settings(&project).map_err(unavailable)?;
    if settings.owner.is_empty() {
        if dispatch.is_some() {
            return Err(unavailable("dispatch requires the configured owner"));
        }
        return Ok(None);
    }
    Ok(Some(Context {
        project,
        owner: settings.owner,
        bead: bead.into(),
        dispatch: dispatch.map(String::from),
    }))
}
pub fn caller() -> Result<Value, Failure> {
    let id = mux::current()?
        .agent_caller()?
        .ok_or_else(|| unavailable("verified terminal identity required"))?;
    Ok(json!({"host":state::post_host(),"pane":id.record_address()}))
}
pub fn call(owner: &str, method: &str, params: Value) -> Result<Value, Failure> {
    if owner == state::post_host() {
        let endpoint = vega_api::endpoint().map_err(unavailable)?;
        let mut client =
            vega_api::Client::connect_until(&endpoint, Instant::now() + Duration::from_secs(15))
                .map_err(unavailable)?;
        if !client.hello().methods.iter().any(|m| m == method) {
            return Err(unavailable(
                "owner vegad does not support guarded dispatch; upgrade it first",
            ));
        }
        client.call(method, params).map_err(unavailable)
    } else {
        let out = mux::current()?.exec(
            Some(owner),
            &mux::Exec {
                argv: vec![
                    "vega".into(),
                    "api".into(),
                    "call".into(),
                    method.into(),
                    params.to_string(),
                ],
                timeout: Duration::from_secs(18),
                ..Default::default()
            },
        )?;
        if out.code != Some(0) || out.truncated || out.timed_out {
            return Err(unavailable(
                "owner guard did not confirm the action; no clone fallback",
            ));
        }
        serde_json::from_slice(&out.stdout).map_err(unavailable)
    }
}
pub fn check(context: &Context, phase: &str, details: Value) -> Result<Value, Failure> {
    check_as(context, phase, details, caller()?)
}
/// Boot recovery already verified the retained local terminal and idle shell.
/// It identifies that existing child, never claims UAC authority or a new bead.
pub fn recovery(
    context: &Context,
    pane: &str,
    phase: &str,
    details: Value,
) -> Result<Value, Failure> {
    check_as(
        context,
        phase,
        details,
        json!({"host":state::post_host(),"pane":pane}),
    )
}
fn check_as(
    context: &Context,
    phase: &str,
    details: Value,
    caller: Value,
) -> Result<Value, Failure> {
    let mut params = details.as_object().cloned().unwrap_or_default();
    params.insert("project".into(), json!(context.project));
    params.insert("bead".into(), json!(context.bead));
    params.insert("dispatch".into(), json!(context.dispatch));
    params.insert("phase".into(), json!(phase));
    params.insert("caller".into(), caller);
    call(&context.owner, "steering.guard", Value::Object(params))
}
