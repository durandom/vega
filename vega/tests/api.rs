use std::process::Command;

fn command(root: &std::path::Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_vega"));
    command
        .env_clear()
        .env("HOME", root)
        .env("XDG_STATE_HOME", root.join("state"))
        .env("XDG_RUNTIME_DIR", root.join("run"));
    command
}

#[test]
fn builtin_help_and_usage_do_not_need_a_daemon_or_plugin() {
    let root = tempfile::tempdir().unwrap();
    for args in [vec!["api", "--help"], vec!["help", "api"]] {
        let output = command(root.path()).args(args).output().unwrap();
        assert!(output.status.success());
        let help = String::from_utf8_lossy(&output.stdout);
        assert!(help.contains("inventory.watch"));
        for &method in vega_api::METHODS {
            if method.starts_with("terminal.") {
                assert!(help.contains(method), "missing {method} in vega api help");
            }
        }
        assert!(help.contains("dedicated connection"));
    }
    for args in [
        vec!["api", "call", "health", "[]"],
        vec!["api", "watch", "missing"],
        vec!["api", "call", "hello", "--unknown"],
        vec!["api", "call", "hello", "{}", "extra"],
        vec!["help", "api", "missing"],
        vec!["api"],
    ] {
        let output = command(root.path()).args(args).output().unwrap();
        assert_eq!(output.status.code(), Some(2));
        let error: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert!(error["error"]["hint"].is_string());
        assert!(output.stderr.is_empty());
    }
}

#[cfg(unix)]
#[test]
fn calls_negotiate_hello_forward_params_and_return_api_errors() {
    use serde_json::{json, Value};
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixListener;
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("run/vega");
    std::fs::create_dir_all(&dir).unwrap();
    let listener = UnixListener::bind(dir.join("vegad.sock")).unwrap();
    let server = std::thread::spawn(move || {
        for turn in 0..2 {
            let (stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(std::time::Duration::from_secs(3)))
                .unwrap();
            let mut reader = BufReader::new(stream);
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let request: vega_api::Request = serde_json::from_str(&line).unwrap();
            assert_eq!(request.method, "hello");
            writeln!(reader.get_mut(), "{}", json!({"id": request.id, "result": {"version": "fixture", "schema": 1, "methods": vega_api::METHODS}})).unwrap();
            line.clear();
            reader.read_line(&mut line).unwrap();
            let request: vega_api::Request = serde_json::from_str(&line).unwrap();
            assert_eq!(request.method, "health");
            assert_eq!(request.params["detail"], true);
            let reply: Value = if turn == 0 {
                json!({"id": request.id, "result": {"uptime_ms": 42}})
            } else {
                json!({"id": request.id, "error": {"code": "not_ready", "message": "wait", "hint": "retry health"}})
            };
            writeln!(reader.get_mut(), "{reply}").unwrap();
        }
    });
    let output = command(root.path())
        .args(["api", "call", "health", r#"{"detail":true}"#])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    let value: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["uptime_ms"], 42);
    let output = command(root.path())
        .args(["api", "call", "health", r#"{"detail":true}"#])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let value: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["error"]["code"], "not_ready", "{value}");
    server.join().unwrap();
}

#[test]
fn unavailable_endpoint_is_structured_and_never_starts_vegad() {
    let root = tempfile::tempdir().unwrap();
    let output = command(root.path())
        .args(["api", "call", "hello"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(value["error"]["code"].is_string());
    assert!(value["error"]["message"].is_string());
    assert!(!root.path().join("state").exists());
}

#[cfg(unix)]
#[test]
fn watch_reconnects_and_prints_a_new_snapshot() {
    for method in [
        "inventory.watch",
        "machines.watch",
        "health.watch",
        "future.watch",
    ] {
        use serde_json::json;
        use std::io::{BufRead, BufReader, Write};
        use std::os::unix::net::UnixListener;
        use std::process::Stdio;
        use std::time::Duration;
        struct Watch(std::process::Child);
        impl Drop for Watch {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("run/vega");
        std::fs::create_dir_all(&dir).unwrap();
        let listener = UnixListener::bind(dir.join("vegad.sock")).unwrap();
        let (release, released) = std::sync::mpsc::channel::<()>();
        let server = std::thread::spawn(move || {
            for rev in [1, 2] {
                let (stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                let mut reader = BufReader::new(stream);
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let hello: vega_api::Request = serde_json::from_str(&line).unwrap();
                assert_eq!(hello.method, "hello");
                writeln!(reader.get_mut(), "{}", json!({"id": hello.id, "result": {"version": "fixture", "schema": 1, "methods": [method]}})).unwrap();
                line.clear();
                reader.read_line(&mut line).unwrap();
                let watch: vega_api::Request = serde_json::from_str(&line).unwrap();
                assert_eq!(watch.method, method);
                writeln!(
                    reader.get_mut(),
                    "{}",
                    json!({"id": watch.id, "result": {"sub": 1, "snapshot": {"rev": rev}}})
                )
                .unwrap();
                if rev == 2 {
                    writeln!(
                        reader.get_mut(),
                        "{}",
                        json!({"event": "heartbeat", "sub": 1, "data": {"rev": rev}})
                    )
                    .unwrap();
                    released.recv_timeout(Duration::from_secs(5)).unwrap();
                }
            }
        });
        let mut watch = Watch(
            command(root.path())
                .args(["api", "watch", method])
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .unwrap(),
        );
        let stdout = watch.0.stdout.take().unwrap();
        let (lines, receive) = std::sync::mpsc::channel();
        let reader = std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().take(3) {
                lines.send(line.unwrap()).unwrap();
            }
        });
        let values: Vec<serde_json::Value> = (0..3)
            .map(|_| {
                let line = receive
                    .recv_timeout(Duration::from_secs(5))
                    .unwrap_or_else(|e| {
                        panic!(
                            "watch output ended: {e}; child status: {:?}",
                            watch.0.try_wait().unwrap()
                        )
                    });
                serde_json::from_str(&line).unwrap()
            })
            .collect();
        assert_eq!(values[0]["result"]["snapshot"]["rev"], 1);
        assert_eq!(values[1]["result"]["snapshot"]["rev"], 2);
        assert_eq!(values[2]["event"], "heartbeat");
        drop(watch);
        release.send(()).unwrap();
        reader.join().unwrap();
        server.join().unwrap();
    }
}
