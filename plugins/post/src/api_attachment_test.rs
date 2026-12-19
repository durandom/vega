use super::*;
use std::fs;
use std::process::Command;
use vega_api::terminal::{Attach, Output};
use vega_api::Client;

#[test]
fn terminal_attachment_through_the_local_api() {
    // All config, executable discovery and socket state stay in this subprocess.
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir(root.join("bin")).unwrap();
    let program = root.join("bin/hc");
    fs::write(&program, include_str!("../tests/fixtures/hc-attach.py")).unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    let out = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "api::attachment_tests::terminal_attachment_fixture",
            "--nocapture",
        ])
        .env_clear()
        .env("HOME", root)
        .env("XDG_STATE_HOME", root.join("state"))
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("VEGA_POST_HOST", "local")
        .env("VEGA_ATTACH_FIXTURE", "1")
        .env(
            "PATH",
            format!("{}:/usr/bin:/bin", root.join("bin").display()),
        )
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    for pane in ["t81", "t82", "t86"] {
        assert!(
            root.join(format!("{pane}.detached")).exists(),
            "expected close on {pane}"
        );
    }
}

fn spec(terminal: &str, observe: bool) -> Attach {
    Attach {
        terminal: terminal.into(),
        caller: Some("t1".into()),
        cols: 80,
        rows: 24,
        observe,
    }
}

#[test]
fn terminal_attachment_fixture() {
    if std::env::var_os("VEGA_ATTACH_FIXTURE").is_none() {
        return;
    }
    let root = PathBuf::from(std::env::var_os("HOME").unwrap());
    let path = root.join("vega/vegad.sock");
    let _server = start_at(&path, Published::default(), "fixture".into(), || {
        ("local".into(), None, None)
    })
    .unwrap();
    let client = || Client::connect(&path).unwrap();
    let refused = |v: Attach, code: &str| {
        let err = client().attach(v).err().expect("expected refusal");
        assert!(err.to_string().contains(code), "{err}");
    };
    refused(spec("t81", false), "ui_unavailable");
    fs::create_dir_all(root.join("config/vega")).unwrap();
    fs::write(root.join("config/vega/api.toml"), "ui = true\n").unwrap();
    for terminal in ["other/t81", "hc:other/t81", "worker", "local/t1"] {
        refused(spec(terminal, false), "invalid_request");
    }
    let mut invalid = spec("t81", false);
    invalid.cols = 0;
    refused(invalid, "invalid_request");
    refused(spec("t84", false), "hc_bad_output");
    let mut other = spec("rex:block:00000000-0000-0000-0000-000000000001", true);
    other.caller = None;
    refused(other, "mux_unsupported");
    let mut watched = client();
    watched.call("health.watch", json!({})).unwrap();
    assert!(watched
        .call(
            "terminal.attach",
            serde_json::to_value(spec("t81", false)).unwrap()
        )
        .unwrap_err()
        .to_string()
        .contains("dedicated"));
    let wait = Duration::from_secs(3);
    let initial = Output::Bytes(vec![0, 255, 10, 13]);
    // Input needs an attachment. Malformed commands on an active view
    // must not reach the mux or desynchronize the next valid command.
    let mut raw = client();
    assert!(raw
        .call("terminal.input", json!({"bytes":"QUJD"}))
        .unwrap_err()
        .to_string()
        .contains("not_attached"));
    raw.call(
        "terminal.attach",
        serde_json::to_value(spec("t81", false)).unwrap(),
    )
    .unwrap();
    for (method, params) in [
        ("terminal.input", json!({"bytes":""})),
        ("terminal.input", json!({"bytes":"%%"})),
        ("terminal.input", json!({"bytes":"A".repeat(21848)})),
        ("terminal.resize", json!({"cols":65535,"rows":65535})),
        ("health", json!({})),
    ] {
        assert!(raw
            .call(method, params)
            .unwrap_err()
            .to_string()
            .contains("invalid_request"));
    }
    assert_eq!(raw.event().unwrap().event, "terminal.output");
    raw.call("terminal.input", json!({"bytes":"ABv/"})).unwrap();
    raw.call("terminal.resize", json!({"cols":120,"rows":45}))
        .unwrap();
    assert_eq!(raw.event().unwrap().event, "terminal.output");
    raw.call("terminal.detach", json!({})).unwrap();
    for target in ["hc:local/t81", "t85"] {
        let mut view = client().attach(spec(target, false)).unwrap();
        assert_eq!(view.receive(wait).unwrap().unwrap(), initial);
        // The mux is waiting in the middle of a second frame. Other requests still work.
        client().call("health", json!({})).unwrap();
        assert!(view.resize(0, 0).is_err());
        view.input(&[0, 27, 255]).unwrap();
        view.resize(120, 45).unwrap();
        assert_eq!(
            view.receive(wait).unwrap(),
            Some(Output::Bytes(b"after input".to_vec()))
        );
        if target == "t85" {
            assert_eq!(
                view.receive(wait).unwrap(),
                Some(Output::Closed("closed".into()))
            );
        } else {
            view.detach().unwrap();
        }
    }
    // Large input and output are split at the API boundary. Only one
    // credit update goes to the backend for the original frame.
    let mut large = spec("t86", false);
    large.caller = None;
    let mut view = client().attach(large).unwrap();
    for size in [vega_api::terminal::MAX_BYTES, 1] {
        assert_eq!(
            view.receive(wait).unwrap(),
            Some(Output::Bytes(vec![b'x'; size]))
        );
    }
    view.input(&vec![b'y'; vega_api::terminal::MAX_BYTES + 1])
        .unwrap();
    view.detach().unwrap();

    // A dropped UI must release the transport even in the middle of
    // receiving a partial frame. Verify via a private lock held by the peer.
    let mut stalled = client().attach(spec("t87", false)).unwrap();
    assert_eq!(stalled.receive(wait).unwrap().unwrap(), initial);
    let lease = fs::File::open(root.join("view.lock")).unwrap();
    assert!(matches!(
        lease.try_lock(),
        Err(fs::TryLockError::WouldBlock)
    ));
    drop(stalled);
    let deadline = std::time::Instant::now() + wait;
    loop {
        match lease.try_lock() {
            Ok(()) => break,
            Err(fs::TryLockError::WouldBlock) if std::time::Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(10))
            }
            err => panic!("transport failed to release: {err:?}"),
        }
    }

    // A raw API client must not bypass read-only mode.
    let mut observer = client();
    let answer = observer
        .call(
            "terminal.attach",
            serde_json::to_value(spec("t82", true)).unwrap(),
        )
        .unwrap();
    assert_eq!(answer["observe"], true);
    for (method, params) in [
        ("terminal.input", json!({"bytes":"QUJD"})),
        ("terminal.resize", json!({"cols":90,"rows":34})),
    ] {
        assert!(observer
            .call(method, params)
            .unwrap_err()
            .to_string()
            .contains("read_only"));
    }
    assert_eq!(observer.event().unwrap().event, "terminal.output");
    let size = observer.event().unwrap();
    assert_eq!(size.event, "terminal.resized");
    assert_eq!(size.data, json!({"cols":115,"rows":36}));
    observer.call("terminal.detach", json!({})).unwrap();

    let mut viewer = client().attach(spec("t82", true)).unwrap();
    assert_eq!(viewer.receive(wait).unwrap().unwrap(), initial);
    assert_eq!(
        viewer.input(b"a").unwrap_err().kind(),
        std::io::ErrorKind::PermissionDenied
    );
    assert_eq!(
        viewer.resize(80, 24).unwrap_err().kind(),
        std::io::ErrorKind::PermissionDenied
    );
    // Turning the switch off in the fixture stops new connections only.
    fs::write(root.join("config/vega/api.toml"), "ui = false\n").unwrap();
    refused(spec("t81", false), "ui_unavailable");
    assert_eq!(viewer.receive(wait).unwrap(), Some(Output::Resize(115, 36)));
    viewer.detach().unwrap();
    fs::write(root.join("config/vega/api.toml"), "ui = true\n").unwrap();
    // Reject oversized frames without allocating their advertised length.
    let mut broken = client().attach(spec("t83", false)).unwrap();
    assert_eq!(broken.receive(wait).unwrap(), Some(initial));
    assert_eq!(
        broken.receive(wait).unwrap(),
        Some(Output::Closed("disconnected".into()))
    );
    client().call("health", json!({})).unwrap();
}
