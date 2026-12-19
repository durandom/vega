//! `vega-gate` on fixture repos with fake bd, vega and hc.
#![cfg(unix)]

mod common;

use std::fs;
use std::os::unix::net::UnixDatagram;
use std::path::Path;
use std::process::{Command, Output};

use common::{fakes, git, log, repo};

fn run(work: &Path, tmp: &Path, env: &[(&str, &str)], args: &[&str]) -> Output {
    common::git_env();
    let mut c = Command::new(env!("CARGO_BIN_EXE_vega-gate"));
    c.args(args)
        .current_dir(work)
        .env("HOME", tmp)
        .env("XDG_STATE_HOME", tmp.join("state"))
        .env("XDG_CACHE_HOME", tmp.join("cache"))
        .env("VEGA_TOKEN_BURN", "/nonexistent/token-burn")
        .env("FAKE_LOG", tmp)
        .env_remove("HC_TERMINAL_ID")
        .env_remove("CLAUDE_CODE_SESSION_ID")
        .env_remove("CODEX_THREAD_ID");
    for (k, v) in fakes(tmp) {
        c.env(k, v);
    }
    for (k, v) in env {
        c.env(k, v);
    }
    c.output().unwrap()
}

fn out(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

const AUTHOR: [(&str, &str); 1] = [("HC_TERMINAL_ID", "t1")];
const REVIEWER: [(&str, &str); 1] = [("HC_TERMINAL_ID", "t11")];

/// The saved review of reviewer terminal `pane`.
fn state_of(tmp: &Path, pane: &str) -> Option<serde_json::Value> {
    fs::read_dir(tmp.join("state/vega/gate"))
        .ok()?
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        .filter_map(|e| serde_json::from_str(&fs::read_to_string(e.path()).ok()?).ok())
        .find(|v: &serde_json::Value| v["pane"] == pane)
}

/// The fake hc's reviewer spawns.
fn spawns(tmp: &Path) -> Vec<String> {
    log(tmp, "hc")
        .lines()
        .filter(|l| l.starts_with("run "))
        .map(String::from)
        .collect()
}

/// A feature branch with one reviewed commit by claude.
fn feature(tmp: &Path) -> std::path::PathBuf {
    let work = repo(tmp);
    git(&work, &["checkout", "-q", "-b", "feat/login"]);
    common::write(&work, "src/a.rs", "fn a() { 1 }\n");
    git(&work, &["add", "-A"]);
    git(
        &work,
        &[
            "commit",
            "-q",
            "-m",
            "a1",
            "--trailer",
            "Assisted-by: claude:claude-opus-5-5",
        ],
    );
    work
}

#[test]
fn check_shows_the_missing_segment_and_writes_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let work = feature(tmp.path());
    let o = run(&work, tmp.path(), &[], &["check"]);
    let s = out(&o);
    assert!(o.status.success(), "{s}");
    assert!(s.contains("target origin/HEAD"), "{s}");
    assert!(s.contains("segments[1]"), "{s}");
    assert!(s.contains(",code,missing"), "{s}");
    assert!(s.contains("result: review needed (1 segments)"), "{s}");
    assert!(log(tmp.path(), "bd")
        .lines()
        .all(|l| l.starts_with("list ")));
    assert!(log(tmp.path(), "vega").is_empty());
}

#[test]
fn start_spawns_a_non_author_reviewer_in_a_clone() {
    let tmp = tempfile::tempdir().unwrap();
    let work = feature(tmp.path());
    let head = git(&work, &["rev-parse", "HEAD"]);
    let target = git(&work, &["rev-parse", "origin/main"]);
    // The author's local main differs from the push target. A shared clone's
    // origin/main points to that local branch, so it must not scope the review.
    git(&work, &["branch", "-f", "main", &head]);
    let o = run(&work, tmp.path(), &AUTHOR, &["start"]);
    let s = out(&o);
    assert!(o.status.success(), "{s}");
    let st = state_of(tmp.path(), "t11").unwrap();
    // claude wrote it (terminal and trailer): the first candidate, codex, reviews.
    assert!(
        s.contains(&format!(
            "result: review running in tab gate-{} (codex m-codex)",
            st["review"].as_str().unwrap()
        )),
        "{s}"
    );
    let spawn = spawns(tmp.path()).remove(0);
    assert!(
        spawn.contains("env VEGA_GATE_ROLE=reviewer codex") && spawn.contains("-m m-codex"),
        "{spawn}"
    );

    let bd = log(tmp.path(), "bd");
    let create = bd.lines().find(|l| l.starts_with("create")).unwrap();
    assert!(
        create.contains("--labels gate --external-ref gate:"),
        "{create}"
    );
    assert!(create.contains("\"verdict\":\"running\""), "{create}");
    assert!(create.contains("--status in_progress"), "{create}");
    assert!(
        bd.contains("update gate-1 --set-metadata reviewer_pane=t11"),
        "{bd}"
    );

    assert_eq!(st["author_pane"], "t1");
    assert_eq!(st["beads"][0], "gate-1");
    let clone = Path::new(st["clone"].as_str().unwrap());
    assert!(clone.starts_with(tmp.path().join("cache/vega/gate/clones")));
    assert_eq!(git(clone, &["rev-parse", "HEAD"]), head);
    // The rubric comes from the target, the prompt names the diff and the author.
    let work_dir = Path::new(st["work"].as_str().unwrap());
    assert_eq!(
        fs::read_to_string(work_dir.join("rubric/code/SKILL.md")).unwrap(),
        "# rubric v1\n"
    );
    let prompt = fs::read_to_string(work_dir.join("prompt.md")).unwrap();
    assert_eq!(git(clone, &["rev-parse", "origin/main"]), head);
    assert!(
        prompt.contains(&format!("target {target}, base {target}")),
        "{prompt}"
    );
    assert!(
        prompt.contains(&format!("git diff {target} {head} --")),
        "{prompt}"
    );
    assert!(
        prompt.contains(&format!("Rubric (from {target},")),
        "{prompt}"
    );
    assert!(!prompt.contains("origin/main"), "{prompt}");
    assert!(prompt.contains("':(glob)src/**'"), "{prompt}");
    assert!(prompt.contains("hc send t1"), "{prompt}");
    assert!(prompt.contains("vega-gate' verdict pass|fail"), "{prompt}");
}

#[test]
fn new_head_replaces_the_reviewer_and_refuses_its_unread_stale_verdict() {
    let tmp = tempfile::tempdir().unwrap();
    let work = feature(tmp.path());
    // Two initial segments must survive a later replacement of their reviewer.
    git(&work, &["checkout", "-q", "-b", "side"]);
    common::commit(&work, "src/b.rs", "fn b() {}\n", "side");
    git(&work, &["checkout", "-q", "feat/login"]);
    git(
        &work,
        &["merge", "-q", "--no-ff", "side", "-m", "merge side"],
    );
    let prior = git(&work, &["rev-parse", "HEAD"]);
    let first = run(&work, tmp.path(), &AUTHOR, &["start"]);
    assert!(first.status.success(), "{}", out(&first));
    let head = common::commit(&work, "src/a.rs", "fn a() { 2 }\n", "fix");
    // Another author terminal taking over the same checkout still replaces the old review.
    let env = [("HC_TERMINAL_ID", "t2")];
    let second = run(&work, tmp.path(), &env, &["start"]);
    assert!(second.status.success(), "{}", out(&second));
    assert_eq!(spawns(tmp.path()).len(), 2);
    let hc = log(tmp.path(), "hc");
    assert!(!hc.contains("send "), "{hc}");
    assert!(hc.contains("kill t11"), "{hc}");
    assert!(state_of(tmp.path(), "t11").is_none());
    let replacement = state_of(tmp.path(), "t12").unwrap();
    assert_eq!(replacement["head"], head);
    assert_eq!(replacement["author_pane"], "t2");
    let generation = replacement["review"].as_str().unwrap();
    assert_eq!(
        Path::new(replacement["clone"].as_str().unwrap()),
        tmp.path().join("cache/vega/gate/clones").join(generation)
    );
    assert_eq!(
        Path::new(replacement["work"].as_str().unwrap()),
        tmp.path().join("cache/vega/gate").join(generation)
    );
    assert_ne!(generation, &replacement["keys"][0].as_str().unwrap()[..12]);
    let prompt =
        fs::read_to_string(Path::new(replacement["work"].as_str().unwrap()).join("prompt.md"))
            .unwrap();
    assert!(prompt.contains(&head), "{prompt}");
    assert_ne!(prior, head);
    // No mail acknowledgement: the original pane attempts both old verdicts.
    // Neither can touch the fresh generation's beads or count as a new-head pass.
    let before = log(tmp.path(), "bd");
    for verdict in ["pass", "fail"] {
        let stale = run(&work, tmp.path(), &REVIEWER, &["verdict", verdict]);
        assert_eq!(stale.status.code(), Some(1), "{}", out(&stale));
        assert!(out(&stale).contains("runs no gate review"));
        assert_eq!(log(tmp.path(), "bd"), before);
    }
    // Return real per-key running records for the unchanged segments, rather
    // than the fake tool's default empty lookup. The new direct key has none.
    let previous = replacement.clone();
    for (key, bead) in previous["keys"]
        .as_array()
        .unwrap()
        .iter()
        .zip(previous["beads"].as_array().unwrap())
    {
        let record = serde_json::json!([{
            "id": bead, "status": "in_progress",
            "metadata": {"verdict": "running", "started_at": previous["started_at"].as_i64().unwrap().to_string()}
        }]);
        fs::write(
            tmp.path()
                .join(format!("bd-key-gate:{}.json", key.as_str().unwrap())),
            record.to_string(),
        )
        .unwrap();
    }
    // A new bare codex trailer makes the running codex reviewer ineligible.
    common::commit(
        &work,
        "src/a.rs",
        "fn a() { 3 }\n",
        "fix\n\nAssisted-by: codex",
    );
    let third = run(&work, tmp.path(), &env, &["start"]);
    assert!(third.status.success(), "{}", out(&third));
    let spawns = spawns(tmp.path());
    assert_eq!(spawns.len(), 3, "{spawns:?}");
    assert!(
        spawns[2].contains("env VEGA_GATE_ROLE=reviewer pi"),
        "{spawns:?}"
    );
    assert!(log(tmp.path(), "hc").contains("kill t12"));
    assert!(log(tmp.path(), "bd").contains("superseded by a fresh review"));
    let st = state_of(tmp.path(), "t13").unwrap();
    // The replacement gets the new direct segment plus both unchanged segments.
    assert_eq!(st["keys"].as_array().unwrap().len(), 3);
    assert_eq!(st["beads"].as_array().unwrap().len(), 3);
}

#[test]
fn verdict_authorized_just_before_supersession_is_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let work = feature(tmp.path());
    reviewer_state(tmp.path(), &work, "codex");
    // Count the gets of one authorization: a wrong label is refused at its last get.
    fs::write(tmp.path().join("hc-review"), "other").unwrap();
    let refused = run(&work, tmp.path(), &REVIEWER, &["verdict", "pass"]);
    assert!(out(&refused).contains("review label differs"));
    let gets = fs::read_to_string(tmp.path().join("hc-get-n")).unwrap();
    fs::remove_file(tmp.path().join("hc-get-n")).unwrap();
    fs::remove_file(tmp.path().join("hc.log")).unwrap();
    fs::write(tmp.path().join("hc-review"), "r").unwrap();
    // authorize loads the old generation, then the terminal lookup races with
    // start revoking it. give must recheck before any bead mutation or mail.
    fs::write(tmp.path().join("revoke-at"), gets).unwrap();
    fs::write(
        tmp.path().join("revoke-state"),
        tmp.path()
            .join("state/vega/gate/hc-743131.json")
            .to_str()
            .unwrap(),
    )
    .unwrap();
    let stale = run(&work, tmp.path(), &REVIEWER, &["verdict", "pass"]);
    assert_eq!(stale.status.code(), Some(1), "{}", out(&stale));
    assert!(out(&stale).contains("review superseded or finished"));
    assert!(log(tmp.path(), "bd").is_empty());
    assert!(!log(tmp.path(), "hc").contains("send "));
}

#[test]
fn current_generation_pass_is_accepted() {
    let tmp = tempfile::tempdir().unwrap();
    let work = feature(tmp.path());
    let started = run(&work, tmp.path(), &AUTHOR, &["start"]);
    assert!(started.status.success(), "{}", out(&started));
    let review = state_of(tmp.path(), "t11").unwrap();
    fs::write(
        tmp.path().join("hc-review"),
        review["review"].as_str().unwrap(),
    )
    .unwrap();
    let verdict = run(&work, tmp.path(), &REVIEWER, &["verdict", "pass"]);
    assert!(verdict.status.success(), "{}", out(&verdict));
    assert!(log(tmp.path(), "bd").contains("update gate-1 --set-metadata verdict=pass"));
}

#[test]
fn gate_start_verifies_process_ancestry_without_a_terminal_id() {
    let tmp = tempfile::tempdir().unwrap();
    let work = feature(tmp.path());
    let o = run(
        &work,
        tmp.path(),
        &[("CODEX_THREAD_ID", "fixture"), ("TEST_GATE_ANCESTOR", "1")],
        &["start"],
    );
    assert!(o.status.success(), "{}", out(&o));
    assert!(!log(tmp.path(), "bd").contains("unreviewed"));
    assert_eq!(state_of(tmp.path(), "t11").unwrap()["author_pane"], "t1");
}

#[test]
fn gate_start_finds_a_core_ancestor_with_all_identity_hints_stripped() {
    let tmp = tempfile::tempdir().unwrap();
    let work = feature(tmp.path());
    // Keep the real process tree. Only substitute the name of the parent
    // in the optional lookup hint, independently of the fake hc PID data.
    common::script(
        tmp.path(),
        "ps",
        r#"if [ "$2" = "pid=,comm=" ]; then
    parents=${4#*,}
    printf '%s /fixture/herdr-core\n' "${parents%%,*}"
    exit 0
fi
exec /bin/ps "$@""#,
    );
    let (_, path) = fakes(tmp.path())
        .into_iter()
        .find(|(k, _)| k == "PATH")
        .unwrap();
    let path = std::env::join_paths(
        std::iter::once(tmp.path().to_owned()).chain(std::env::split_paths(&path)),
    )
    .unwrap();
    let o = run(
        &work,
        tmp.path(),
        &[
            ("PATH", path.to_str().unwrap()),
            ("TEST_GATE_ANCESTOR", "1"),
            ("HC_SCOPE", ""),
            ("HC_TERMINAL_SOCKET", ""),
            ("PI_SESSION_ID", ""),
        ],
        &["start"],
    );
    assert!(o.status.success(), "{}", out(&o));
    assert_eq!(state_of(tmp.path(), "t11").unwrap()["author_pane"], "t1");
    assert!(!log(tmp.path(), "bd").contains("unreviewed"));
}

#[test]
fn gate_start_cannot_skip_review_when_the_discovered_pid_changed() {
    let tmp = tempfile::tempdir().unwrap();
    let work = feature(tmp.path());
    fs::write(tmp.path().join("hc-stale"), "").unwrap();
    let o = run(
        &work,
        tmp.path(),
        &[("CODEX_THREAD_ID", "fixture"), ("TEST_GATE_ANCESTOR", "1")],
        &["start"],
    );
    assert!(!o.status.success(), "{}", out(&o));
    assert!(out(&o).contains("matching terminal changed"), "{}", out(&o));
    assert!(!log(tmp.path(), "bd").contains("unreviewed"));
    assert!(spawns(tmp.path()).is_empty());
}

#[test]
fn start_without_a_terminal_records_unreviewed_and_lets_it_through() {
    let tmp = tempfile::tempdir().unwrap();
    let work = feature(tmp.path());
    let o = run(&work, tmp.path(), &[], &["start"]);
    let s = out(&o);
    assert!(o.status.success(), "{s}");
    assert!(
        s.contains("not reviewed: no terminal, push not reviewed, recorded as gate-1"),
        "{s}"
    );
    let bd = log(tmp.path(), "bd");
    assert!(bd.contains("\"verdict\":\"unreviewed\""), "{bd}");
    assert!(bd.contains("close gate-1 --reason unreviewed: "), "{bd}");
    assert!(spawns(tmp.path()).is_empty());
}

#[test]
fn a_recorded_pass_needs_no_review() {
    let tmp = tempfile::tempdir().unwrap();
    let work = feature(tmp.path());
    fs::write(
        tmp.path().join("bd-list.json"),
        r#"[{"id":"gate-7","status":"closed","metadata":{"verdict":"pass"}}]"#,
    )
    .unwrap();
    let o = run(&work, tmp.path(), &AUTHOR, &["start"]);
    let s = out(&o);
    assert!(s.contains("result: pass (every segment has one)"), "{s}");
    assert!(log(tmp.path(), "vega").is_empty());
    assert!(spawns(tmp.path()).is_empty());
    let o = run(&work, tmp.path(), &[], &["check"]);
    assert!(out(&o).contains("pass gate-7"));
}

/// A state file as `start` writes it, for reviewer terminal t11 with review label `r`.
fn reviewer_state(tmp: &Path, work: &Path, kind: &str) {
    let clone = tmp.join("cache/vega/gate/clones/abc");
    fs::create_dir_all(&clone).unwrap();
    let st = serde_json::json!({
        "backend": "hc",
        "pane": "t11", "repo": work, "branch": "feat/login", "target": "origin/HEAD",
        "head": "0123456789", "base": "abc", "keys": ["k"], "beads": ["gate-1"],
        "review": "r", "author_pane": "t1", "clone": clone,
        "work": tmp.join("cache/vega/gate/abc"), "kind": kind, "model": "m-codex",
        "tab": "gate-r", "started_at": 1, "timeout_secs": 1200
    });
    fs::create_dir_all(tmp.join("state/vega/gate")).unwrap();
    fs::write(tmp.join("state/vega/gate/hc-743131.json"), st.to_string()).unwrap();
    fs::write(tmp.join("hc-review"), "r").unwrap();
}

#[test]
fn verdict_from_a_foreign_pane_is_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let work = feature(tmp.path());
    reviewer_state(tmp.path(), &work, "codex");
    // The author's own terminal has no review.
    let o = run(&work, tmp.path(), &AUTHOR, &["verdict", "pass"]);
    let s = out(&o);
    assert_eq!(o.status.code(), Some(1), "{s}");
    assert!(
        s.contains("only the reviewer pane t11 gives the verdict"),
        "{s}"
    );
    // The reviewer's terminal id with another review's label: not this review.
    fs::write(tmp.path().join("hc-review"), "other").unwrap();
    let o = run(&work, tmp.path(), &REVIEWER, &["verdict", "pass"]);
    let s = out(&o);
    assert_eq!(o.status.code(), Some(1), "{s}");
    assert!(
        s.contains("terminal review label differs from state"),
        "{s}"
    );
    assert!(!log(tmp.path(), "bd").contains("close"));
}

#[test]
fn verdict_from_the_reviewer_closes_beads_and_mails_the_author() {
    let tmp = tempfile::tempdir().unwrap();
    let work = feature(tmp.path());
    reviewer_state(tmp.path(), &work, "codex");
    let findings = tmp.path().join("f.jsonl");
    fs::write(
        &findings,
        r#"{"file":"src/a.rs","line":1,"rubric":"code","principle":"2","score":0,"fix":"add a test"}"#,
    )
    .unwrap();
    let env = REVIEWER;
    let f = findings.to_str().unwrap();
    // pass with a 0 is refused before anything is recorded.
    let o = run(
        &work,
        tmp.path(),
        &env,
        &["verdict", "pass", "--findings", f],
    );
    assert_eq!(o.status.code(), Some(1), "{}", out(&o));
    assert!(out(&o).contains("pass with a 0 finding"));
    assert!(log(tmp.path(), "bd").is_empty());

    let o = run(
        &work,
        tmp.path(),
        &env,
        &["verdict", "fail", "--findings", f],
    );
    let s = out(&o);
    assert!(o.status.success(), "{s}");
    assert!(s.contains("verdict: fail"), "{s}");
    // `vega gate` drops the review at once, not when the pane has closed.
    assert!(!tmp.path().join("state/vega/gate/hc-743131.json").exists());
    let bd = log(tmp.path(), "bd");
    assert!(bd.contains("update gate-1 --set-metadata verdict=fail --append-notes src/a.rs:1 code/2 0: add a test"), "{bd}");
    assert!(
        bd.contains("close gate-1 --reason fail by codex/m-codex (1 findings), head 0123456"),
        "{bd}"
    );
    let hc = log(tmp.path(), "hc");
    assert!(
        hc.contains("send t1 gate fail for feat/login@0123456 (codex/m-codex), 1 findings\n- src/a.rs:1 code/2 0: add a test\nNext: fix the findings, commit, then push again."),
        "{hc}"
    );
}

#[test]
fn a_missing_harness_is_skipped_with_a_hint() {
    let tmp = tempfile::tempdir().unwrap();
    let work = feature(tmp.path());
    // codex is not installed.
    let bin = tmp.path().join("bin");
    fs::create_dir_all(&bin).unwrap();
    for k in ["pi", "claude"] {
        common::script(&bin, k, "exit 0\n");
    }
    let path = bin.to_str().unwrap();
    let env = [("HC_TERMINAL_ID", "t1"), ("VEGA_GATE_HARNESS_PATH", path)];
    let o = run(&work, tmp.path(), &env, &["start"]);
    let s = out(&o);
    assert!(o.status.success(), "{s}");
    assert!(
        s.contains("vega gate: reviewer codex skipped: codex not on PATH"),
        "{s}"
    );
    assert!(s.contains("(pi m-xai)"), "{s}");
    let spawns = spawns(tmp.path());
    assert_eq!(spawns.len(), 1, "{spawns:?}");
    assert!(
        spawns[0].contains("env VEGA_GATE_ROLE=reviewer pi"),
        "{spawns:?}"
    );
}

#[test]
fn a_failed_spawn_falls_through_and_the_last_one_shows_its_cause() {
    let tmp = tempfile::tempdir().unwrap();
    let work = feature(tmp.path());
    fs::write(tmp.path().join("spawn-fail-codex"), "").unwrap();
    let o = run(&work, tmp.path(), &AUTHOR, &["start"]);
    let s = out(&o);
    assert!(o.status.success(), "{s}");
    assert!(
        s.contains("vega gate: reviewer codex did not start (command not found: codex"),
        "{s}"
    );
    assert!(s.contains("(pi m-xai)"), "{s}");
    let bd = log(tmp.path(), "bd");
    assert!(bd.contains("verdict=spawn-failed"), "{bd}");
    assert!(!bd.contains("abandoned"), "{bd}");

    // Every candidate fails: the gate fails with each spawn's cause and
    // records one abandon.
    let tmp = tempfile::tempdir().unwrap();
    let work = feature(tmp.path());
    for k in ["codex", "pi"] {
        fs::write(tmp.path().join(format!("spawn-fail-{k}")), "").unwrap();
    }
    let o = run(&work, tmp.path(), &AUTHOR, &["start"]);
    let s = out(&o);
    assert!(!o.status.success(), "{s}");
    assert!(
        s.contains("reviewer spawn failed (codex: spawn failed: command not found: codex"),
        "{s}"
    );
    assert!(s.contains("command not found: pi"), "{s}");
    assert!(s.contains("claude: author kind (model uncertain)"), "{s}");
    let creates = log(tmp.path(), "bd")
        .lines()
        .filter(|l| l.starts_with("create") && l.contains("\"verdict\":\"abandoned\""))
        .count();
    assert_eq!(creates, 1);
}

#[test]
fn hc_start_launches_visible_detached_reviewer_and_keeps_backend() {
    let tmp = tempfile::tempdir().unwrap();
    let work = feature(tmp.path());
    let o = run(&work, tmp.path(), &[("HC_TERMINAL_ID", "t1")], &["start"]);
    assert!(o.status.success(), "{}", out(&o));
    let calls = log(tmp.path(), "hc");
    let spawn = calls.lines().find(|l| l.contains("run --bg")).unwrap();
    assert!(
        spawn.contains("--no-parent --outlive-parent --name gate-"),
        "{spawn}"
    );
    assert!(spawn.contains("--label herdr.space=space-1 -- env VEGA_GATE_ROLE=reviewer codex --no-daemon --dangerously-bypass-approvals-and-sandbox"), "{spawn}");
    assert!(spawn.contains("--label vega.role=gate-reviewer --label vega.review="));
    let state: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(tmp.path().join("state/vega/gate/hc-743131.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(state["backend"], "hc");
    assert_eq!(state["author_pane"], "t1");
    assert_eq!(
        git(
            Path::new(state["clone"].as_str().unwrap()),
            &["rev-parse", "HEAD"]
        ),
        git(&work, &["rev-parse", "HEAD"])
    );
}

#[test]
fn hc_author_lookup_failure_before_spawn_creates_no_running_beads() {
    let tmp = tempfile::tempdir().unwrap();
    let work = feature(tmp.path());
    // Count the successful path's gets up to run, then fail the last get:
    // the author metadata lookup in spawn_review (after identity checks).
    let o = run(&work, tmp.path(), &[("HC_TERMINAL_ID", "t1")], &["start"]);
    assert!(o.status.success(), "{}", out(&o));
    let calls = log(tmp.path(), "hc");
    let gets = calls
        .lines()
        .take_while(|l| !l.starts_with("run "))
        .filter(|l| l.starts_with("get "))
        .count();

    let tmp = tempfile::tempdir().unwrap();
    let work = feature(tmp.path());
    fs::write(tmp.path().join("hc-get-fail-at"), gets.to_string()).unwrap();
    let o = run(&work, tmp.path(), &[("HC_TERMINAL_ID", "t1")], &["start"]);
    assert!(!o.status.success(), "{}", out(&o));
    assert!(out(&o).contains("author lookup failed"), "{}", out(&o));
    assert!(!log(tmp.path(), "hc").contains("run --bg"));
    assert!(!log(tmp.path(), "bd").contains("verdict=running"));
    let state = tmp.path().join("state/vega/gate");
    assert!(!state.exists() || fs::read_dir(state).unwrap().next().is_none());
}

#[test]
fn hc_stale_context_is_an_error_not_no_terminal_fail_open() {
    let tmp = tempfile::tempdir().unwrap();
    let work = feature(tmp.path());
    fs::write(tmp.path().join("hc-stale"), "").unwrap();
    let o = run(&work, tmp.path(), &[("HC_TERMINAL_ID", "t1")], &["start"]);
    assert!(!o.status.success(), "{}", out(&o));
    assert!(!log(tmp.path(), "bd").contains("unreviewed"));
    assert!(!log(tmp.path(), "hc").contains("run --bg"));
}

#[test]
fn hc_verdict_requires_label_and_ancestry_and_routes_directly_to_hc() {
    let tmp = tempfile::tempdir().unwrap();
    // Observe the detached command's exit, rather than counting calls while
    // cleanup is still running. The timeout is only a hung-process watchdog.
    let completion = UnixDatagram::bind(tmp.path().join("cleanup.sock")).unwrap();
    completion
        .set_read_timeout(Some(std::time::Duration::from_secs(60)))
        .unwrap();
    let bin = tmp.path().join("bin");
    fs::create_dir(&bin).unwrap();
    common::script(&bin, "nohup", include_str!("fixtures/nohup.sh"));
    let fake_path = fakes(tmp.path())
        .into_iter()
        .find(|(k, _)| k == "PATH")
        .unwrap()
        .1;
    let path = std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(&fake_path)))
        .unwrap();
    common::write(tmp.path(), "config/vega/mux.toml", "backend = \"hc\"\n");
    let config = tmp.path().join("config");
    let config = config.to_str().unwrap();
    let work = feature(tmp.path());
    let o = run(
        &work,
        tmp.path(),
        &[
            ("HC_TERMINAL_ID", "t1"),
            ("XDG_CONFIG_HOME", config),
            ("VEGA_MUX", "hc"),
        ],
        &["start"],
    );
    assert!(o.status.success(), "{}", out(&o));
    let state_file = tmp.path().join("state/vega/gate/hc-743131.json");
    let state: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&state_file).unwrap()).unwrap();
    let env = [
        ("HC_TERMINAL_ID", "t11"),
        ("XDG_CONFIG_HOME", config),
        ("VEGA_MUX", "hc"),
    ];
    let before = log(tmp.path(), "bd");
    let wrong_label = run(&work, tmp.path(), &env, &["verdict", "pass"]);
    assert!(!wrong_label.status.success(), "{}", out(&wrong_label));
    assert!(out(&wrong_label).contains("review label differs"));
    assert_eq!(log(tmp.path(), "bd"), before);
    fs::write(
        tmp.path().join("hc-review"),
        state["review"].as_str().unwrap(),
    )
    .unwrap();
    let no_context = run(
        &work,
        tmp.path(),
        &[("CODEX_THREAD_ID", "fixture"), ("TEST_GATE_ANCESTOR", "1")],
        &["verdict", "pass"],
    );
    assert!(!no_context.status.success(), "{}", out(&no_context));
    assert!(
        out(&no_context).contains("no terminal"),
        "{}",
        out(&no_context)
    );
    assert_eq!(log(tmp.path(), "bd"), before);
    fs::write(tmp.path().join("hc-stale"), "").unwrap();
    let stale = run(&work, tmp.path(), &env, &["verdict", "pass"]);
    assert!(!stale.status.success());
    assert_eq!(log(tmp.path(), "bd"), before);
    fs::remove_file(tmp.path().join("hc-stale")).unwrap();
    fs::write(tmp.path().join("hc-rm-busy"), "2").unwrap();
    let mut cleanup_env = env.to_vec();
    cleanup_env.push(("PATH", path.to_str().unwrap()));
    let verdict = run(&work, tmp.path(), &cleanup_env, &["verdict", "pass"]);
    assert!(verdict.status.success(), "{}", out(&verdict));
    assert!(out(&verdict).contains("t1 mailed"));
    assert!(log(tmp.path(), "hc").contains("send t1 gate pass"));
    assert!(log(tmp.path(), "hc").contains("Next: push again."));
    assert!(log(tmp.path(), "bd").contains("verdict=pass"));
    assert!(!state_file.exists());
    let mut status = [0; 16];
    let size = completion.recv(&mut status).unwrap_or_else(|e| {
        panic!(
            "detached cleanup did not complete: {e}; {}",
            log(tmp.path(), "hc")
        )
    });
    assert_eq!(&status[..size], b"0", "cleanup command failed");
    for key in ["clone", "work"] {
        assert!(!Path::new(state[key].as_str().unwrap()).exists(), "{key}");
    }
    assert_eq!(
        fs::read_to_string(tmp.path().join("hc-rm-busy")).unwrap(),
        "0"
    );
    let calls = log(tmp.path(), "hc");
    assert!(calls.contains("kill t11"), "{calls}");
    assert_eq!(
        calls.lines().filter(|l| *l == "rm t11").count(),
        3,
        "{calls}"
    );
}

#[test]
fn hc_replacement_kills_and_removes_the_old_reviewer() {
    let tmp = tempfile::tempdir().unwrap();
    let work = feature(tmp.path());
    let o = run(&work, tmp.path(), &[("HC_TERMINAL_ID", "t1")], &["start"]);
    assert!(o.status.success(), "{}", out(&o));
    common::commit(&work, "src/a.rs", "fn a() { 2 }", "second");
    fs::write(tmp.path().join("hc-rm-busy"), "2").unwrap();
    // Another author terminal retires the old review.
    let o = run(&work, tmp.path(), &[("HC_TERMINAL_ID", "t2")], &["start"]);
    assert!(o.status.success(), "{}", out(&o));
    let calls = log(tmp.path(), "hc");
    assert!(calls.contains("kill t11"), "{calls}");
    assert!(
        calls.lines().filter(|l| l.contains("rm t11")).count() >= 3,
        "{calls}"
    );
}

#[test]
fn hc_status_and_sentinel_guidance_follow_terminal_fields() {
    let tmp = tempfile::tempdir().unwrap();
    let work = feature(tmp.path());
    let env = [("HC_TERMINAL_ID", "t1")];
    let started = run(&work, tmp.path(), &env, &["start"]);
    assert!(started.status.success(), "{}", out(&started));
    let state: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(tmp.path().join("state/vega/gate/hc-743131.json")).unwrap(),
    )
    .unwrap();
    let record = serde_json::json!([{"id": state["beads"][0], "status": "in_progress", "metadata": {"verdict": "running", "started_at": state["started_at"].as_i64().unwrap().to_string()}}]);
    fs::write(
        tmp.path().join(format!(
            "bd-key-gate:{}.json",
            state["keys"][0].as_str().unwrap()
        )),
        record.to_string(),
    )
    .unwrap();
    for (status, turn, sent, expected) in [
        (
            "blocked",
            0,
            true,
            "blocked at a dialog or question: hc read t11",
        ),
        (
            "idle",
            0,
            true,
            "stuck: idle without taking its prompt: hc read t11",
        ),
        (
            "idle",
            1,
            false,
            "stuck: idle without taking its prompt: hc read t11",
        ),
        ("working", 0, true, "working"),
        ("idle", 1, true, "idle"),
    ] {
        let info = serde_json::json!({"argv":[],"labels":{},"cwd":"/fixture","created_ms":0,"screen":"exact","cols":80,"rows":24,"address": "t11", "state": "live", "status": {"state": status}, "turn": turn, "first_message": {"sent": sent}});
        fs::write(tmp.path().join("hc-t11.json"), info.to_string()).unwrap();
        let home = run(&work, tmp.path(), &env, &[]);
        assert!(home.status.success(), "{}", out(&home));
        assert!(out(&home).contains(expected), "{}", out(&home));
        if status == "working" || (status == "idle" && turn == 1 && sent) {
            assert!(!out(&home).contains("stuck:"), "{}", out(&home));
        }
    }
    for (parent, role, expected) in [
        (Some("t2"), "", "name the verdict in your done report"),
        (None, "sentinel", "name the verdict in your done report"),
        (None, "", "push again"),
    ] {
        let author = serde_json::json!({"argv":[],"cwd":"/fixture","created_ms":0,"screen":"exact","cols":80,"rows":24,"address": "t1", "state": "live", "pid": std::process::id(), "parent": parent, "labels": {"vega.role": role}, "status": {"app": "claude-code", "state":"working"}});
        fs::write(tmp.path().join("hc-t1.json"), author.to_string()).unwrap();
        let running = run(&work, tmp.path(), &env, &["start"]);
        assert!(running.status.success(), "{}", out(&running));
        assert!(out(&running).contains(expected), "{}", out(&running));
    }
    fs::write(
        tmp.path().join("hc-t11.json"),
        r#"{"argv":[],"labels":{},"cwd":"/fixture","created_ms":0,"screen":"exact","cols":80,"rows":24,"address":"t11","state":"finished"}"#,
    )
    .unwrap();
    let home = run(&work, tmp.path(), &env, &[]);
    assert!(home.status.success(), "{}", out(&home));
    assert!(out(&home).contains(",gone"), "{}", out(&home));
}

fn two_abandons(tmp: &Path) {
    fs::write(
        tmp.join("bd-list.json"),
        r#"[{"id":"gate-1","status":"closed","metadata":{"verdict":"abandoned"}},
            {"id":"gate-2","status":"closed","metadata":{"verdict":"abandoned"}}]"#,
    )
    .unwrap();
}

#[test]
fn two_abandons_fail_open_and_name_retry() {
    let tmp = tempfile::tempdir().unwrap();
    let work = feature(tmp.path());
    two_abandons(tmp.path());
    let o = run(&work, tmp.path(), &AUTHOR, &["start"]);
    let s = out(&o);
    assert!(s.contains("review abandoned twice for"), "{s}");
    assert!(s.contains("vega gate start --retry"), "{s}");
    assert!(!s.contains("review running"), "{s}");
}

#[test]
fn retry_ignores_earlier_abandons_and_marks_the_new_bead() {
    let tmp = tempfile::tempdir().unwrap();
    let work = feature(tmp.path());
    two_abandons(tmp.path());
    let o = run(&work, tmp.path(), &AUTHOR, &["start", "--retry"]);
    let s = out(&o);
    assert!(o.status.success(), "{s}");
    assert!(!s.contains("abandoned twice"), "{s}");
    let bd = log(tmp.path(), "bd");
    assert!(s.contains("review running in tab"), "{s}");
    assert!(bd.contains("\"abandons_before_retry\":\"2\""), "{bd}");
    // Old beads are never rewritten.
    assert!(!bd.contains("verdict=superseded"), "{bd}");
    assert_eq!(
        bd.lines().filter(|l| l.starts_with("create")).count(),
        1,
        "{bd}"
    );
}

#[test]
fn only_abandons_after_the_latest_retry_count() {
    let tmp = tempfile::tempdir().unwrap();
    let work = feature(tmp.path());
    // Two old abandons, a retry that recorded them, one new abandon: below 2.
    fs::write(
        tmp.path().join("bd-list.json"),
        r#"[{"id":"gate-1","status":"closed","metadata":{"verdict":"abandoned"}},
            {"id":"gate-2","status":"closed","metadata":{"verdict":"abandoned"}},
            {"id":"gate-3","status":"closed","metadata":{"verdict":"abandoned","abandons_before_retry":"2"}}]"#,
    )
    .unwrap();
    let o = run(&work, tmp.path(), &AUTHOR, &["start"]);
    let s = out(&o);
    assert!(!s.contains("abandoned twice"), "{s}");
    assert!(s.contains("review running in tab"), "{s}");
}

#[test]
fn check_rejects_retry() {
    let tmp = tempfile::tempdir().unwrap();
    let work = feature(tmp.path());
    let o = run(&work, tmp.path(), &[], &["check", "--retry"]);
    assert_eq!(o.status.code(), Some(2));
}

#[test]
fn records_of_the_removed_tui_are_stale_and_never_acted_on() {
    let tmp = tempfile::tempdir().unwrap();
    let work = feature(tmp.path());
    let dir = tmp.path().join("state/vega/gate");
    fs::create_dir_all(&dir).unwrap();
    let clone = tmp.path().join("cache/vega/gate/clones/old");
    fs::create_dir_all(&clone).unwrap();
    let mut old = serde_json::json!({
        "pane": "w9:p5", "repo": work, "branch": "feat/login", "target": "origin/HEAD",
        "head": git(&work, &["rev-parse", "HEAD"]), "base": "abc", "keys": ["k"],
        "beads": ["gate-9"], "review": "r", "author_pane": "w1:p1", "clone": clone,
        "work": tmp.path().join("cache/vega/gate/old"), "kind": "codex", "model": "m-codex",
        "tab": "gate-feat-login", "started_at": 1, "timeout_secs": 1200
    });
    fs::write(dir.join("w9_p5.json"), old.to_string()).unwrap();
    old["backend"] = "herdr".into();
    old["pane"] = "w9:p6".into();
    fs::write(dir.join("w9_p6.json"), old.to_string()).unwrap();
    let home = run(&work, tmp.path(), &AUTHOR, &[]);
    assert!(home.status.success(), "{}", out(&home));
    assert!(!out(&home).contains("w9:p"), "{}", out(&home));
    let o = run(&work, tmp.path(), &AUTHOR, &["start"]);
    assert!(o.status.success(), "{}", out(&o));
    assert!(out(&o).contains("review running in tab"), "{}", out(&o));
    let hc = log(tmp.path(), "hc");
    assert!(!hc.contains("w9:p"), "{hc}");
    assert!(clone.exists());
    let bd = log(tmp.path(), "bd");
    assert!(!bd.contains("gate-9"), "{bd}");
}
