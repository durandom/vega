//! Notify's complete registry path. Every socket and config belongs to a scratch child.
use super::*;
use std::cell::Cell;
use vega_notify::{Ask, Channel, Class, Config, Receipt, Round, Sent, Ui, Why};

struct Phone(Cell<usize>);
impl Channel for Phone {
    fn name(&self) -> &str {
        "ntfy"
    }
    fn class(&self) -> Class {
        Class::Remote
    }
    fn send(&self, _: &Ask, _: Why) -> Result<Receipt, vega_herdr::Failure> {
        self.0.set(self.0.get() + 1);
        Ok(Receipt {
            at: 0,
            level: "info".into(),
        })
    }
}
fn route(config: &Config, phone: &Phone) -> Sent {
    let mut sent = Sent::default();
    Round {
        host: "fixture",
        local: true,
        toast_only: false,
        view: &vega_registry::View::default(),
        config,
        now: 100,
    }
    .deliver(
        &[Ask {
            host: "fixture".into(),
            id: 1000,
            kind: "ask".into(),
            level: Some("info".into()),
            ..Default::default()
        }],
        &[&Ui, phone],
        &mut sent,
        |_| false,
        |_| Ok(()),
    )
    .unwrap();
    sent
}

#[test]
fn notify_fans_out_and_falls_through_missing_down_and_stalled_vegad() {
    const CHILD: &str = "VEGA_NOTIFY_UI_TEST";
    if std::env::var_os(CHILD).is_none() {
        let dir = tempfile::tempdir().unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "api::notify_ui_tests::notify_fans_out_and_falls_through_missing_down_and_stalled_vegad", "--nocapture"])
            .env(CHILD, "1").env("XDG_RUNTIME_DIR", dir.path())
            .env("XDG_CONFIG_HOME", dir.path().join("config"))
            .env("XDG_STATE_HOME", dir.path().join("state"))
            .output().unwrap();
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }
    let root = PathBuf::from(std::env::var_os("XDG_CONFIG_HOME").unwrap()).join("vega");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("api.toml"), "ui = false\n").unwrap();
    let path = vega_api::endpoint().unwrap();
    let server = start_at(&path, Published::default(), "fixture".into(), || {
        ("local".into(), None, None)
    })
    .unwrap();
    let mut screens: Vec<_> = ["first", "second"]
        .iter()
        .map(|kind| {
            let mut client = vega_api::Client::connect(&path).unwrap();
            client
                .call(
                    "ui.register",
                    json!({"kind":kind,"host":"fixture","can":["toast"]}),
                )
                .unwrap();
            client
        })
        .collect();
    let send = std::thread::spawn(|| {
        Ui.send(
            &Ask {
                title: "both screens".into(),
                cmd: Some("a command".into()),
                bead: Some("a bead".into()),
                ..Default::default()
            },
            Why::Raise,
        )
        .unwrap();
    });
    for screen in &mut screens {
        let event = screen.event().unwrap();
        assert_eq!(event.event, "ui.toast");
        assert_eq!(event.data["title"], "both screens");
        assert_eq!(event.data["body"], "a command\na bead");
        screen
            .call(
                "ui.event",
                json!({"event":"done","request":event.data["request"]}),
            )
            .unwrap();
    }
    send.join().unwrap();
    for screen in &mut screens {
        screen
            .call(
                "ui.register",
                json!({"kind":"fixture","host":"fixture","can":[]}),
            )
            .unwrap();
    }
    let mut config = Config::default();
    config.channels.insert("ntfy".into(), Default::default());
    let phone = Phone(Cell::new(0));
    let sent = route(&config, &phone);
    assert_eq!(phone.0.get(), 1);
    assert!(sent.receipts.keys().all(|key| key.contains("/ntfy/")));
    drop(server);
    let started = Instant::now();
    route(&config, &phone);
    assert_eq!(phone.0.get(), 2);
    assert!(started.elapsed() < Duration::from_secs(8));
    // A listener that accepts but never answers hello must share the same total budget.
    let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
    let stalled = std::thread::spawn(move || {
        use std::io::Read;
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(8)))
            .unwrap();
        let mut bytes = vec![];
        match stream.read_to_end(&mut bytes) {
            Ok(_) => {}
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::ConnectionReset | io::ErrorKind::BrokenPipe
                ) => {}
            Err(e) => panic!("{e}"),
        }
    });
    let started = Instant::now();
    route(&config, &phone);
    assert_eq!(phone.0.get(), 3);
    assert!(started.elapsed() < Duration::from_secs(8));
    stalled.join().unwrap();
}
