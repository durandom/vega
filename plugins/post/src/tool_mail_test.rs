//! Broker-mode tool mail must bypass inbox publishing on inbox-only hosts.
use std::os::unix::fs::PermissionsExt;
use std::process::Command;

use crate::{delivery::Delivery, Drafts};

/// Installs the fixture core as `<home>/bin/hc` with these live terminals
/// (id, status) and returns the directory for PATH. Run the test process with
/// `HOME=<home>` and `FAKE_PID` set; sends land in `<home>/prompts`.
pub(crate) fn fake_hc(home: &std::path::Path, terminals: &[(&str, &str)]) -> std::path::PathBuf {
    let bin = home.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let py = Command::new("python3")
        .args(["-c", "import sys; print(sys.executable)"])
        .output()
        .unwrap();
    let py = String::from_utf8(py.stdout).unwrap();
    let hc = bin.join("hc");
    std::fs::write(
        &hc,
        format!(
            "#!{}\n{}",
            py.trim(),
            include_str!("../tests/fixtures/hc-mail.py")
        ),
    )
    .unwrap();
    std::fs::set_permissions(&hc, std::fs::Permissions::from_mode(0o755)).unwrap();
    let terminals: Vec<_> = terminals
        .iter()
        .map(|(id, state)| {
            serde_json::json!({"argv":[],"labels":{},"created_ms":0,"screen":"exact","cols":80,"rows":24,
                "address":id,"state":"live","name":id,"cwd":home,"turn":0,
                "status":{"app":"claude-code","state":state}})
        })
        .collect();
    std::fs::write(
        home.join("hc.json"),
        serde_json::json!({"terminals":terminals}).to_string(),
    )
    .unwrap();
    bin
}

#[test]
fn inbox_only_broker_tool_mail_is_local_and_holds_busy_panes_and_drafts() {
    const FIXTURE: &str = "VEGA_TOOL_MAIL_FIXTURE";
    if std::env::var_os(FIXTURE).is_none() {
        let dir = tempfile::tempdir().unwrap();
        // hc reports t3 free already; the relay's own picture still says working.
        let bin = fake_hc(dir.path(), &[("t1", "idle"), ("t2", "done"), ("t3", "done")]);
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "tool_mail_test::inbox_only_broker_tool_mail_is_local_and_holds_busy_panes_and_drafts",
                "--nocapture",
            ])
            .env(FIXTURE, dir.path())
            .env("HOME", dir.path())
            .env("FAKE_PID", "1")
            .env("XDG_STATE_HOME", dir.path())
            .env("XDG_CONFIG_HOME", dir.path())
            .env("VEGA_POST_INBOX_ONLY", "deimos,puck")
            .env("PATH", format!("{}:{}", bin.display(), std::env::var("PATH").unwrap()))
            .env_remove("VEGA_MACHINE")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    // Deliberately allow publishing: a regression would ack and be visible
    // in the stream count, instead of hanging on a production ACL denial.
    let (_server, url) = crate::registry_read_test::start(dir.path(), "");
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let client = async_nats::connect(url).await.unwrap();
            let js = async_nats::jetstream::new(client);
            let mut d = Delivery::default();
            d.status("t1", "idle");
            d.status("t2", "done");
            d.status("t3", "working");
            d.status("invalid", "idle");
            let prompt_file =
                std::path::PathBuf::from(std::env::var_os(FIXTURE).unwrap()).join("prompts");
            let draft_screen =
                std::path::PathBuf::from(std::env::var_os(FIXTURE).unwrap()).join("hc-screen-t2");
            for host in ["deimos", "puck"] {
                let mut stream = js.create_stream(crate::stream_config(host)).await.unwrap();
                let mut drafts = Drafts::default();
                // A seeded cache entry expires after DRAFT_RECHECK: the five
                // t1 sends can outlast it under load. Keep the actual screen
                // drafted, so the first read or any refresh holds t2.
                std::fs::write(&draft_screen, "done\n› draft\n  GPT-6 · Ready\n").unwrap();
                let mut mail: Vec<_> = [
                    crate::hygiene::AGENT,
                    crate::ci::AGENT,
                    crate::bdsync::AGENT,
                    crate::upstream::AGENT,
                    vega_uber_msg::brief::DIGEST_AGENT,
                ]
                .into_iter()
                .map(|agent| (agent.to_string(), "t1".into(), "first\nsecond".into()))
                .collect();
                mail.extend(["t2", "t3", "invalid"].map(|pane| {
                    (
                        crate::ci::AGENT.to_string(),
                        pane.to_string(),
                        "waiting".into(),
                    )
                }));
                std::fs::write(&prompt_file, "").unwrap();
                let left = crate::deliver_tool_mail(&js, host, mail, &d, &mut drafts).await;
                assert_eq!(
                    left.iter().map(|(_, p, _)| p.as_str()).collect::<Vec<_>>(),
                    ["t2", "t3"]
                );
                let typed = std::fs::read_to_string(&prompt_file).unwrap();
                assert_eq!(typed.lines().count(), 5);
                assert!(typed.lines().all(|l| {
                    let sent: serde_json::Value = serde_json::from_str(l).unwrap();
                    let text = sent["text"].as_str().unwrap();
                    sent["pane"] == "t1" && text.starts_with('[') && text.ends_with("first | second")
                }));
                assert_eq!(
                    stream.info().await.unwrap().state.messages,
                    0,
                    "{host} must never publish tool mail"
                );

                // A later pass releases the held mail through the same local route.
                std::fs::remove_file(&draft_screen).unwrap();
                // Make the next pass refresh the cleared input without waiting
                // for the cache interval in wall time.
                drafts.seen.get_mut("t2").unwrap().2 -= crate::DRAFT_RECHECK;
                d.status("t3", "done");
                let left = crate::deliver_tool_mail(&js, host, left, &d, &mut drafts).await;
                assert!(left.is_empty());
                assert_eq!(
                    std::fs::read_to_string(&prompt_file)
                        .unwrap()
                        .lines()
                        .count(),
                    7
                );
                assert_eq!(stream.info().await.unwrap().state.messages, 0);
                d.status("t3", "working");
            }
            // Normal hosts retain broker mail even while the target is busy.
            let mut stream = js
                .create_stream(crate::stream_config("proteus"))
                .await
                .unwrap();
            std::fs::write(&prompt_file, "").unwrap();
            let left = crate::deliver_tool_mail(
                &js,
                "proteus",
                vec![(
                    crate::ci::AGENT.into(),
                    "t3".into(),
                    "broker mail".into(),
                )],
                &d,
                &mut Drafts::default(),
            )
            .await;
            assert!(left.is_empty());
            assert_eq!(stream.info().await.unwrap().state.messages, 1);
            assert_eq!(std::fs::read_to_string(&prompt_file).unwrap(), "");
        });
}
