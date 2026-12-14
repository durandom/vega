//! Declaration and identity checks run in fresh processes and isolated homes.
#![cfg(unix)]
use std::{env, fs, process::Command};
use vega_herdr::{
    mux::{self, Backend, Mux, TerminalId},
    state,
};

const BLOCK: &str = "block:12345678-1234-1234-1234-123456789abc";

#[test]
fn host_declarations_are_authoritative_and_never_probe_binaries() {
    if let Ok(case) = env::var("VEGA_DECLARATION_CASE") {
        let expected = match case.as_str() {
            "legacy" | "hc" | "matching" => None,
            "rex" | "selector" => None,
            "conflict" => Some("mux_mismatch"),
            "invalid" | "unknown" | "missing" | "extra" | "unreadable" => Some("mux_config"),
            _ => unreachable!(),
        };
        let current = mux::current();
        if let Some(expected) = expected {
            let error = current.err().unwrap();
            assert_eq!(error.code, expected);
            if expected == "mux_config" {
                assert!(error.message.contains("vega/mux.toml"));
                assert!(error.hint.contains("hc") && error.hint.contains("rex"));
            }
            if expected == "mux_mismatch" {
                assert!(error.message.contains("proteus") && error.message.contains("hc"));
            }
        } else {
            assert_eq!(
                current.unwrap().backend(),
                if matches!(case.as_str(), "rex" | "selector") {
                    Backend::Rex
                } else {
                    Backend::Hc
                }
            );
        }
        if case == "rex" {
            // Inherited selectors cannot turn a Rex caller into an hc caller.
            assert!(mux::hc::Hc.own().unwrap().is_none());
            let declaration = mux::declaration::load().unwrap();
            assert_eq!(declaration.backend, Backend::Rex);
            assert!(declaration.explicit);
        }
        if matches!(case.as_str(), "legacy" | "hc") {
            let local = TerminalId::parse("t7").unwrap();
            let qualified = local.on_owner("proteus");
            assert_eq!(qualified.to_string(), "hc:proteus/t7");
            assert_eq!(qualified.local_on("proteus"), local);
            assert_ne!(qualified.local_on("io"), local);
            let old = state::state_file_on("parents", None, "t7");
            assert_eq!(old, state::state_file_on("parents", None, "hc:t7"));
            assert_eq!(old, state::state_file_on("parents", None, "hc:proteus/t7"));
            assert_ne!(old, state::state_file_on("parents", None, "hc:io/t7"));
            let bare = state::state_file_on("tasks", None, "t7").unwrap();
            let legacy_qualified =
                bare.with_file_name(format!("local_{}", qualified.storage_token()));
            fs::create_dir_all(bare.parent().unwrap()).unwrap();
            fs::write(&legacy_qualified, "old qualified record").unwrap();
            assert_eq!(
                state::state_file_on("tasks", None, &qualified.to_string()),
                Some(legacy_qualified)
            );
            fs::write(&bare, "old local record").unwrap();
            assert_eq!(
                state::state_file_on("tasks", None, &qualified.to_string()),
                Some(bare)
            );
            let rex = TerminalId::parse(&format!("rex:{BLOCK}")).unwrap();
            let file = state::state_file_on("parents", None, &rex.to_string()).unwrap();
            assert!(file
                .file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with("local_rex-"));
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, r#"{"name":"worker","parent":"t2","host":"proteus"}"#).unwrap();
            assert!(state::children()
                .iter()
                .any(|child| child.pane == rex.to_string()));
        }
        return;
    }
    for (case, text, selector) in [
        ("legacy", None, None),
        ("hc", Some("backend = \"hc\""), None),
        ("matching", Some("backend = \"hc\""), Some("hc")),
        ("rex", Some("backend = \"rex\""), None),
        ("selector", None, Some("rex")),
        ("conflict", Some("backend = \"hc\""), Some("rex")),
        ("invalid", Some("backend = ["), None),
        ("unknown", Some("backend = \"other\""), None),
        ("missing", Some(""), None),
        ("extra", Some("backend = \"hc\"\nmachine = \"wrong\""), None),
        ("unreadable", None, None),
    ] {
        let root = tempfile::tempdir().unwrap();
        let config = root.path().join("config/vega");
        fs::create_dir_all(&config).unwrap();
        if let Some(text) = text {
            fs::write(config.join("mux.toml"), text).unwrap();
        }
        if case == "unreadable" {
            fs::create_dir(config.join("mux.toml")).unwrap();
        }
        let mut command = Command::new(env::current_exe().unwrap());
        command
            .args([
                "--exact",
                "host_declarations_are_authoritative_and_never_probe_binaries",
                "--nocapture",
            ])
            .env_clear()
            .env("HOME", root.path())
            .env("XDG_CONFIG_HOME", root.path().join("config"))
            .env("XDG_STATE_HOME", root.path().join("state"))
            .env("VEGA_POST_HOST", "proteus")
            .env("HC_TERMINAL_ID", "t7")
            .env("REX_BLOCK", BLOCK)
            .env("PATH", root.path().join("no-binaries"))
            .env("VEGA_DECLARATION_CASE", case);
        if let Some(selector) = selector {
            command.env("VEGA_MUX", selector);
        }
        let out = command.output().unwrap();
        assert!(
            out.status.success(),
            "{case}: {}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

#[test]
fn full_addresses_keep_backend_owner_and_legacy_storage_identity() {
    for address in ["t7", "hc:t7", "io/t7", "hc:io/t7"] {
        let id = TerminalId::parse(address).unwrap();
        assert_eq!(id.backend, Backend::Hc);
        assert_eq!(
            id.storage_token(),
            vega_herdr::pane::hc_storage_token(address).unwrap()
        );
    }
    let local = TerminalId::parse(&format!("rex:{BLOCK}")).unwrap();
    assert_eq!(local.backend, Backend::Rex);
    assert_eq!(local.id, BLOCK);
    let remote = local.on_owner("callisto");
    assert_eq!(TerminalId::parse(&remote.to_string()), Some(remote.clone()));
    assert_ne!(local.storage_token(), remote.storage_token());
    assert_ne!(remote, local.on_owner("triton"));
    assert!(remote.with_machine(Some("triton")).is_err());
    assert!(local.with_machine(Some("../bad")).is_err());
    assert_eq!(remote.with_machine(Some("callisto")).unwrap(), remote);
    assert_eq!(remote.on_owner("triton"), remote);
    for invalid in [
        "rex:abc",
        "rex:block:abc",
        "rex:callisto/block:abc",
        "rex:../block:12345678-1234-1234-1234-123456789abc",
        "rex:block:12345678-1234-1234-1234-123456789abc/extra",
    ] {
        assert!(TerminalId::parse(invalid).is_none(), "{invalid}");
    }
    // A qualified prefix cannot accidentally send a Rex identity through hc.
    let hc = mux::hc::Hc;
    assert_eq!(hc.get(&remote).unwrap_err().code, "mux_mismatch");
    assert_eq!(
        hc.resolve(&remote.to_string(), Some("triton"))
            .unwrap_err()
            .code,
        "usage"
    );
    assert_eq!(
        hc.resolve(&remote.to_string(), None).unwrap_err().code,
        "mux_mismatch"
    );
    assert_eq!(
        hc.wait(&remote, mux::Until::Exit, std::time::Duration::ZERO)
            .unwrap_err()
            .code,
        "mux_mismatch"
    );
    assert!(
        mux::hc::terminal(&serde_json::json!({"address":remote.to_string(),"state":"live"}))
            .is_err()
    );
}
