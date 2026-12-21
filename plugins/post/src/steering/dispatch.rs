//! Owner worker: record scans and request UAC review; never claim or spawn.
#[cfg(test)]
use super::selection;
use super::{error, intent, operations, store::Store};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, fs, path::PathBuf, time::Duration};
use vega_api::ApiError;
use vega_herdr::steering::{self, Kind, Mode, Signal};

pub const PERIOD: i64 = 300;
pub fn offset(project: &str) -> i64 {
    let hash = Sha256::digest(project.as_bytes());
    let mut b = [0; 8];
    b.copy_from_slice(&hash[..8]);
    (u64::from_be_bytes(b) % PERIOD as u64) as i64
}
pub fn next_tick(project: &str, now: i64) -> i64 {
    let at = (now - offset(project)).div_euclid(PERIOD) * PERIOD + offset(project);
    if at < now {
        at + PERIOD
    } else {
        at
    }
}
#[derive(Default)]
pub struct Schedule {
    next: BTreeMap<String, i64>,
}
impl Schedule {
    pub fn due(&mut self, project: &str, now: i64) -> bool {
        let at = self
            .next
            .entry(project.into())
            .or_insert_with(|| next_tick(project, now));
        if now < *at {
            return false;
        }
        *at = next_tick(project, now.saturating_add(1));
        true
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Scan {
    pub schema: u32,
    pub project: String,
    pub at_ms: i64,
    pub revision: String,
    pub mode: String,
    pub qualified: Vec<String>,
    pub reasons: BTreeMap<String, Value>,
    pub triggers: Vec<Signal>,
    pub would_wake: bool,
    pub would_start: Vec<String>,
    pub start_status: String,
    pub provisional: bool,
    pub launch_reasons: Vec<String>,
    pub next_check: i64,
    pub error: Option<String>,
}
/// This boundary has no Beads write, mail, claim or spawn capability.
#[cfg(test)]
pub fn record(
    mode: Mode,
    store: &Store,
    project: &str,
    triggers: Vec<Signal>,
    now: i64,
    read: &mut dyn FnMut() -> Result<Vec<Value>, ApiError>,
) -> Result<bool, ApiError> {
    record_assessed(mode, store, project, triggers, now, read, None)
}
pub(super) fn record_assessed(
    mode: Mode,
    store: &Store,
    project: &str,
    triggers: Vec<Signal>,
    now: i64,
    read: &mut dyn FnMut() -> Result<Vec<Value>, ApiError>,
    capacity: Option<&vega_herdr::capacity::Sample>,
) -> Result<bool, ApiError> {
    if !matches!(mode, Mode::Preview | Mode::Live) {
        return Ok(false);
    }
    let result = read();
    let mut scan = Scan {
        schema: 1,
        project: project.into(),
        at_ms: now * 1000,
        revision: String::new(),
        mode: mode.as_str().into(),
        qualified: vec![],
        reasons: BTreeMap::new(),
        triggers,
        would_wake: false,
        would_start: vec![],
        start_status: "unknown: scan evidence is unavailable".into(),
        provisional: true,
        launch_reasons: vec![],
        next_check: next_tick(project, now + 1) * 1000,
        error: None,
    };
    match result {
        Ok(rows) => {
            let events = operations::reconcile(store, &rows, project)?;
            let selection = super::live::qualified(store, project, &rows, &events)?;
            scan.revision = intent::revision(&rows, &events);
            scan.qualified = selection.qualified;
            scan.would_wake =
                !scan.qualified.is_empty() || scan.triggers.iter().any(|e| e.kind != Kind::Tick);
            scan.reasons = selection
                .tickets
                .into_iter()
                .filter(|(id, _)| {
                    rows.iter()
                        .any(|r| r["id"] == id.as_str() && super::open(r))
                })
                .collect();
            assess(&mut scan, store, &rows, capacity, now)?;
        }
        Err(e) => scan.error = Some(e.message),
    }
    store.record_scan(scan)
}
fn assess(
    scan: &mut Scan,
    store: &Store,
    rows: &[Value],
    capacity: Option<&vega_herdr::capacity::Sample>,
    now: i64,
) -> Result<(), ApiError> {
    let Some(capacity) = capacity else {
        scan.start_status = "unknown: fresh Codex capacity is unavailable".into();
        return Ok(());
    };
    if let Err(e) = super::live::headroom(capacity, now) {
        scan.start_status = format!(
            "{}: {}",
            if e.message.contains("unknown") {
                "unknown"
            } else {
                "provisional, blocked"
            },
            e.message
        );
        scan.launch_reasons.push(e.message);
        return Ok(());
    }
    if let Some(reason) = store.stopped(&scan.project)? {
        scan.start_status = "provisional, blocked: automation is stopped".into();
        scan.launch_reasons.push(reason);
        return Ok(());
    }
    let active = store
        .dispatches(&scan.project)?
        .iter()
        .filter(|d| d.unsettled())
        .count();
    let daily = store.day_starts(&scan.project, now)?;
    let slots = super::live_store::CONCURRENT.saturating_sub(active);
    let remaining = super::live_store::DAILY.saturating_sub(daily).max(0) as usize;
    if slots == 0 {
        scan.launch_reasons
            .push("Two unsettled automatic sentinel slots already occupied".into());
    }
    if remaining == 0 {
        scan.launch_reasons
            .push("Eight automatic starts already reserved for this UTC day".into());
    }
    for id in &scan.qualified {
        let Some(row) = rows.iter().find(|r| r["id"] == id.as_str()) else {
            continue;
        };
        let tier = vega_herdr::steering::bead_tier(row)
            .map_err(|e| e.message)
            .and_then(|(tier, _, _)| super::live::tier(row, tier).map_err(|e| e.message));
        if let Err(reason) = tier {
            scan.launch_reasons.push(format!("{id}: {reason}"));
            continue;
        }
        if scan.would_start.len() < slots.min(remaining) {
            scan.would_start.push(id.clone());
        }
    }
    scan.start_status =
        "provisional under default bead tiers; UAC admission and fresh launch guards required"
            .into();
    Ok(())
}
pub fn enabled(project: &str) -> bool {
    steering::settings(project).is_ok_and(|s| {
        s.owner == vega_herdr::state::post_host()
            && matches!(s.mode, Mode::Preview | Mode::Live)
            && super::local_owner(project).is_ok()
    })
}
static SIGNALS: std::sync::OnceLock<std::sync::mpsc::Sender<Signal>> = std::sync::OnceLock::new();
#[cfg(test)]
pub(crate) fn test_channel() -> std::sync::mpsc::Receiver<Signal> {
    let (tx, rx) = std::sync::mpsc::channel();
    assert!(
        SIGNALS.set(tx).is_ok(),
        "run the observer in an isolated test process"
    );
    rx
}
/// Callbacks resolve lineage from local claim/parent files before enqueueing.
/// The worker handles durable queue writes, Git/Beads reads and preview scans.
pub fn signal(event: Signal) {
    if let Some(tx) = SIGNALS.get() {
        let _ = tx.send(event);
    }
}

fn tick(project: &str, now: i64) -> Signal {
    Signal::now(
        project,
        Kind::Tick,
        "five-minute check",
        &format!("tick:{}", (now - offset(project)).div_euclid(PERIOD)),
    )
}
fn queued() -> Vec<(PathBuf, Signal)> {
    let Ok(root) = steering::queue_dir() else {
        return vec![];
    };
    let Ok(entries) = fs::read_dir(root) else {
        return vec![];
    };
    entries
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|s| s == "json"))
        .filter_map(|e| {
            fs::read(e.path())
                .ok()
                .and_then(|b| serde_json::from_slice::<Signal>(&b).ok())
                .filter(Signal::valid)
                .map(|s| (e.path(), s))
        })
        .collect()
}
/// A failing project cannot hammer Beads or prevent another project's review.
#[derive(Default)]
struct Reviews {
    retry_after: BTreeMap<String, i64>,
    errors: BTreeMap<String, String>,
}
impl Reviews {
    fn run(
        &mut self,
        project: &str,
        now: i64,
        scan: impl FnOnce() -> Result<(), ApiError>,
    ) -> Option<String> {
        if self.retry_after.get(project).is_some_and(|at| now < *at) {
            return None;
        }
        match scan() {
            Ok(()) => {
                self.retry_after.remove(project);
                self.errors.remove(project);
                None
            }
            Err(e) => {
                self.retry_after
                    .insert(project.into(), now.saturating_add(PERIOD));
                let changed = self.errors.get(project) != Some(&e.message);
                self.errors.insert(project.into(), e.message.clone());
                changed.then_some(e.message)
            }
        }
    }
}
/// Retain valid channel hints until queue persistence succeeds. Invalid hints
/// cannot become durable work and are rejected before they enter the buffer.
#[derive(Default)]
struct Hints {
    pending: BTreeMap<(String, String), Signal>,
    retries: Reviews,
}
impl Hints {
    fn push(&mut self, signal: Signal) -> Result<(), ApiError> {
        if !signal.valid() {
            return Err(error("invalid steering review hint"));
        }
        self.pending
            .entry((signal.project.clone(), signal.id.clone()))
            .or_insert(signal);
        Ok(())
    }
    fn flush(
        &mut self,
        now: i64,
        mut enqueue: impl FnMut(&Signal) -> Result<bool, ApiError>,
    ) -> Vec<(String, String)> {
        let mut warnings = vec![];
        for (key, signal) in std::mem::take(&mut self.pending) {
            let mut persisted = false;
            let warning = self.retries.run(&signal.project, now, || {
                enqueue(&signal)?;
                persisted = true;
                Ok(())
            });
            if let Some(message) = warning {
                warnings.push((signal.project.clone(), message));
            }
            if !persisted {
                self.pending.insert(key, signal);
            }
        }
        warnings
    }
}
pub use super::live::Mail;
static DELIVERIES: std::sync::OnceLock<std::sync::mpsc::Sender<(Mail, String)>> =
    std::sync::OnceLock::new();
pub fn delivery(mail: Mail, outcome: &str) {
    if let Some(tx) = DELIVERIES.get() {
        let _ = tx.send((mail, outcome.into()));
    }
}
fn pump_mail(
    store: &Store,
    project: &str,
    now: i64,
    out: &tokio::sync::mpsc::UnboundedSender<Mail>,
) -> Result<(), ApiError> {
    if let Some(request) = store.request(project, None)? {
        if vega_herdr::state::project_uac_of(project).is_none_or(|(pane, host)| {
            host != vega_herdr::state::post_host() || pane != request.owner
        }) {
            return Ok(());
        }
    }
    if let Some(mail) = super::live::mail(store, project, now)? {
        if out.send(mail.clone()).is_err() {
            super::live::delivered(
                store,
                project,
                mail.sequence,
                &mail.revision,
                mail.attempt,
                "failed",
                now,
            )?;
        }
    }
    Ok(())
}
pub fn spawn(out: tokio::sync::mpsc::UnboundedSender<Mail>) {
    let (tx, rx) = std::sync::mpsc::channel();
    if SIGNALS.set(tx).is_err() {
        return;
    }
    let (dtx, drx) = std::sync::mpsc::channel();
    if DELIVERIES.set(dtx).is_err() {
        return;
    }
    let worker = std::thread::Builder::new()
        .name("vega-steering".into())
        .spawn(move || {
            let mut schedule = Schedule::default();
            let mut reviews = Reviews::default();
            let mut receipt_reviews = Reviews::default();
            let mut hints = Hints::default();
            let mut receipts = BTreeMap::new();
            let mut last_error = String::new();
            loop {
                let now = vega_ci_watch::unix_now();
                for event in rx.try_iter() {
                    if let Err(e) = hints.push(event) {
                        crate::log(&format!("steering hint rejected: {}", e.message));
                    }
                }
                for (project, message) in hints.flush(now, |event| {
                    steering::enqueue(event)
                        .map_err(|e| error(format!("cannot record review hint: {e}")))
                }) {
                    crate::log(&format!("steering queue {project}: {message}"));
                }
                for (mail, outcome) in drx.try_iter() {
                    receipts.insert(
                        (
                            mail.project.clone(),
                            mail.sequence,
                            mail.revision.clone(),
                            mail.attempt,
                        ),
                        (mail, outcome),
                    );
                }
                for (key, (mail, outcome)) in std::mem::take(&mut receipts) {
                    let mut recorded = false;
                    let warning = receipt_reviews.run(&mail.project, now, || {
                        super::live::delivered(
                            &super::state_store()?,
                            &mail.project,
                            mail.sequence,
                            &mail.revision,
                            mail.attempt,
                            &outcome,
                            now,
                        )?;
                        recorded = true;
                        Ok(())
                    });
                    if let Some(message) = warning {
                        crate::log(&format!("steering delivery {}: {message}", mail.project));
                    }
                    if !recorded {
                        receipts.insert(key, (mail, outcome));
                    }
                }
                let result = (|| -> Result<(), ApiError> {
                    let projects = steering::projects()
                        .map_err(|e| error(format!("steering configuration: {e}")))?;
                    let stops = Store::stopped_projects(&super::state_path()?)?;
                    let queued = queued();
                    for (project, cfg) in projects {
                        if cfg.owner != vega_herdr::state::post_host()
                            || super::local_owner(&project).is_err()
                            || (cfg.mode == Mode::Off && !stops.contains(&project))
                        {
                            continue;
                        }
                        let warning = reviews.run(&project, now, || {
                            if stops.contains(&project) {
                                let store = super::state_store()?;
                                let owner = vega_herdr::state::project_uac_of(&project)
                                    .ok_or_else(|| error("no current UAC for stop notice"))?
                                    .0;
                                super::live_api::ensure_stop_request(
                                    &store, &project, &owner, now,
                                )?;
                                return pump_mail(&store, &project, now, &out);
                            }
                            maintain_watch(&project);
                            if cfg.mode == Mode::Live {
                                pump_mail(&super::state_store()?, &project, now, &out)?;
                            }
                            let mut triggers: Vec<_> = queued
                                .iter()
                                .filter(|(_, e)| e.project == project)
                                .map(|(_, e)| e.clone())
                                .collect();
                            if schedule.due(&project, now) {
                                let event = tick(&project, now);
                                steering::enqueue(&event)
                                    .map_err(|e| error(format!("cannot record tick: {e}")))?;
                                triggers.push(event);
                            }
                            if triggers.is_empty() {
                                return Ok(());
                            }
                            let capacity = vega_herdr::capacity::read().ok();
                            let (mut store, rows) = super::scan(&project)?;
                            if !enabled(&project) {
                                return Ok(());
                            }
                            let rows = match rows {
                                Ok(rows) => rows,
                                Err(e) => {
                                    let message = e.message;
                                    record_assessed(
                                        cfg.mode,
                                        &store,
                                        &project,
                                        triggers.clone(),
                                        now,
                                        &mut || Err(error(message.clone())),
                                        capacity.as_ref(),
                                    )?;
                                    if cfg.mode == Mode::Live {
                                        return Err(error(message));
                                    }
                                    for event in &triggers {
                                        steering::acknowledge(event)
                                            .map_err(|e| error(e.to_string()))?;
                                    }
                                    return Ok(());
                                }
                            };
                            let mut valid = vec![];
                            if cfg.mode == Mode::Live {
                                let version = store.version()?;
                                let pending = store.request(&project, None)?;
                                drop(store);
                                valid = super::live_signals::validate(
                                    &project,
                                    &rows,
                                    &triggers,
                                    pending.as_ref(),
                                    now,
                                )?;
                                store = super::state_store()?;
                                if store.version()? != version {
                                    return Err(error(
                                        "steering changed during hint validation; retry",
                                    ));
                                }
                            }
                            if !enabled(&project) || store.stopped(&project)?.is_some() {
                                return Ok(());
                            }
                            record_assessed(
                                cfg.mode,
                                &store,
                                &project,
                                triggers.clone(),
                                now,
                                &mut || Ok(rows.clone()),
                                capacity.as_ref(),
                            )?;
                            if cfg.mode == Mode::Live {
                                let events = store.events(&project)?;
                                let owner = vega_herdr::state::project_uac_of(&project)
                                    .ok_or_else(|| error("no current UAC"))?
                                    .0;
                                if let Err(e) = super::live::limits(&store, &project, now, false) {
                                    super::live_api::kill(
                                        &store, &project, &owner, &e.message, now,
                                    )?;
                                    return Err(e);
                                }
                                super::live::review(
                                    &store, &project, &owner, &rows, &events, valid, now,
                                )?;
                                pump_mail(&store, &project, now, &out)?;
                            }
                            for event in &triggers {
                                steering::acknowledge(event).map_err(|e| {
                                    error(format!("cannot acknowledge review hint: {e}"))
                                })?;
                            }
                            Ok(())
                        });
                        if let Some(message) = warning {
                            crate::log(&format!("steering {project}: {message}"));
                        }
                    }
                    Ok(())
                })();
                match result {
                    Ok(()) => last_error.clear(),
                    Err(e) => {
                        if e.message != last_error {
                            crate::log(&format!("steering: {}", e.message));
                            last_error = e.message;
                        }
                    }
                }
                std::thread::sleep(Duration::from_secs(1));
            }
        });
    if let Err(e) = worker {
        crate::log(&format!("steering worker unavailable: {e}"));
    }
}

fn maintain_watch(project: &str) {
    let Some((host, repo)) = project.split_once('/') else {
        return;
    };
    let mut target = vega_ci_watch::target::Target::branch(host, repo, "main");
    if host != vega_ci_watch::target::GITHUB {
        let known = vega_ci_watch::store::load_forges();
        let Some(forge) = known.get(host) else {
            return;
        };
        target.forge = *forge;
    }
    let pane = format!("steering:{project}");
    if !vega_ci_watch::store::watches()
        .iter()
        .any(|w| w.pane == pane && w.target == target)
    {
        let _ = vega_ci_watch::store::add_watch(&vega_ci_watch::store::Watch {
            target: target.clone(),
            pane,
            since: vega_ci_watch::unix_now(),
        });
    }
    if let Some(state) = vega_ci_watch::store::load_state(&target) {
        ci_change(&vega_ci_watch::poll::Change {
            target,
            head: state.head.clone(),
            verdict: state.summary().verdict,
            at: state.transition_at.unwrap_or(0),
        });
    }
}

pub fn ci_change(change: &vega_ci_watch::poll::Change) {
    if change.target.branch.as_deref() != Some("main")
        || change.verdict != vega_ci_watch::checks::Verdict::Red
    {
        return;
    }
    let project = format!("{}/{}", change.target.host, change.target.repo);
    signal(Signal::now(
        &project,
        Kind::MainRed,
        change.head.as_deref().unwrap_or("unknown"),
        &format!(
            "ci:{}:{}",
            change.head.as_deref().unwrap_or("unknown"),
            change.at
        ),
    ));
}
/// Unauthenticated review hint piggybacked on ordinary mail. It never authorizes
/// an answer, a wake or a start. Live dispatch must revalidate decision state.
pub fn received_answer(to: &str, header: &str) {
    if let Ok(e) = serde_json::from_str::<Signal>(header) {
        if e.valid()
            && e.kind == Kind::DecisionAnswered
            && vega_herdr::state::project_uac_of(&e.project)
                .is_some_and(|(pane, host)| host == vega_herdr::state::post_host() && pane == to)
        {
            signal(e);
        }
    }
}
pub fn done_report(to: &str, from: &str, host: &str, sent: &str, outcome: &str, text: &str) {
    for (project, parent, _) in vega_herdr::state::project_uac_records() {
        if parent == to {
            let id = format!(
                "done:{host}:{from}:{sent}:{:x}",
                Sha256::digest(text.as_bytes())
            );
            signal(Signal::now(
                &project,
                Kind::SentinelDone,
                &format!("{host}/{from}: {outcome}"),
                &id,
            ));
        }
    }
}
pub fn local_blocked(pane: &str, since: i64) {
    for c in vega_herdr::state::children().into_iter().filter(|c| {
        c.machine.is_none() && c.pane == pane && c.parent.host == vega_herdr::state::post_host()
    }) {
        for (project, parent, _) in vega_herdr::state::project_uac_records() {
            if parent == c.parent.pane {
                signal(Signal::now(
                    &project,
                    Kind::SentinelBlocked,
                    pane,
                    &format!("blocked:{}:{pane}:{since}", vega_herdr::state::post_host()),
                ));
            }
        }
    }
}
pub fn blocked_view(view: &vega_registry::View) {
    super::live_signals::registry(view);
    for (host, entry) in view.agents() {
        if entry["status"] != "blocked" || entry["waiting"]["status"] != "blocked" {
            continue;
        }
        let (Some(project), Some(pane), Some(since)) = (
            entry["project"].as_str(),
            entry["pane"].as_str(),
            entry["waiting"]["since"].as_i64(),
        ) else {
            continue;
        };
        if vega_herdr::state::project_uac_of(project).is_some_and(|(parent, owner)| {
            owner == vega_herdr::state::post_host()
                && entry["lineage"]["host"] == owner
                && entry["lineage"]["pane"] == parent
        }) {
            signal(Signal::now(
                project,
                Kind::SentinelBlocked,
                &format!("{host}/{pane}"),
                &format!("blocked:{host}:{pane}:{since}"),
            ));
        }
    }
}

#[cfg(test)]
#[path = "dispatch_intake_test.rs"]
mod intake_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn world() -> (Vec<Value>, Vec<super::super::store::Event>) {
        let mut rows = vec![
            json!({"id":"tracker","status":"open","issue_type":"epic","labels":["uac-tracker"],"metadata":{"last_status":"cursor"}}),
            json!({"id":"epic","issue_type":"epic","status":"open","labels":[]}),
            json!({"id":"a","status":"open","issue_type":"task","priority":1,"created_at":"2026-01-02T00:00:00Z","parent":"epic","labels":[]}),
            json!({"id":"b","status":"open","issue_type":"task","priority":1,"created_at":"2026-01-01T00:00:00Z","parent":"epic","labels":[]}),
        ];
        let store = Store::memory();
        let plan = intent::prepare("host/project", "epic", intent::Action::Go, &rows, &[]).unwrap();
        let e = store.preview(plan).unwrap();
        intent::replace_labels(&mut rows[1], &["steer:go".into()]);
        store.applied(&e).unwrap();
        (rows, store.events("host/project").unwrap())
    }
    fn seeded(events: &[super::super::store::Event]) -> Store {
        let store = Store::memory();
        for e in events {
            let e = store.preview(e.plan.clone()).unwrap();
            store.applied(&e).unwrap();
        }
        store
    }
    #[test]
    fn provisional_admission_requires_capacity_and_obeys_slots_daily_counts_and_default_tiers() {
        let (rows, events) = world();
        let store = seeded(&events);
        let now = 100;
        let sample = |left| vega_herdr::capacity::Sample {
            readings: vec![vega_herdr::capacity::Reading {
                provider: "codex".into(),
                account_id: "account".into(),
                credits: None,
                resets: None,
                window: "week".into(),
                scope: vega_herdr::capacity::Scope::Account,
                left,
                reset_at: None,
                runs_out_at: None,
                observed_at: Some(now),
            }],
        };
        let sequence = std::cell::Cell::new(0);
        let record = |rows: &Vec<Value>, cap: Option<&vega_herdr::capacity::Sample>| {
            sequence.set(sequence.get() + 1);
            record_assessed(
                Mode::Preview,
                &store,
                "host/project",
                vec![Signal::now(
                    "host/project",
                    Kind::Tick,
                    "fixture",
                    &format!("tick-{}", sequence.get()),
                )],
                now,
                &mut || Ok(rows.clone()),
                cap,
            )
            .unwrap();
            store.latest_scan("host/project", false).unwrap().unwrap()
        };
        let unknown = record(&rows, None);
        assert_eq!(unknown["would_start"], serde_json::json!([]));
        assert!(unknown["start_status"]
            .as_str()
            .unwrap()
            .contains("unknown"));
        assert_eq!(
            record(&rows, Some(&sample(19.999999)))["would_start"],
            serde_json::json!([])
        );
        let good = record(&rows, Some(&sample(20.0)));
        assert_eq!(good["would_start"], serde_json::json!(["b", "a"]));
        assert_eq!(good["provisional"], true);
        let mut invalid = rows.clone();
        invalid[2]["issue_type"] = serde_json::json!("custom");
        assert_eq!(
            record(&invalid, Some(&sample(20.0)))["would_start"],
            serde_json::json!(["b"])
        );
        for (i, id) in ["other-1", "other-2"].into_iter().enumerate() {
            let request = super::super::live_store::tests::pending(&store, &[id], now + i as i64);
            store
                .acknowledge(
                    "host/project",
                    request.sequence,
                    &request.revision,
                    super::super::live_store::tests::start(id),
                    now,
                )
                .unwrap();
        }
        assert_eq!(
            record(&rows, Some(&sample(20.0)))["would_start"],
            serde_json::json!([])
        );
        // Daily reservations remain binding even after their worker slots settle.
        for d in store.dispatches("host/project").unwrap() {
            let mut d = d;
            d.phase = "landed".into();
            store.save_dispatch(&d).unwrap();
        }
        store
            .db
            .execute(
                "UPDATE live_day SET starts=8 WHERE project='host/project'",
                [],
            )
            .unwrap();
        let day = record(&rows, Some(&sample(20.0)));
        assert_eq!(day["would_start"], serde_json::json!([]));
        assert!(day["launch_reasons"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r.as_str().unwrap().contains("Eight")));
    }
    #[test]
    fn staggered_clock_is_stable_and_missed_ticks_coalesce() {
        let p = "host/project";
        let start = offset(p) + 1;
        let mut schedule = Schedule::default();
        assert_eq!(offset(p), offset(p));
        assert!((0..PERIOD).contains(&offset(p)));
        assert_ne!(offset(p), offset("host/other"));
        assert!(!schedule.due(p, start));
        let at = next_tick(p, start);
        assert!(schedule.due(p, at));
        assert!(!schedule.due(p, at));
        assert!(schedule.due(p, at + PERIOD * 9 + 2));
        assert!(!schedule.due(p, at + PERIOD * 9 + 2));
        assert_eq!(next_tick(p, at + PERIOD * 9 + 3), at + PERIOD * 10);
    }
    #[test]
    fn failed_hint_queue_writes_retry_without_losing_hints_or_blocking_other_projects() {
        let dir = tempfile::tempdir().unwrap();
        let blocked = dir.path().join("blocked");
        fs::write(&blocked, "a file cannot be a queue directory").unwrap();
        let good = dir.path().join("good");
        let mut hints = Hints::default();
        let bad = Signal::now("host/bad", Kind::SentinelDone, "child", "bad");
        let mut invalid = bad.clone();
        invalid.id.clear();
        assert!(hints.push(invalid).is_err());
        hints.push(bad.clone()).unwrap();
        hints.push(bad).unwrap();
        hints
            .push(Signal::now(
                "host/good",
                Kind::SentinelDone,
                "child",
                "good",
            ))
            .unwrap();
        assert_eq!(hints.pending.len(), 2);
        let mut attempts = 0;
        let mut enqueue = |signal: &Signal| {
            let path = if signal.project == "host/bad" {
                attempts += 1;
                &blocked
            } else {
                &good
            };
            steering::enqueue_at(path, signal).map_err(|e| error(e.to_string()))
        };
        assert_eq!(hints.flush(0, &mut enqueue).len(), 1);
        assert_eq!(fs::read_dir(&good).unwrap().count(), 1);
        assert_eq!(hints.pending.len(), 1);
        hints
            .push(Signal::now(
                "host/good",
                Kind::SentinelBlocked,
                "child",
                "good-2",
            ))
            .unwrap();
        assert!(hints.flush(1, &mut enqueue).is_empty());
        assert_eq!(fs::read_dir(&good).unwrap().count(), 2);
        assert!(hints.flush(PERIOD - 1, &mut enqueue).is_empty());
        fs::remove_file(&blocked).unwrap();
        assert!(hints.flush(PERIOD, &mut enqueue).is_empty());
        assert!(hints.pending.is_empty());
        assert_eq!(attempts, 2);
        assert_eq!(fs::read_dir(&blocked).unwrap().count(), 1);
    }
    #[test]
    fn locked_preview_store_backs_off_one_project_and_keeps_other_reviews_running() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("preview.sqlite");
        let locked = Store::open(&file).unwrap();
        let blocker = rusqlite::Connection::open(&file).unwrap();
        blocker.execute_batch("BEGIN IMMEDIATE").unwrap();
        let healthy = Store::memory();
        let mut reviews = Reviews::default();
        let mut locked_reads = 0;
        let mut healthy_reads = 0;
        let mut warnings = 0;
        // Explicit events keep arriving, but an unhealthy project reads at most
        // once per period. The second project still records every review.
        for now in 0..PERIOD * 2 {
            for (project, store, reads) in [
                ("host/bad", &locked, &mut locked_reads),
                ("host/good", &healthy, &mut healthy_reads),
            ] {
                let warning = reviews.run(project, now, || {
                    record(
                        Mode::Preview,
                        store,
                        project,
                        vec![tick(project, now)],
                        now,
                        &mut || {
                            *reads += 1;
                            Ok(vec![])
                        },
                    )?;
                    Ok(())
                });
                warnings += usize::from(warning.is_some());
            }
        }
        assert_eq!(locked_reads, 2);
        assert_eq!(healthy_reads, PERIOD * 2);
        assert_eq!(warnings, 1, "the same persistent error is logged only once");
        assert!(locked.latest_scan("host/bad", false).unwrap().is_none());
        assert!(healthy.latest_scan("host/good", false).unwrap().is_some());
        blocker.execute_batch("ROLLBACK").unwrap();
        assert!(reviews
            .run("host/bad", PERIOD * 2, || {
                record(
                    Mode::Preview,
                    &locked,
                    "host/bad",
                    vec![tick("host/bad", PERIOD * 2)],
                    PERIOD * 2,
                    &mut || {
                        locked_reads += 1;
                        Ok(vec![])
                    },
                )?;
                Ok(())
            })
            .is_none());
        assert_eq!(locked_reads, 3);
        assert!(locked.latest_scan("host/bad", true).unwrap().is_some());
        assert!(!reviews.retry_after.contains_key("host/bad"));
        assert!(!reviews.errors.contains_key("host/bad"));
    }
    #[test]
    fn work_and_preview_share_qualification_and_never_advance_status_cursor() {
        let (rows, events) = world();
        let before = rows.clone();
        let store = seeded(&events);
        let events = store.events("host/project").unwrap();
        let work =
            super::super::project_board("host/project", &rows, None, 1000, &events, None).unwrap();
        assert!(record(
            Mode::Preview,
            &store,
            "host/project",
            vec![tick("host/project", 1000)],
            1000,
            &mut || Ok(rows.clone())
        )
        .unwrap());
        let scan = store.latest_scan("host/project", false).unwrap().unwrap();
        assert_eq!(scan["qualified"], work["qualified"]);
        assert_eq!(scan["qualified"], json!(["b", "a"]));
        for ticket in work["ready"].as_array().unwrap() {
            assert_eq!(
                scan["reasons"][ticket["id"].as_str().unwrap()]["eligible"],
                ticket["qualified"]
            );
            assert_eq!(
                scan["reasons"][ticket["id"].as_str().unwrap()]["reasons"],
                ticket["selection_reasons"]
            );
        }
        assert_eq!(scan["would_start"], json!([]));
        assert_eq!(scan["would_wake"], true);
        assert_eq!(rows, before);
        assert_eq!(rows[0]["metadata"]["last_status"], "cursor");
    }
    #[test]
    fn immediate_events_bypass_tick_and_duplicate_delivery_survives_restart() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("preview.sqlite");
        let project = "host/project";
        let mut schedule = Schedule::default();
        let now = offset(project) + 2;
        assert!(!schedule.due(project, now));
        for kind in [
            Kind::DecisionAnswered,
            Kind::SentinelDone,
            Kind::SentinelBlocked,
            Kind::MainRed,
        ] {
            let event = Signal::now(project, kind, "explicit review", &format!("{kind:?}"));
            {
                let store = Store::open(&file).unwrap();
                assert!(record(
                    Mode::Preview,
                    &store,
                    project,
                    vec![event.clone()],
                    now,
                    &mut || Ok(vec![])
                )
                .unwrap());
                let scan = store.latest_scan(project, false).unwrap().unwrap();
                assert_eq!(scan["would_wake"], true);
                assert_eq!(scan["would_start"], json!([]));
            }
            let store = Store::open(&file).unwrap();
            assert!(!record(
                Mode::Preview,
                &store,
                project,
                vec![event],
                now + 1,
                &mut || Ok(vec![])
            )
            .unwrap());
        }
    }
    #[test]
    fn off_has_zero_scan_or_record_effects_and_errors_stay_unknown() {
        let store = Store::memory();
        {
            assert!(!record(
                Mode::Off,
                &store,
                "host/project",
                vec![tick("host/project", 1)],
                1,
                &mut || panic!("mode must not read Beads")
            )
            .unwrap());
        }
        assert!(store.latest_scan("host/project", false).unwrap().is_none());
        record(
            Mode::Preview,
            &store,
            "host/project",
            vec![tick("host/project", 1)],
            1,
            &mut || Err(error("Beads unavailable")),
        )
        .unwrap();
        let scan = store.latest_scan("host/project", false).unwrap().unwrap();
        assert_eq!(scan["error"], "Beads unavailable");
        assert_eq!(scan["qualified"], json!([]));
        assert_eq!(scan["would_wake"], false);
        assert!(store.latest_scan("host/project", true).unwrap().is_none());
    }
    #[test]
    fn qualification_excludes_owned_blocked_unknown_and_unapproved_late_work() {
        let (mut rows, events) = world();
        rows[2]["assignee"] = json!("worker");
        rows[3]["dependencies"] = json!([{"type":"blocks","depends_on_id":"missing"}]);
        rows.push(json!({"id":"late","status":"open","issue_type":"task","parent":"epic","priority":0,"created_at":"2026-01-01T00:00:00Z"}));
        let result = selection::select(&rows, &events);
        assert!(result.qualified.is_empty());
        assert!(result.tickets["a"]["reasons"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r == "Already owned"));
        assert!(result.tickets["b"]["reasons"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r == "Unresolved blockers"));
        rows[2]["assignee"] = json!("");
        rows[2]["priority"] = Value::Null;
        assert!(selection::select(&rows, &events).qualified.is_empty());
    }
}
