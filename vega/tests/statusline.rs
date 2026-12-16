use serde_json::json;
use std::fs;
use std::io::Write;
use std::process::{Command, Stdio};

#[test]
fn pipe_mode_renders_claude_and_agy_lines_and_degrades_gracefully() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let state = dir.path().join("state");
    let config = dir.path().join("config");
    let repo = dir.path().join("repo");
    fs::create_dir_all(home.join(".claude")).unwrap();
    fs::create_dir_all(state.join("vega")).unwrap();
    fs::create_dir_all(config.join("vega")).unwrap();
    fs::create_dir_all(repo.join(".git")).unwrap();
    fs::write(
        repo.join(".git/HEAD"),
        "ref: refs/heads/vega-m7q6m-statusline\n",
    )
    .unwrap();
    fs::write(
        state.join("vega/statusline.json"),
        json!({
            "schema": 1,
            "at": 1797433551950u64,
            "terminals": {
                "t2nv": {
                    "role": "sentinel",
                    "project": "vega",
                    "bead": "vega-m7q6m",
                    "parent": "t6p",
                    "mail": "✉ 2",
                    "git": "✓",
                    "effort": "medium"
                }
            }
        })
        .to_string(),
    )
    .unwrap();

    // AGY pipe invocation (4-col chrome subtracted from COLUMNS=94 -> 90 cols).
    let mut child = Command::new(env!("CARGO_BIN_EXE_vega"))
        .arg("statusline")
        .env_clear()
        .env("HOME", &home)
        .env("XDG_STATE_HOME", &state)
        .env("XDG_CONFIG_HOME", &config)
        .env("HC_TERMINAL_ID", "t2nv")
        .env("COLUMNS", "94")
        .env("NO_COLOR", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(
            json!({
                "conversation_id": "agy-conv-1",
                "model": {"id": "MODEL_M26", "display_name": "Gemini 4 Carbon (Medium)"},
                "workspace": {"current_dir": repo},
                "context_window": {"used_percentage": 18.0, "context_window_size": 1_048_576}
            })
            .to_string()
            .as_bytes(),
        )
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    let line = String::from_utf8(out.stdout).unwrap();
    let trimmed = line.trim_end_matches('\n');
    assert!(
        trimmed.starts_with("carbon med · ━╸────── 18%/1M · \u{e0a0} vega-m7q6m-statusline ✓"),
        "{trimmed}"
    );
    assert!(trimmed.ends_with("vega-m7q6m · ↑t6p · ✉ 2"), "{trimmed}");
    assert_eq!(trimmed.chars().count(), 90, "{trimmed}");

    // Empty and malformed stdin exit 0 cleanly without panicking.
    for input in ["", "{not-json"] {
        let mut c = Command::new(env!("CARGO_BIN_EXE_vega"))
            .arg("statusline")
            .current_dir(dir.path())
            .env_clear()
            .env("HOME", &home)
            .env("XDG_STATE_HOME", &state)
            .env("XDG_CONFIG_HOME", &config)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        c.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
        let o = c.wait_with_output().unwrap();
        assert!(o.status.success());
    }

    // TOON status view and bad flag exit code 2.
    let status = Command::new(env!("CARGO_BIN_EXE_vega"))
        .args(["statusline", "status"])
        .current_dir(&repo)
        .env_clear()
        .env("HOME", &home)
        .env("XDG_STATE_HOME", &state)
        .env("XDG_CONFIG_HOME", &config)
        .env("HC_TERMINAL_ID", "t2nv")
        .output()
        .unwrap();
    assert!(status.status.success());
    let status_out = String::from_utf8(status.stdout).unwrap();
    assert!(status_out.contains("bin: "), "{status_out}");
    assert!(
        status_out.contains("terminal{id,source,role,project,bead,parent,mail,git,branch}:"),
        "{status_out}"
    );
    assert!(
        status_out.contains(
            "t2nv,statusline.json,sentinel,vega,vega-m7q6m,t6p,✉ 2,✓,vega-m7q6m-statusline"
        ),
        "{status_out}"
    );
    assert!(
        status_out.contains("units[4]{unit,target,state}:"),
        "{status_out}"
    );
    assert!(
        status_out.contains("claude.statusline,~/.claude/settings.json,missing"),
        "{status_out}"
    );
    assert!(
        status_out.contains("vega config diff statusline"),
        "{status_out}"
    );

    let bad = Command::new(env!("CARGO_BIN_EXE_vega"))
        .args(["statusline", "--unknown"])
        .env_clear()
        .env("HOME", &home)
        .output()
        .unwrap();
    assert_eq!(bad.status.code(), Some(2));
    assert!(String::from_utf8(bad.stdout)
        .unwrap()
        .contains("error{code,message,hint}:"));
}
