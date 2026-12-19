//! Service forwarding follows registry membership, independent of UI demand.
use vega_herdr::{hosts::forwarding, state};

fn owners(view: &vega_registry::View) -> impl Iterator<Item = String> + '_ {
    view.entries.keys().filter_map(|key| {
        let name = key.strip_suffix(".beat")?;
        (key == &vega_registry::beat_key(name) && view.beat_at(name).is_some())
            .then(|| name.to_owned())
    })
}

pub(super) async fn publish(view: &vega_registry::View, host: &str, failed: &mut bool) {
    let Some(path) = forwarding::path() else {
        return;
    };
    // The view predates reconcile's successful heartbeat for this host.
    let names: Vec<_> = owners(view)
        .chain(std::iter::once(host.to_owned()))
        .collect();
    let result = tokio::task::spawn_blocking(move || {
        forwarding::publish(&path, names, &state::inbox_only_hosts())
    })
    .await;
    let err = match result {
        Ok(Ok(())) => None,
        Ok(Err(e)) => Some(format!("service host inventory: {e}")),
        Err(e) => Some(format!("service host worker: {e}")),
    };
    if !*failed {
        if let Some(message) = &err {
            super::log(message)
        }
    }
    *failed = err.is_some();
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn service_hosts_come_only_from_real_registry_beats() {
        let mut v = vega_registry::View::default();
        for k in [
            "triton.beat",
            "io.beat",
            "titan.agent.t1",
            "other.beat.extra",
            "wrong.host.beat",
            "puck.beat",
        ] {
            v.entries.insert(k.into(), serde_json::json!({"at":7}));
        }
        v.entries
            .insert("new.beat".into(), serde_json::json!({"at":"invalid"}));
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("hosts.json");
        forwarding::publish(&path, owners(&v), &["io".into()]).unwrap();
        assert_eq!(
            forwarding::load(Some(&path), &[])
                .into_iter()
                .collect::<Vec<_>>(),
            ["triton"]
        );
    }
}
