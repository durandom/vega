//! Vegad schedules [`project_cycle`] independently for each clone every
//! few seconds (docs/design/beads-sync.md, Sync rules):
//!
//! - Pull every [`PULL_EVERY`] seconds and push if ahead. A journal change
//!   can trigger an earlier count, pull and push. Never force.
//! - Transient push failures delay further pushes for one to five minutes.
//!   Periodic pulls continue. A non-fast-forward races another writer and
//!   calls for a fresh pull on the next tick.
//! - A conflict or hard rejection stops the project until `vega bd resume`,
//!   and the caller raises an attention.
//! - A transient pull failure ([`Outcome::Retry`]): pulled again at once
//!   (fast-forwarded when bd says the remote tip is fast-forwardable), then
//!   an error retried on the next interval. A stop recorded
//!   for one (by an older vegad) lifts itself.

use std::fs;
use std::path::Path;
use std::time::Duration;

use crate::bd::{self, Counts, Outcome};
use crate::store::{self, Project, PushRetry, State};

pub const PULL_EVERY: i64 = 60;
const MAX_PUSH_DELAY: i64 = 5 * 60;

/// pull over the tailnet; a large first pull may take a while.
const NET_LIMIT: Duration = Duration::from_secs(420);
const SQL_LIMIT: Duration = Duration::from_secs(30);

/// The operations a cycle needs; [`Bd`] is the real one.
pub trait Ops {
    fn pull(&mut self, p: &Project) -> Outcome;
    fn push(&mut self, p: &Project) -> Outcome;
    fn counts(&mut self, p: &Project) -> Result<Counts, String>;
    /// [`bd::FAST_FORWARD_SQL`]: heals a [`bd::fast_forwardable`] pull.
    fn fast_forward(&mut self, p: &Project) -> Outcome;
    /// The newest mtime (ns) in the project's noms dir; 0 if unreadable.
    fn last_write(&mut self, p: &Project) -> u128;
}

/// Runs bd as `actor` (`<host>/vegad`).
pub struct Bd {
    pub actor: String,
}

impl Ops for Bd {
    fn pull(&mut self, p: &Project) -> Outcome {
        let mut c = bd::bd(p, &self.actor);
        match bd::pull_sql(bd::remote_user().as_deref()) {
            Some(sql) => c.args(["sql", &sql]),
            None => c.args(["dolt", "pull"]),
        };
        let outcome = bd::pull(c, NET_LIMIT);
        if let Outcome::Conflict(reason) = outcome {
            match crate::notes::recover(|sql| {
                let mut c = bd::bd(p, &self.actor);
                c.args(["sql", "--json", sql]);
                let r = bd::run(c, NET_LIMIT);
                if r.ok {
                    Ok(r.out)
                } else {
                    Err(bd::last_line(&r.out))
                }
            }) {
                Ok(()) => Outcome::Ok,
                Err(e) => Outcome::Conflict(format!("{reason}; notes recovery: {e}")),
            }
        } else {
            outcome
        }
    }

    fn push(&mut self, p: &Project) -> Outcome {
        bd::push(
            bd::bd(p, &self.actor),
            &p.database,
            bd::remote_user().as_deref(),
            bd::PUSH_LIMIT,
        )
    }

    fn fast_forward(&mut self, p: &Project) -> Outcome {
        let mut c = bd::bd(p, &self.actor);
        c.args(["sql", &bd::fast_forward_sql(bd::remote_user().as_deref())]);
        bd::pull(c, NET_LIMIT)
    }

    fn counts(&mut self, p: &Project) -> Result<Counts, String> {
        let mut c = bd::bd(p, &self.actor);
        c.args(["sql", "--json", bd::COUNTS_SQL]);
        let r = bd::run(c, SQL_LIMIT);
        bd::parse_counts(&r.out).ok_or_else(|| bd::last_line(&r.out))
    }

    fn last_write(&mut self, p: &Project) -> u128 {
        newest_mtime(&p.noms())
    }
}

pub fn newest_mtime(dir: &Path) -> u128 {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.metadata().ok()?.modified().ok())
        .filter_map(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .max()
        .unwrap_or(0)
}

/// What a cycle asks the caller to do.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Log(String),
    /// A project stopped syncing: tell its UAC (key, database, reason).
    Stopped {
        key: String,
        common: std::path::PathBuf,
        database: String,
        reason: String,
    },
}

/// Synchronous pass for the standalone example and tests.
pub fn cycle(now: i64, ops: &mut dyn Ops) -> Vec<Event> {
    store::projects()
        .iter()
        .flat_map(|p| project_cycle(now, p, ops))
        .collect()
}

/// One clone per worker. Skip a busy lock until the next tick, and hold
/// it from the fresh registration read through the state write.
pub fn project_cycle(now: i64, p: &Project, ops: &mut dyn Ops) -> Vec<Event> {
    let mut events = Vec::new();
    // An opt-in host must never transfer from a stale local registration.
    if vega_herdr::service_config::central_bd_path().is_some() {
        return vec![Event::Log(format!(
            "bd sync: {} skipped replication because bd-central.toml is present",
            p.key
        ))];
    }
    let _guard = match store::try_lock_project(&p.key, &p.common) {
        Ok(Some(guard)) => guard,
        Ok(None) => return events,
        Err(e) => {
            events.push(Event::Log(format!("bd sync: {} lock failed: {e}", p.key)));
            return events;
        }
    };
    // A deregister may have completed after the directory listing. Reload
    // under the lock, also picking up the latest resume request.
    let Some(p) = store::project(&p.key, &p.common) else {
        return events;
    };
    // A leftover direct registration is never a replication source, even
    // during rollback when the host config has already been removed.
    if p.remote.is_empty() {
        return events;
    }
    let mut s = store::state(&p.key, &p.common);
    // Identity resolution spawns several git processes. An idle or stopped
    // project needs no Git or bd probes. Validate again before any work,
    // so a changed identity can never reach a sync operation.
    if !work_due(now, &p, &s, ops) {
        return events;
    }
    if let Err(e) = p.validate_location() {
        if let Some(message) =
            vega_herdr::project::registered_diagnostic("bd sync", &p.key, &p.common, Some(&e))
        {
            events.push(Event::Log(format!("bd sync: {message}")));
        }
        return events;
    }
    vega_herdr::project::registered_diagnostic("bd sync", &p.key, &p.common, None);
    let before = s.clone();
    step(now, &p, &mut s, ops, &mut events);
    stamp_completion(&before, &mut s, crate::unix_now().max(now));
    if s != before {
        store::save_state(&p.key, &p.common, &s);
    }
    events
}

fn work_due(now: i64, p: &Project, s: &State, ops: &mut dyn Ops) -> bool {
    if s.is_stopped(p) && !s.stop_reason.as_deref().is_some_and(heals_itself) {
        return false;
    }
    s.stopped.is_some()
        || pull_due(now, s)
        || (s.push_retry.is_none() && ops.last_write(p) != s.seen_write)
}

fn pull_due(now: i64, s: &State) -> bool {
    // Crossing a push deadline triggers one early pull. If that pull fails,
    // keep the push delay for escalation and resume the normal pull interval.
    now - s.pull_tried >= PULL_EVERY
        || s.push_retry
            .is_some_and(|r| s.pull_tried < r.at && now >= r.at)
}

/// Transfers can outlive a whole retry interval. Date new stops and retry
/// delays from completion. Ordinary pulls must not move an existing deadline.
fn stamp_completion(before: &State, after: &mut State, completed: i64) {
    if after.stopped != before.stopped {
        after.stopped = after.stopped.map(|t| t.max(completed));
    }
    if after.push_retry != before.push_retry {
        if let Some(retry) = &mut after.push_retry {
            retry.at = completed.saturating_add(retry.delay_secs);
        }
    }
}

/// One project. Pure apart from `ops`, for the tests.
pub fn step(now: i64, p: &Project, s: &mut State, ops: &mut dyn Ops, ev: &mut Vec<Event>) {
    let heals = s.stop_reason.as_deref().is_some_and(heals_itself);
    if s.is_stopped(p) && !heals {
        return;
    }
    if s.stopped.is_some() {
        // Resumed, or stopped without a conflict (vegad before vega-lhc.130
        // stopped on transient pull failures): forget the stop, sync now.
        let how = if s.is_stopped(p) {
            "self-resumed"
        } else {
            "resumed"
        };
        s.stopped = None;
        s.stop_reason = None;
        s.push_retry = None;
        s.pull_tried = 0;
        ev.push(Event::Log(format!("bd sync: {} {how}", p.key)));
    }
    // Our own transfer can touch the journal. During backoff keep periodic
    // pulls, but never let journal churn trigger an early push.
    let due = pull_due(now, s);
    if !due && s.push_retry.is_some() {
        return;
    }
    let write = ops.last_write(p);
    let wrote = write != s.seen_write;
    if !due && !wrote {
        return;
    }
    // Recorded before our own pull or push touch the journal: a write in
    // between is never missed, ours costs one extra count.
    s.seen_write = write;
    if !due {
        match ops.counts(p) {
            Ok(c) if c.ahead == 0 => {
                set_counts(s, &c);
                return;
            }
            Ok(_) => {}
            Err(e) => return count_failed(p, s, now, e, ev),
        }
    }
    s.pull_tried = now;
    let mut pulled = ops.pull(p);
    let mut retried = false;
    if let Outcome::Retry(m) = &pulled {
        pulled = if bd::fast_forwardable(m) {
            ev.push(Event::Log(format!("bd sync: {} fast-forward: {m}", p.key)));
            ops.fast_forward(p)
        } else {
            ev.push(Event::Log(format!("bd sync: {} pull again: {m}", p.key)));
            ops.pull(p)
        };
        retried = true;
    }
    match pulled {
        Outcome::Ok => s.pulled = now,
        Outcome::Conflict(m) => return stop(p, s, now, format!("pull conflict: {m}"), ev),
        // The first try failed without a conflict: whatever the second says,
        // the next interval tries again.
        Outcome::Unreachable(m) | Outcome::Retry(m) => {
            s.error = Some(format!("pull: {m}"));
            return;
        }
        Outcome::Behind(m) | Outcome::Failed(m) if retried => {
            s.error = Some(format!("pull: {m}"));
            return;
        }
        Outcome::Behind(m) | Outcome::Failed(m) => {
            return stop(p, s, now, format!("pull failed: {m}"), ev)
        }
    }
    let c = match ops.counts(p) {
        Ok(c) => c,
        Err(e) => return count_failed(p, s, now, e, ev),
    };
    set_counts(s, &c);
    if c.ahead > 0 {
        if s.push_retry.is_some_and(|retry| now < retry.at) {
            return;
        }
        let previous = s.push_retry.take();
        match ops.push(p) {
            Outcome::Ok => {
                s.pushed = now;
                s.ahead = Some(0);
                ev.push(Event::Log(format!(
                    "bd sync: {} pushed {} commit(s)",
                    p.key, c.ahead
                )));
            }
            Outcome::Behind(m) => {
                // Another machine pushed between our pull and push: pull
                // again on the next tick.
                s.pull_tried = 0;
                s.error = Some(format!("push: {m}"));
                return;
            }
            Outcome::Unreachable(m) | Outcome::Retry(m) => {
                let delay_secs = previous.map_or(PULL_EVERY, |r| {
                    r.delay_secs
                        .saturating_mul(2)
                        .clamp(PULL_EVERY, MAX_PUSH_DELAY)
                });
                s.push_retry = Some(PushRetry {
                    at: now.saturating_add(delay_secs),
                    delay_secs,
                });
                s.error = Some(format!("push: {m}"));
                return;
            }
            Outcome::Conflict(m) | Outcome::Failed(m) => {
                return stop(p, s, now, format!("push failed: {m}"), ev)
            }
        }
    }
    s.push_retry = None;
    s.error = None;
    s.synced = now;
}

/// A stop whose reason is a transient failure, not a conflict.
fn heals_itself(reason: &str) -> bool {
    let r = bd::Run {
        ok: false,
        out: reason.to_string(),
        timed_out: false,
    };
    matches!(bd::classify(&r), Outcome::Retry(_))
}

/// A failed count is an error retried next time, except bd's identity
/// check: the database now holds another project's identity (two clones
/// seeded an empty remote at once), which no retry fixes.
fn count_failed(p: &Project, s: &mut State, now: i64, e: String, ev: &mut Vec<Event>) {
    if e.contains("IDENTITY MISMATCH") || e.contains("Do NOT run 'bd init'") {
        stop(p, s, now, format!("project identity mismatch: {e}"), ev);
    } else {
        s.error = Some(format!("count: {e}"));
    }
}

fn set_counts(s: &mut State, c: &Counts) {
    s.ahead = Some(c.ahead);
    s.behind = Some(c.behind);
    s.head = Some(c.head.clone());
}

fn stop(p: &Project, s: &mut State, now: i64, reason: String, ev: &mut Vec<Event>) {
    // A resume in this same second may have advanced past the clock.
    s.stopped = Some(now.max(p.resumed));
    s.push_retry = None;
    s.stop_reason = Some(reason.clone());
    s.error = None;
    ev.push(Event::Log(format!("bd sync: {} stopped: {reason}", p.key)));
    ev.push(Event::Stopped {
        key: p.key.clone(),
        common: p.common.clone(),
        database: p.database.clone(),
        reason,
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Fake {
        pull: Vec<Outcome>,
        push: Vec<Outcome>,
        ahead: u64,
        write: u128,
        calls: Vec<&'static str>,
    }

    impl Ops for Fake {
        fn pull(&mut self, _: &Project) -> Outcome {
            self.calls.push("pull");
            self.pull.pop().unwrap_or(Outcome::Ok)
        }
        fn push(&mut self, _: &Project) -> Outcome {
            self.calls.push("push");
            let o = self.push.pop().unwrap_or(Outcome::Ok);
            if o == Outcome::Ok {
                self.ahead = 0;
            }
            o
        }
        fn fast_forward(&mut self, _: &Project) -> Outcome {
            self.calls.push("ff");
            self.pull.pop().unwrap_or(Outcome::Ok)
        }
        fn counts(&mut self, _: &Project) -> Result<Counts, String> {
            self.calls.push("count");
            Ok(Counts {
                ahead: self.ahead,
                behind: 0,
                head: "h".into(),
            })
        }
        fn last_write(&mut self, _: &Project) -> u128 {
            self.write
        }
    }

    fn project() -> Project {
        Project {
            key: "k".into(),
            common: "/x/.git".into(),
            dir: "/x".into(),
            database: "X".into(),
            remote: "http://r/X".into(),
            bd: "/bin/bd".into(),
            data: "/x/.beads/dolt".into(),
            since: 0,
            resumed: 0,
        }
    }

    #[cfg(unix)]
    #[test]
    fn sync_push_uses_the_server_and_honors_transfer_overrides() {
        const MODE: &str = "VEGA_BD_PUSH_SELECTION_TEST";
        if let Ok(mode) = std::env::var(MODE) {
            let tmp = tempfile::tempdir().unwrap();
            let script = bd::testsrv::fake_dolt(
                tmp.path(),
                r#"
printf '%s\n' "$@" "$BEADS_ACTOR" "$BEADS_CLI_TRANSFER_TIMEOUT" > calls
[ "$*" = "dolt show --json" ] || exit 9
echo '{"backend":"dolt","embedded":false,"host":"127.0.0.1","port":4242,"database":"X","user":"local","tls":false,"connection_ok":true}'
"#,
            );
            let bin = tmp.path().join("bd");
            std::fs::rename(script, &bin).unwrap();
            bd::testsrv::fake_dolt(
                tmp.path(),
                r#"
set -u
printf '%s\n' "$@" >> calls
[ "$DOLT_CLI_PASSWORD" = "" ] || exit 8
echo '{"rows":[{"status":"0","message":"ok"}]}'
"#,
            );
            let p = Project {
                dir: tmp.path().to_owned(),
                bd: bin,
                ..project()
            };
            let mut ops = Bd {
                actor: "test/vegad".into(),
            };
            assert_eq!(ops.push(&p), Outcome::Ok);
            let calls = std::fs::read_to_string(tmp.path().join("calls")).unwrap();
            let (query, cli) = if mode == "user" {
                ("CALL DOLT_PUSH('--user', 'o''x', 'origin', 'main')", "73s")
            } else {
                ("CALL DOLT_PUSH('origin', 'main')", "1200s")
            };
            assert_eq!(
                calls.lines().collect::<Vec<_>>(),
                [
                    "dolt",
                    "show",
                    "--json",
                    "test/vegad",
                    cli,
                    "--host",
                    "127.0.0.1",
                    "--port",
                    "4242",
                    "--user",
                    "local",
                    "--use-db",
                    "X",
                    "--no-tls",
                    "sql",
                    "-r",
                    "json",
                    "-q",
                    query,
                ]
            );
            return;
        }
        for mode in ["default", "empty", "user"] {
            let mut cmd = std::process::Command::new(std::env::current_exe().unwrap());
            cmd.args([
                "--exact",
                "sync::tests::sync_push_uses_the_server_and_honors_transfer_overrides",
                "--nocapture",
            ])
            .env(MODE, mode)
            .env_remove("DOLT_REMOTE_USER")
            .env_remove("BEADS_CLI_TRANSFER_TIMEOUT")
            .env_remove("BEADS_DOLT_POOL_READ_TIMEOUT");
            if mode == "empty" {
                cmd.env("DOLT_REMOTE_USER", "");
            } else if mode == "user" {
                cmd.env("DOLT_REMOTE_USER", "o'x")
                    .env("BEADS_CLI_TRANSFER_TIMEOUT", "73s")
                    .env("BEADS_DOLT_POOL_READ_TIMEOUT", "84s");
            }
            let out = cmd.output().unwrap();
            assert!(out.status.success(), "{mode}: {out:?}");
            assert!(
                String::from_utf8_lossy(&out.stdout).contains("1 passed"),
                "{out:?}"
            );
        }
    }

    #[test]
    fn idle_cycle_does_not_spawn_identity_probes() {
        const FIXTURE: &str = "VEGA_BD_IDLE_CYCLE_FIXTURE";
        if std::env::var_os(FIXTURE).is_some() {
            // A nonexistent repository would make identity validation emit an
            // error. The idle/stopped passes must not resolve it at all.
            let p = project();
            assert!(store::save_project(&p));
            let idle = State {
                pull_tried: 1000,
                ..State::default()
            };
            assert!(store::save_state(&p.key, &p.common, &idle));
            let mut ops = Fake::default();
            for second in (0..60).step_by(5) {
                assert!(cycle(1000 + second, &mut ops).is_empty());
            }
            assert!(ops.calls.is_empty());
            assert_eq!(store::state(&p.key, &p.common), idle);
            let stopped = State {
                stopped: Some(1000),
                stop_reason: Some("pull conflict".into()),
                ..idle.clone()
            };
            assert!(store::save_state(&p.key, &p.common, &stopped));
            assert!(cycle(2000, &mut ops).is_empty());
            assert!(!work_due(2000, &p, &stopped, &mut ops));
            assert_eq!(store::state(&p.key, &p.common), stopped);
            assert!(work_due(1060, &p, &idle, &mut ops));
            ops.write = 1;
            assert!(work_due(1005, &p, &idle, &mut ops));
            let resumed = Project { resumed: 1001, ..p };
            assert!(work_due(1005, &resumed, &stopped, &mut ops));
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "sync::tests::idle_cycle_does_not_spawn_identity_probes",
                "--nocapture",
            ])
            .env(FIXTURE, "1")
            .env("HOME", root.path())
            .env("XDG_STATE_HOME", root.path().join("state"))
            .env("VEGA_POST_HOST", "fixture")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[test]
    fn immediate_resume_and_rejection_follow_the_lock_order_in_one_second() {
        let mut p = project();
        let before = State {
            stopped: Some(1000),
            stop_reason: Some("first rejection".into()),
            ..Default::default()
        };
        p.resume_after(&before, 1000);
        assert!(
            !before.is_stopped(&p),
            "the unlocked retry must take effect"
        );

        let mut s = before.clone();
        let mut ops = Fake {
            ahead: 1,
            push: vec![Outcome::Failed("second rejection".into())],
            ..Default::default()
        };
        step(1000, &p, &mut s, &mut ops, &mut Vec::new());
        stamp_completion(&before, &mut s, 1000);
        assert!(
            s.is_stopped(&p),
            "a new rejection must still stop the clone"
        );
        assert!(s.stop_reason.unwrap().contains("second rejection"));
    }

    #[test]
    fn slow_push_failure_remains_stopped_after_an_inflight_resume() {
        let mut p = project();
        let before = State {
            synced: 800,
            ..State::default()
        };
        let mut s = before.clone();
        let mut f = Fake {
            ahead: 6,
            push: vec![Outcome::Failed(
                "pre-push integrity check timed out (fsck)".into(),
            )],
            ..Fake::default()
        };
        step(1000, &p, &mut s, &mut f, &mut Vec::new());
        p.resumed = 1100; // operator resumed while fsck was still running
        stamp_completion(&before, &mut s, 1200);
        assert_eq!(s.label(&p), "stopped");
        assert!(s.stop_reason.as_deref().unwrap().contains("fsck"));
        f.calls.clear();
        step(1205, &p, &mut s, &mut f, &mut Vec::new());
        assert!(f.calls.is_empty());
        assert_eq!(s.label(&p), "stopped");
    }

    #[test]
    fn interval_pulls_and_pushes_when_ahead() {
        let p = project();
        let mut s = State::default();
        let mut f = Fake {
            ahead: 2,
            ..Fake::default()
        };
        let mut ev = Vec::new();
        step(1000, &p, &mut s, &mut f, &mut ev);
        assert_eq!(f.calls, ["pull", "count", "push"]);
        assert_eq!(
            (s.pulled, s.pushed, s.synced, s.ahead),
            (1000, 1000, 1000, Some(0))
        );
    }

    #[test]
    fn quiet_between_intervals() {
        let p = project();
        let mut s = State {
            pull_tried: 1000,
            seen_write: 5,
            ..State::default()
        };
        let mut f = Fake {
            write: 5,
            ..Fake::default()
        };
        step(1030, &p, &mut s, &mut f, &mut Vec::new());
        assert!(f.calls.is_empty());
    }

    #[test]
    fn a_write_counts_and_pushes_after_a_pull() {
        let p = project();
        let mut s = State {
            pull_tried: 1000,
            seen_write: 5,
            ..State::default()
        };
        let mut f = Fake {
            write: 6,
            ahead: 1,
            ..Fake::default()
        };
        step(1010, &p, &mut s, &mut f, &mut Vec::new());
        assert_eq!(f.calls, ["count", "pull", "count", "push"]);
        assert_eq!(s.seen_write, 6);
        // A write that is not ahead (a read touched the journal): count only.
        let mut f = Fake {
            write: 7,
            ..Fake::default()
        };
        step(1020, &p, &mut s, &mut f, &mut Vec::new());
        assert_eq!(f.calls, ["count"]);
    }

    #[test]
    fn declined_cells_reach_log_and_status() {
        let p = project();
        let mut s = State::default();
        let reason = "notes recovery declined [issue-1: notes, status; issue-2: title]; operator resolution required";
        let mut f = Fake {
            pull: vec![Outcome::Conflict(reason.into())],
            ..Fake::default()
        };
        let mut events = Vec::new();
        step(1000, &p, &mut s, &mut f, &mut events);
        assert!(events
            .iter()
            .any(|e| matches!(e, Event::Log(message) if message.contains(reason))));
        let (_, problem) = store::row(&p, &s, 1000);
        assert!(problem.unwrap().contains(reason));
    }

    #[test]
    fn conflict_stops_until_resumed() {
        let mut p = project();
        let mut s = State::default();
        let mut f = Fake {
            pull: vec![Outcome::Conflict("merge conflicts in issues".into())],
            ..Fake::default()
        };
        let mut ev = Vec::new();
        step(1000, &p, &mut s, &mut f, &mut ev);
        assert!(s.is_stopped(&p));
        assert!(ev.iter().any(|e| matches!(e, Event::Stopped { .. })));
        let mut f = Fake::default();
        step(2000, &p, &mut s, &mut f, &mut Vec::new());
        assert!(f.calls.is_empty(), "a stopped project does not sync");
        p.resumed = 2001;
        step(2002, &p, &mut s, &mut f, &mut Vec::new());
        assert_eq!(f.calls, ["pull", "count"]);
        assert!(s.stopped.is_none() && s.synced == 2002);
    }

    #[test]
    fn unreachable_is_an_error_not_a_stop() {
        let p = project();
        let mut s = State::default();
        let mut f = Fake {
            pull: vec![Outcome::Unreachable("code = Unavailable".into())],
            ..Fake::default()
        };
        step(1000, &p, &mut s, &mut f, &mut Vec::new());
        assert!(!s.is_stopped(&p));
        assert!(s.error.is_some());
        // Next interval succeeds and clears it.
        let mut f = Fake::default();
        step(1000 + PULL_EVERY, &p, &mut s, &mut f, &mut Vec::new());
        assert!(s.error.is_none());
    }

    /// vega-lhc.111: bd's auto-commit raced an agent's write (`cannot merge
    /// with uncommitted changes`): pulled again at once, no stop.
    #[test]
    fn a_transient_pull_failure_pulls_again() {
        let p = project();
        let mut s = State::default();
        let dirty = || Outcome::Retry("cannot merge with uncommitted changes".into());
        let mut f = Fake {
            pull: vec![dirty()],
            ..Fake::default()
        };
        let mut ev = Vec::new();
        step(1000, &p, &mut s, &mut f, &mut ev);
        assert_eq!(f.calls, ["pull", "pull", "count"]);
        assert!(!s.is_stopped(&p) && s.error.is_none() && s.synced == 1000);
        // Failing twice: an error, retried on the next interval; never a stop.
        let mut f = Fake {
            pull: vec![dirty(), dirty()],
            ..Fake::default()
        };
        step(1000 + PULL_EVERY, &p, &mut s, &mut f, &mut ev);
        assert_eq!(f.calls, ["pull", "pull"]);
        assert!(!s.is_stopped(&p) && s.error.is_some());
        assert!(!ev.iter().any(|e| matches!(e, Event::Stopped { .. })));
    }

    /// vega-lhc.130: ganymede stopped 22 h on a peer's push after bd's
    /// fetch; it fast-forwards instead. proteus stopped on a restarted
    /// local server; it pulls again.
    #[test]
    fn a_fast_forwardable_tip_heals_without_a_stop() {
        let p = project();
        let mut s = State::default();
        let mut f = Fake {
            pull: vec![Outcome::Retry(
                "pull merged nothing but the local branch is behind a fast-forwardable remote tip"
                    .into(),
            )],
            ..Fake::default()
        };
        let mut ev = Vec::new();
        step(1000, &p, &mut s, &mut f, &mut ev);
        assert_eq!(f.calls, ["pull", "ff", "count"]);
        assert!(!s.is_stopped(&p) && s.synced == 1000);
        let mut f = Fake {
            pull: vec![Outcome::Retry("invalid connection".into())],
            ..Fake::default()
        };
        step(1000 + PULL_EVERY, &p, &mut s, &mut f, &mut ev);
        assert_eq!(f.calls, ["pull", "pull", "count"]);
        assert!(!ev.iter().any(|e| matches!(e, Event::Stopped { .. })));
    }

    /// A stop an older vegad recorded for a transient failure lifts itself;
    /// a conflict's stop does not.
    #[test]
    fn a_stop_without_a_conflict_lifts_itself() {
        let p = project();
        let mut s = State {
            stopped: Some(900),
            stop_reason: Some("pull failed: invalid connection".into()),
            ..State::default()
        };
        let mut f = Fake::default();
        let mut ev = Vec::new();
        step(1000, &p, &mut s, &mut f, &mut ev);
        assert_eq!(f.calls, ["pull", "count"]);
        assert!(s.stopped.is_none() && s.synced == 1000);
        assert!(ev.contains(&Event::Log("bd sync: k self-resumed".into())));
        let mut s = State {
            stopped: Some(900),
            stop_reason: Some(
                "pull conflict: merge conflicts in issues require operator resolution".into(),
            ),
            ..State::default()
        };
        let mut f = Fake::default();
        step(1000, &p, &mut s, &mut f, &mut Vec::new());
        assert!(f.calls.is_empty() && s.is_stopped(&p));
    }

    #[test]
    fn a_failed_push_cannot_retry_on_each_journal_change() {
        let p = project();
        let mut s = State::default();
        let mut ops = Fake {
            ahead: 1,
            write: 1,
            push: vec![Outcome::Retry("invalid connection".into())],
            ..Default::default()
        };
        step(1000, &p, &mut s, &mut ops, &mut Vec::new());
        assert_eq!(ops.calls, ["pull", "count", "push"]);
        assert!(s.error.is_some() && !s.is_stopped(&p));
        ops.calls.clear();
        ops.write = 2;
        // A restart reloads the same delay from the per-clone state.
        let mut s: State = serde_json::from_slice(&serde_json::to_vec(&s).unwrap()).unwrap();
        assert!(!work_due(1015, &p, &s, &mut ops));
        step(1015, &p, &mut s, &mut ops, &mut Vec::new());
        assert!(ops.calls.is_empty());
        assert_eq!(s.seen_write, 1);
        step(1060, &p, &mut s, &mut ops, &mut Vec::new());
        assert_eq!(ops.calls, ["pull", "count", "push"]);
        assert_eq!(s.seen_write, 2);
        assert!(s.error.is_none());
    }

    #[test]
    fn push_backoff_starts_at_completion_keeps_pulling_and_resets_after_success() {
        let p = project();
        let mut state = State::default();
        let mut ops = Fake {
            ahead: 1,
            ..Fake::default()
        };
        let mut now = 1000;
        for delay in [60, 120, 240, 300, 300] {
            let before = state.clone();
            ops.calls.clear();
            ops.push.push(Outcome::Unreachable("i/o timeout".into()));
            step(now, &p, &mut state, &mut ops, &mut Vec::new());
            assert_eq!(ops.calls, ["pull", "count", "push"]);
            // Even a transfer that took 20 minutes gets a full delay.
            let completed = now + 1200;
            stamp_completion(&before, &mut state, completed);
            let retry = PushRetry {
                at: completed + delay,
                delay_secs: delay,
            };
            assert_eq!(state.push_retry, Some(retry));
            let before = state.clone();
            ops.calls.clear();
            ops.write += 1;
            step(completed + 5, &p, &mut state, &mut ops, &mut Vec::new());
            stamp_completion(&before, &mut state, completed + 6);
            assert_eq!(ops.calls, ["pull", "count"]);
            assert_eq!(state.push_retry, Some(retry));
            assert!(state.error.is_some() && !state.is_stopped(&p));
            now = retry.at;
        }
        ops.calls.clear();
        step(now, &p, &mut state, &mut ops, &mut Vec::new());
        assert_eq!(ops.calls, ["pull", "count", "push"]);
        assert!(state.push_retry.is_none() && state.error.is_none());
        assert_eq!(state.pushed, now);
        ops.write += 1;
        ops.ahead = 1;
        ops.push.push(Outcome::Retry("invalid connection".into()));
        step(now + 1, &p, &mut state, &mut ops, &mut Vec::new());
        assert_eq!(state.push_retry.unwrap().delay_secs, 60);
    }

    #[test]
    fn a_failed_pull_preserves_the_expired_push_backoff_without_spinning() {
        let p = project();
        let retry = PushRetry {
            at: 1200,
            delay_secs: 120,
        };
        for failures in [
            vec![Outcome::Unreachable("i/o timeout".into())],
            vec![
                Outcome::Retry("bad connection".into()),
                Outcome::Retry("invalid connection".into()),
            ],
            vec![
                Outcome::Failed("pull failed again".into()),
                Outcome::Retry("invalid connection".into()),
            ],
        ] {
            let mut s = State {
                push_retry: Some(retry),
                pull_tried: 1190,
                ..State::default()
            };
            let mut ops = Fake {
                ahead: 1,
                pull: failures,
                push: vec![Outcome::Unreachable("i/o timeout".into())],
                ..Default::default()
            };
            assert!(work_due(1200, &p, &s, &mut ops));
            step(1200, &p, &mut s, &mut ops, &mut Vec::new());
            assert_eq!(s.push_retry, Some(retry));
            assert!(s.error.as_deref().unwrap().starts_with("pull:"));
            ops.calls.clear();
            ops.write += 1;
            assert!(!work_due(1205, &p, &s, &mut ops));
            step(1205, &p, &mut s, &mut ops, &mut Vec::new());
            assert!(ops.calls.is_empty());
            assert!(work_due(1260, &p, &s, &mut ops));
            step(1260, &p, &mut s, &mut ops, &mut Vec::new());
            assert_eq!(ops.calls, ["pull", "count", "push"]);
            assert_eq!(s.push_retry.unwrap().delay_secs, 240);
        }
    }

    #[test]
    fn a_pull_that_finds_no_local_commits_clears_the_push_delay() {
        let p = project();
        let mut state = State {
            error: Some("push: i/o timeout".into()),
            push_retry: Some(PushRetry {
                at: 1200,
                delay_secs: 240,
            }),
            pull_tried: 960,
            ..State::default()
        };
        let mut ops = Fake::default();
        step(1020, &p, &mut state, &mut ops, &mut Vec::new());
        assert_eq!(ops.calls, ["pull", "count"]);
        assert!(state.push_retry.is_none() && state.error.is_none());
        assert_eq!(state.synced, 1020);
        ops.calls.clear();
        ops.ahead = 1;
        ops.write = 1;
        step(1025, &p, &mut state, &mut ops, &mut Vec::new());
        assert_eq!(ops.calls, ["count", "pull", "count", "push"]);
    }

    #[test]
    fn rejected_push_stops_but_behind_retries() {
        let p = project();
        let mut s = State::default();
        let mut f = Fake {
            ahead: 1,
            push: vec![Outcome::Behind(
                "tip of your current branch is behind".into(),
            )],
            ..Fake::default()
        };
        step(1000, &p, &mut s, &mut f, &mut Vec::new());
        assert!(!s.is_stopped(&p));
        assert_eq!(s.pull_tried, 0, "pulls again next tick");
        let mut f = Fake {
            ahead: 1,
            push: vec![Outcome::Failed("permission denied".into())],
            ..Fake::default()
        };
        let mut ev = Vec::new();
        step(1001, &p, &mut s, &mut f, &mut ev);
        assert!(s.is_stopped(&p));
    }
    #[test]
    fn cycle_skips_failed_or_changed_provisioned_locations_without_saving() {
        const MODE: &str = "VEGA_BD_CYCLE_GUARD_FIXTURE";
        if let Ok(mode) = std::env::var(MODE) {
            let root = std::path::PathBuf::from(std::env::var_os("HOME").unwrap());
            let dir = root.join("repo");
            std::fs::create_dir(&dir).unwrap();
            let git = |args: &[&str]| {
                assert!(std::process::Command::new("git")
                    .arg("-C")
                    .arg(&dir)
                    .args(args)
                    .status()
                    .unwrap()
                    .success());
            };
            git(&["init", "-q"]);
            git(&[
                "remote",
                "add",
                "origin",
                "https://github.com/team/repo.git",
            ]);
            let resolved = vega_herdr::project::resolve(&dir, "fixture").unwrap();
            let p = Project {
                key: resolved.id.to_string(),
                common: resolved.location.common_dir,
                dir,
                ..project()
            };
            assert!(store::save_project(&p));
            let state = State {
                synced: 17,
                head: Some("preserve".into()),
                ..State::default()
            };
            assert!(store::save_state(&p.key, &p.common, &state));
            let state_file = store::file("state", &p.key, &p.common).unwrap();
            let project_file = store::project_path(&p.key, &p.common).unwrap();
            let state_bytes = std::fs::read(&state_file).unwrap();
            let project_bytes = std::fs::read(&project_file).unwrap();
            if mode == "central" {
                let config = root.join("config/vega/bd-central.toml");
                fs::create_dir_all(config.parent().unwrap()).unwrap();
                let mut ops = Fake {
                    ahead: 1,
                    write: 42,
                    ..Fake::default()
                };
                for content in ["tls = true", "[broken"] {
                    fs::write(&config, content).unwrap();
                    let events = cycle(1000, &mut ops);
                    assert!(matches!(events.as_slice(), [Event::Log(message)]
                        if message.contains("skipped replication") && message.contains("bd-central.toml")));
                    assert!(ops.calls.is_empty());
                    assert_eq!(fs::read(&state_file).unwrap(), state_bytes);
                    assert_eq!(fs::read(&project_file).unwrap(), project_bytes);
                }
                fs::remove_file(config).unwrap();
                // Rollback must restore the registry before replication can resume.
                let mut direct = p.clone();
                direct.remote.clear();
                assert!(store::save_project(&direct));
                assert!(cycle(1000, &mut ops).is_empty());
                assert!(ops.calls.is_empty());
                // The original registration really was due for both operations.
                assert!(store::save_project(&p));
                cycle(1000, &mut ops);
                assert!(ops.calls.contains(&"pull") && ops.calls.contains(&"push"));
                fs::write(root.join("returned"), "cycle returned without exiting").unwrap();
                return;
            }
            if mode == "config" {
                std::fs::write(p.common.join("config"), "[broken configuration").unwrap();
            } else {
                assert!(std::process::Command::new("git")
                    .arg("-C")
                    .arg(&p.dir)
                    .args([
                        "remote",
                        "set-url",
                        "origin",
                        "https://github.com/team/fork.git"
                    ])
                    .status()
                    .unwrap()
                    .success());
            }
            let mut ops = Fake::default();
            let events = cycle(1000, &mut ops);
            assert_eq!(events.len(), 1);
            assert!(
                matches!(&events[0], Event::Log(message) if message.contains(if mode == "config" { "project_git_failed" } else { "project_identity_changed" }))
            );
            assert!(
                cycle(1001, &mut ops).is_empty(),
                "the same failure is logged once"
            );
            let (cells, problem) = store::row(&p, &state, 1000);
            assert_eq!(cells[6], "error");
            let problem = problem.unwrap();
            let failure = p.validate_location().unwrap_err();
            assert!(problem.contains(&failure.code));
            assert!(problem.contains(&failure.hint));
            let stopped = State {
                stopped: Some(99),
                stop_reason: Some("keep stopped".into()),
                ..state.clone()
            };
            let (cells, problem) = store::row(&p, &stopped, 1000);
            assert_eq!(cells[6], "stopped");
            assert!(problem.unwrap().contains("keep stopped"));
            assert!(ops.calls.is_empty(), "invalid locations never enter step");
            assert_eq!(std::fs::read(state_file).unwrap(), state_bytes);
            assert_eq!(std::fs::read(project_file).unwrap(), project_bytes);
            std::fs::write(root.join("returned"), "cycle returned without exiting").unwrap();
            return;
        }
        for mode in ["config", "changed", "central"] {
            let root = tempfile::tempdir().unwrap();
            let root = root.path().canonicalize().unwrap();
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "sync::tests::cycle_skips_failed_or_changed_provisioned_locations_without_saving", "--nocapture"])
                .env(MODE, mode).env("HOME", &root).env("XDG_STATE_HOME", root.join("state"))
                .env("XDG_CONFIG_HOME", root.join("config"))
                .env("VEGA_POST_HOST", "fixture").env("GIT_CONFIG_GLOBAL", "/dev/null").env("GIT_CONFIG_NOSYSTEM", "1")
                .output().unwrap();
            assert!(
                output.status.success(),
                "{}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(
                root.join("returned").is_file(),
                "cycle must return rather than exiting the process"
            );
        }
    }
}
