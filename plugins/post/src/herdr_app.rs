//! herdr-app layout adapter: shared spaces supply local project hints.
//! This enriches the existing inventory regardless of UI detection/startup state.
use serde_json::Value;
use std::time::Duration;

pub fn enrich(agents: &mut [Value]) {
    let timeout = if cfg!(all(unix, not(feature = "client-only"))) {
        Duration::from_secs(2)
    } else {
        Duration::from_secs(5)
    };
    if let Ok(doc) = vega_herdr::ui::herdr_app::document(timeout) {
        apply_spaces(agents, &doc);
    }
}

pub(crate) fn apply_spaces(agents: &mut [Value], doc: &Value) {
    for agent in agents {
        let space = agent["labels"]["herdr.space"].as_str();
        if let Some(s) = doc["value"]["spaces"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|s| space.is_some() && s["id"].as_str() == space)
        {
            agent["space_folder"] = s["folder"].clone();
            agent["space_name"] = s["name"].clone();
        }
    }
}
