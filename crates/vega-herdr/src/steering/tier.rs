//! The bead default tier shared by manual launches and provisional admission.
use crate::Failure;
use serde_json::Value;

pub fn bead_tier(bead: &Value) -> Result<(&str, String, bool), Failure> {
    let labels: Vec<_> = bead["labels"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter_map(|s| s.strip_prefix("tier:"))
        .collect();
    if !labels.is_empty() {
        if labels.len() != 1 || !["flagship", "balanced", "budget"].contains(&labels[0]) {
            return Err(Failure::new(
                "usage",
                "bead needs exactly one valid tier label",
                "set one tier:flagship|balanced|budget label",
            ));
        }
        return Ok((labels[0], format!("bead label tier:{}", labels[0]), true));
    }
    let kind = bead["issue_type"].as_str().unwrap_or("");
    let tier = match kind {
        "decision" | "research" => "flagship",
        "task" | "bug" | "feature" | "epic" => "balanced",
        "chore" => "budget",
        _ => {
            return Err(Failure::new(
                "usage",
                format!("no tier policy for bead type {kind:?}"),
                "set a tier:flagship|balanced|budget label on the bead",
            ))
        }
    };
    Ok((tier, format!("bead type {kind}"), false))
}
