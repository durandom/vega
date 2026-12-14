//! Discovery uses the existing host beat, including when terminal reads fail.
use serde_json::json;
use std::{env, fs, process::Command};
use vega_herdr::mux::Backend;
use vega_registry::{beat, beat_key, unavailable_beat, View};

#[test]
fn host_mux_presence_uses_the_declaration_without_renewing_agent_freshness() {
    if let Ok(backend) = env::var("VEGA_MUX_PRESENCE_TEST") {
        let declared = if backend == "rex" {
            Backend::Rex
        } else {
            Backend::Hc
        };
        let mut presence = beat();
        assert_eq!(presence["mux"]["machine"], "callisto");
        assert_eq!(presence["mux"]["backend"], backend);
        assert_eq!(presence["mux"]["explicit"], true);
        assert_eq!(presence["mux"]["available"], backend == "hc");
        let mut view = View::default();
        view.entries.insert(beat_key("callisto"), presence.clone());
        assert_eq!(view.mux_host("callisto").unwrap().backend, declared);
        if backend == "rex" {
            assert_eq!(presence["mux"]["error"], "rex_not_implemented");
            assert_eq!(
                view.select_mux("callisto", Some(Backend::Rex))
                    .unwrap_err()
                    .code,
                "mux_unavailable"
            );
        } else {
            assert!(view.select_mux("callisto", Some(Backend::Hc)).is_ok());
        }
        presence["at"] = json!(0);
        presence = unavailable_beat(Some(presence));
        assert_eq!(presence["at"], 0);
        assert_eq!(presence["mux"]["available"], false);
        assert!(presence["mux"]["at"].as_i64().unwrap() > 0);
        assert_eq!(unavailable_beat(None)["at"], 0);
        assert_eq!(unavailable_beat(Some(json!("bad prior")))["at"], 0);
        env::set_var("VEGA_MUX", if backend == "hc" { "rex" } else { "hc" });
        let conflict = vega_registry::mux_presence(true);
        assert_eq!(conflict["backend"], backend);
        assert_eq!(conflict["available"], false);
        assert_eq!(conflict["error"], "mux_mismatch");
        env::remove_var("VEGA_MUX");
        view.entries.insert(beat_key("callisto"), presence);
        assert!(!view.fresh("callisto"));
        assert_eq!(view.mux_host("callisto").unwrap().backend, declared);
        assert_eq!(
            view.select_mux("callisto", None).unwrap_err().code,
            "mux_unavailable"
        );
        return;
    }
    for backend in ["hc", "rex"] {
        let root = tempfile::tempdir().unwrap();
        let config = root.path().join("config/vega");
        fs::create_dir_all(&config).unwrap();
        fs::write(
            config.join("mux.toml"),
            format!("backend = \"{backend}\"\n"),
        )
        .unwrap();
        let out = Command::new(env::current_exe().unwrap())
            .args([
                "--exact",
                "host_mux_presence_uses_the_declaration_without_renewing_agent_freshness",
                "--nocapture",
            ])
            .env_clear()
            .env("HOME", root.path())
            .env("XDG_CONFIG_HOME", root.path().join("config"))
            .env("XDG_STATE_HOME", root.path().join("state"))
            .env("VEGA_POST_HOST", "callisto")
            .env("PATH", root.path().join("no-binaries"))
            .env("VEGA_MUX_PRESENCE_TEST", backend)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{backend}: {}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

#[test]
fn destinations_assert_the_owner_backend_and_keep_failed_hosts_visible() {
    if env::var_os("VEGA_MUX_DESTINATION_TEST").is_none() {
        let root = tempfile::tempdir().unwrap();
        let out = Command::new(env::current_exe().unwrap())
            .args([
                "--exact",
                "destinations_assert_the_owner_backend_and_keep_failed_hosts_visible",
                "--nocapture",
            ])
            .env_clear()
            .env("HOME", root.path())
            .env("XDG_CONFIG_HOME", root.path().join("config"))
            .env("XDG_STATE_HOME", root.path().join("state"))
            .env("VEGA_POST_HOST", "proteus")
            .env("PATH", root.path().join("no-binaries"))
            .env("VEGA_MUX_DESTINATION_TEST", "1")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        return;
    }
    let mut view = View::default();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    for (host, backend, available) in [("callisto", "rex", false), ("proteus", "hc", true)] {
        view.entries.insert(beat_key(host), json!({"schema":2,"at":now,"mux":{"machine":host,"backend":backend,"explicit":true,"available":available,"at":now}}));
    }
    assert_eq!(view.mux_host("callisto").unwrap().backend, Backend::Rex);
    assert_eq!(
        view.select_mux("callisto", Some(Backend::Hc))
            .unwrap_err()
            .code,
        "mux_mismatch"
    );
    assert_eq!(
        view.select_mux("proteus", Some(Backend::Rex))
            .unwrap_err()
            .code,
        "mux_mismatch"
    );
    assert_eq!(
        view.select_mux("ghost", None).unwrap_err().code,
        "unknown_machine"
    );
    view.entries.get_mut(&beat_key("proteus")).unwrap()["mux"]["at"] = json!(0);
    assert!(view
        .select_mux("proteus", None)
        .unwrap_err()
        .is_unavailable());
    view.entries.get_mut(&beat_key("callisto")).unwrap()["mux"]["machine"] = json!("triton");
    assert_eq!(view.mux_host("callisto").unwrap_err().code, "mux_mismatch");
    view.entries.insert(beat_key("legacy"), json!({"at":now}));
    let legacy = view.select_mux("legacy", Some(Backend::Hc)).unwrap();
    assert!(!legacy.explicit);
    assert_eq!(legacy.backend, Backend::Hc);
    view.entries.get_mut(&beat_key("legacy")).unwrap()["at"] = json!(0);
    assert!(view
        .select_mux("legacy", None)
        .unwrap_err()
        .is_unavailable());
    vega_herdr::paused::set("ghost", true).unwrap();
    assert_eq!(
        view.select_mux("ghost", None).unwrap_err().code,
        "machine_paused"
    );
    env::set_var("VEGA_POST_INBOX_ONLY", "proteus");
    assert_eq!(
        view.select_mux("ghost", None).unwrap_err().code,
        "machine_direction"
    );
}
