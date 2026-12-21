//! Durable requests, reservations and conservative start accounting.
use super::{error, store::Store};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use vega_api::ApiError;
use vega_herdr::steering::Signal;

pub const CONCURRENT: usize = 2;
pub const DAILY: i64 = 8;
pub const RETRIES: [i64; 3] = [300, 600, 1200];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Request {
    pub sequence: i64,
    pub project: String,
    pub revision: String,
    pub state: String,
    pub owner: String,
    pub candidates: Vec<String>,
    pub reasons: Vec<String>,
    pub events: Vec<Signal>,
    pub source_revision: String,
    #[serde(default)]
    pub admission: Value,
    pub created: i64,
    pub updated: i64,
    pub delivery: String,
    pub attempts: usize,
    pub retry_at: Option<i64>,
    pub missing_ack: bool,
    pub ack: Option<Ack>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ack {
    pub action: String,
    pub bead: Option<String>,
    pub tier: Option<String>,
    pub reason: Option<String>,
    pub dispatch: Option<String>,
}
impl Ack {
    pub fn same_action(&self, other: &Self) -> bool {
        self.action == other.action
            && self.bead == other.bead
            && self.tier == other.tier
            && self.reason == other.reason
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Dispatch {
    pub id: String,
    pub project: String,
    pub bead: String,
    pub sequence: i64,
    pub tier: String,
    pub owner: String,
    pub phase: String,
    pub reserved_at: i64,
    pub counted_day: i64,
    pub started_at: Option<i64>,
    pub name: Option<String>,
    pub machine: Option<String>,
    pub pane: Option<String>,
    pub branch: Option<String>,
    pub nonce: Option<String>,
    pub actor: Option<String>,
    pub heartbeat_at: Option<i64>,
    pub result: Option<String>,
}
impl Dispatch {
    pub fn unsettled(&self) -> bool {
        !matches!(self.phase.as_str(), "landed" | "not_started")
    }
}

pub fn init(db: &Connection) -> Result<(), ApiError> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS live_request(sequence INTEGER PRIMARY KEY AUTOINCREMENT,project TEXT NOT NULL,state TEXT NOT NULL,body TEXT NOT NULL);
        CREATE UNIQUE INDEX IF NOT EXISTS one_live_request ON live_request(project) WHERE state='pending';
        CREATE TABLE IF NOT EXISTS live_dispatch(id TEXT PRIMARY KEY,project TEXT NOT NULL,bead TEXT NOT NULL,active INTEGER NOT NULL,body TEXT NOT NULL);
        CREATE UNIQUE INDEX IF NOT EXISTS one_live_dispatch ON live_dispatch(project,bead) WHERE active=1;
        CREATE TABLE IF NOT EXISTS live_day(project TEXT NOT NULL,day INTEGER NOT NULL,starts INTEGER NOT NULL,PRIMARY KEY(project,day));
        CREATE TABLE IF NOT EXISTS live_stop(project TEXT PRIMARY KEY,reason TEXT NOT NULL,at INTEGER NOT NULL,sequence INTEGER);
        CREATE TABLE IF NOT EXISTS live_signal(project TEXT NOT NULL,id TEXT NOT NULL,PRIMARY KEY(project,id));
        CREATE TABLE IF NOT EXISTS live_admin(sequence INTEGER PRIMARY KEY AUTOINCREMENT,project TEXT NOT NULL,action TEXT NOT NULL,reason TEXT NOT NULL,at INTEGER NOT NULL);")
        .map_err(|_| error("cannot initialize live steering journal"))
}
fn encode(value: &impl Serialize) -> Result<String, ApiError> {
    serde_json::to_string(value).map_err(|_| error("cannot encode live steering state"))
}
fn decode<T: serde::de::DeserializeOwned>(text: &str) -> Result<T, ApiError> {
    serde_json::from_str(text).map_err(|_| error("invalid live steering state"))
}
impl Store {
    pub fn stopped_projects(path: &std::path::Path) -> Result<Vec<String>, ApiError> {
        if !path.exists() {
            return Ok(vec![]);
        }
        let db = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|_| error("cannot inspect durable stop notices"))?;
        let exists: bool=db.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='live_stop')",[],|r|r.get(0)).map_err(|_|error("cannot inspect stop schema"))?;
        if !exists {
            return Ok(vec![]);
        }
        let mut stmt = db
            .prepare("SELECT project FROM live_stop")
            .map_err(|_| error("cannot list stopped projects"))?;
        let result = stmt
            .query_map([], |r| r.get::<_, String>(0))
            .map_err(|_| error("cannot query stopped projects"))?
            .map(|r| r.map_err(|_| error("cannot read stopped project")))
            .collect();
        result
    }
    fn atomic<T>(&self, action: impl FnOnce() -> Result<T, ApiError>) -> Result<T, ApiError> {
        self.db
            .execute_batch("BEGIN IMMEDIATE")
            .map_err(|_| error("live steering journal busy"))?;
        match action() {
            Ok(value) => {
                self.db
                    .execute_batch("COMMIT")
                    .map_err(|_| error("cannot commit live steering journal"))?;
                Ok(value)
            }
            Err(e) => {
                let _ = self.db.execute_batch("ROLLBACK");
                Err(e)
            }
        }
    }
    pub fn request(
        &self,
        project: &str,
        sequence: Option<i64>,
    ) -> Result<Option<Request>, ApiError> {
        let text: Option<String> = match sequence {
            Some(seq) => self.db.query_row(
                "SELECT body FROM live_request WHERE project=? AND sequence=?",
                params![project, seq],
                |r| r.get(0),
            ),
            None => self.db.query_row(
                "SELECT body FROM live_request WHERE project=? AND state='pending'",
                [project],
                |r| r.get(0),
            ),
        }
        .optional()
        .map_err(|_| error("cannot read live request"))?;
        text.map(|s| decode(&s)).transpose()
    }
    pub fn latest_request(&self, project: &str) -> Result<Option<Request>, ApiError> {
        let text: Option<String> = self
            .db
            .query_row(
                "SELECT body FROM live_request WHERE project=? ORDER BY sequence DESC LIMIT 1",
                [project],
                |r| r.get(0),
            )
            .optional()
            .map_err(|_| error("cannot read latest live request"))?;
        text.map(|s| decode(&s)).transpose()
    }
    fn save_request_inner(&self, request: &Request) -> Result<(), ApiError> {
        self.db
            .execute(
                "UPDATE live_request SET state=?,body=? WHERE project=? AND sequence=?",
                params![
                    request.state,
                    encode(request)?,
                    request.project,
                    request.sequence
                ],
            )
            .map_err(|_| error("cannot save live request"))?;
        Ok(())
    }
    pub fn save_request(&self, mut request: Request) -> Result<Request, ApiError> {
        self.atomic(|| {
            if request.sequence == 0 {
                self.db
                    .execute(
                        "INSERT INTO live_request(project,state,body) VALUES(?,?,'{}')",
                        params![request.project, request.state],
                    )
                    .map_err(|_| error("pending live request already exists"))?;
                request.sequence = self.db.last_insert_rowid();
            }
            self.save_request_inner(&request)?;
            Ok(request)
        })
    }
    pub fn seen_live_signal(&self, project: &str, id: &str) -> Result<bool, ApiError> {
        self.db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM live_signal WHERE project=? AND id=?)",
                params![project, id],
                |r| r.get(0),
            )
            .map_err(|_| error("cannot read live event receipt"))
    }
    pub fn consume_live_signals(&self, project: &str, events: &[Signal]) -> Result<(), ApiError> {
        for event in events {
            self.db
                .execute(
                    "INSERT OR IGNORE INTO live_signal VALUES(?,?)",
                    params![project, event.id],
                )
                .map_err(|_| error("cannot save live event receipt"))?;
        }
        Ok(())
    }
    pub fn dispatches(&self, project: &str) -> Result<Vec<Dispatch>, ApiError> {
        let mut stmt = self
            .db
            .prepare("SELECT body FROM live_dispatch WHERE project=? ORDER BY rowid")
            .map_err(|_| error("cannot read dispatch reservations"))?;
        let texts = stmt
            .query_map([project], |r| r.get::<_, String>(0))
            .map_err(|_| error("cannot query dispatch reservations"))?;
        texts
            .map(|text| decode(&text.map_err(|_| error("cannot decode dispatch reservation"))?))
            .collect()
    }
    pub fn dispatch(&self, project: &str, id: &str) -> Result<Dispatch, ApiError> {
        self.dispatches(project)?
            .into_iter()
            .find(|d| d.id == id)
            .ok_or_else(|| error("unknown dispatch ID; do not infer a replacement"))
    }
    fn save_dispatch_inner(&self, dispatch: &Dispatch) -> Result<(), ApiError> {
        self.db.execute("INSERT INTO live_dispatch(id,project,bead,active,body) VALUES(?,?,?,?,?) ON CONFLICT(id) DO UPDATE SET active=excluded.active,body=excluded.body",
            params![dispatch.id,dispatch.project,dispatch.bead,dispatch.unsettled(),encode(dispatch)?])
            .map_err(|_| error("bead already has an unsettled dispatch"))?;
        Ok(())
    }
    pub fn save_dispatch(&self, dispatch: &Dispatch) -> Result<(), ApiError> {
        self.atomic(|| self.save_dispatch_inner(dispatch))
    }
    pub fn day_starts(&self, project: &str, now: i64) -> Result<i64, ApiError> {
        Ok(self
            .db
            .query_row(
                "SELECT starts FROM live_day WHERE project=? AND day=?",
                params![project, now.div_euclid(86400)],
                |r| r.get(0),
            )
            .optional()
            .map_err(|_| error("cannot read UTC day start count"))?
            .unwrap_or(0))
    }
    fn count_start(&self, project: &str, now: i64) -> Result<(), ApiError> {
        if self.day_starts(project, now)? >= DAILY {
            return Err(error("eight automatic starts per UTC day already reserved"));
        }
        self.db.execute("INSERT INTO live_day VALUES(?,?,1) ON CONFLICT(project,day) DO UPDATE SET starts=starts+1", params![project,now.div_euclid(86400)])
            .map_err(|_| error("cannot reserve daily start"))?;
        Ok(())
    }
    /// The caller checks authoritative inputs first. Replay does not claim,
    /// reserve another slot or increment the day counter.
    pub fn acknowledge(
        &self,
        project: &str,
        sequence: i64,
        revision: &str,
        mut ack: Ack,
        now: i64,
    ) -> Result<Ack, ApiError> {
        self.atomic(|| {
            let mut request = self
                .request(project, Some(sequence))?
                .ok_or_else(|| error("unknown request sequence"))?;
            if request.revision != revision {
                return Err(error("stale request revision; reread dispatch status"));
            }
            if let Some(old) = &request.ack {
                return if old.same_action(&ack) {
                    Ok(old.clone())
                } else {
                    Err(error(
                        "request already acknowledged with a different action",
                    ))
                };
            }
            if request.state != "pending" {
                return Err(error("request is no longer pending"));
            }
            if ack.action == "start" {
                let bead = ack
                    .bead
                    .as_deref()
                    .ok_or_else(|| error("start needs a bead"))?;
                if !request.candidates.iter().any(|id| id == bead) {
                    return Err(error("bead is not a request candidate"));
                }
                let active: Vec<_> = self
                    .dispatches(project)?
                    .into_iter()
                    .filter(Dispatch::unsettled)
                    .collect();
                if active.iter().any(|d| d.bead == bead) {
                    return Err(error(
                        "bead already has an unsettled dispatch; inspect its receipt",
                    ));
                }
                if active.len() >= CONCURRENT {
                    return Err(error("two automatic sentinel slots already reserved"));
                }
                self.count_start(project, now)?;
                let dispatch = Dispatch {
                    id: nuid::next().to_string(),
                    project: project.into(),
                    bead: bead.into(),
                    sequence,
                    tier: ack
                        .tier
                        .clone()
                        .ok_or_else(|| error("start needs a tier"))?,
                    owner: request.owner.clone(),
                    phase: "reserved".into(),
                    reserved_at: now,
                    counted_day: now.div_euclid(86400),
                    started_at: None,
                    name: None,
                    machine: None,
                    pane: None,
                    branch: None,
                    nonce: None,
                    actor: None,
                    heartbeat_at: None,
                    result: None,
                };
                ack.dispatch = Some(dispatch.id.clone());
                self.save_dispatch_inner(&dispatch)?;
            } else if ack.action != "refuse"
                || ack.reason.as_ref().is_none_or(|s| s.trim().is_empty())
            {
                return Err(error(
                    "ack requires start with bead/tier, or refuse with a reason",
                ));
            }
            request.state = "acknowledged".into();
            request.updated = now;
            request.ack = Some(ack.clone());
            self.consume_live_signals(project, &request.events)?;
            self.save_request_inner(&request)?;
            Ok(ack)
        })
    }
    /// An uncertain launch never transitions back to reserved. On a new UTC day
    /// charge its launch to that day as well as its original reservation day.
    pub fn begin_launch(&self, mut dispatch: Dispatch, now: i64) -> Result<Dispatch, ApiError> {
        self.atomic(|| {
            let old = self.dispatch(&dispatch.project, &dispatch.id)?;
            if old.phase != "reserved" { return Err(error("dispatch launch already attempted; retain the slot and inspect pane, mail and branch")); }
            if self.dispatches(&dispatch.project)?.iter().filter(|d|d.unsettled()).count() > CONCURRENT { return Err(error("concurrency invariant violated")); }
            if old.counted_day != now.div_euclid(86400) {
                self.count_start(&dispatch.project, now)?;
                dispatch.counted_day = now.div_euclid(86400);
            }
            dispatch.phase = "launching".into();
            dispatch.nonce = Some(nuid::next().to_string());
            dispatch.started_at = Some(now);
            self.save_dispatch_inner(&dispatch)?;
            Ok(dispatch)
        })
    }
    pub fn stopped(&self, project: &str) -> Result<Option<String>, ApiError> {
        self.db
            .query_row(
                "SELECT reason FROM live_stop WHERE project=?",
                [project],
                |r| r.get(0),
            )
            .optional()
            .map_err(|_| error("cannot read live kill switch"))
    }
    pub fn begin_recovery(&self, mut dispatch: Dispatch, now: i64) -> Result<Dispatch, ApiError> {
        self.atomic(|| {
            let old = self.dispatch(&dispatch.project, &dispatch.id)?;
            if !matches!(
                old.phase.as_str(),
                "running" | "parked" | "checkpoint_pending"
            ) || old.pane.is_none()
            {
                return Err(error(
                    "recovery already attempted or launch receipt missing; retain the slot",
                ));
            }
            self.count_start(&dispatch.project, now)?;
            dispatch.phase = "recovering".into();
            dispatch.nonce = Some(nuid::next().to_string());
            dispatch.started_at = Some(now);
            dispatch.counted_day = now.div_euclid(86400);
            dispatch.result = Some("harness resume admitted; input receipt pending".into());
            self.save_dispatch_inner(&dispatch)?;
            Ok(dispatch)
        })
    }
    pub fn stop(&self, project: &str, reason: &str, now: i64) -> Result<(), ApiError> {
        self.db.execute("INSERT INTO live_stop(project,reason,at) VALUES(?,?,?) ON CONFLICT(project) DO UPDATE SET reason=excluded.reason,at=excluded.at,sequence=NULL WHERE live_stop.reason != excluded.reason", params![project,reason,now])
            .map_err(|_| error("cannot persist live kill switch"))?;
        Ok(())
    }
    pub fn stop_sequence(&self, project: &str) -> Result<Option<i64>, ApiError> {
        Ok(self
            .db
            .query_row(
                "SELECT sequence FROM live_stop WHERE project=?",
                [project],
                |r| r.get::<_, Option<i64>>(0),
            )
            .optional()
            .map_err(|_| error("cannot read stop notice receipt"))?
            .flatten())
    }
    pub fn set_stop_sequence(&self, project: &str, sequence: i64) -> Result<(), ApiError> {
        self.db
            .execute(
                "UPDATE live_stop SET sequence=? WHERE project=?",
                params![sequence, project],
            )
            .map_err(|_| error("cannot save stop notice receipt"))?;
        Ok(())
    }
    pub fn reset_stop(&self, project: &str, reason: &str, now: i64) -> Result<(), ApiError> {
        self.atomic(|| {
            self.db
                .execute(
                    "INSERT INTO live_admin(project,action,reason,at) VALUES(?,'reset',?,?)",
                    params![project, reason, now],
                )
                .map_err(|_| error("cannot record reset review"))?;
            self.db
                .execute("DELETE FROM live_stop WHERE project=?", [project])
                .map_err(|_| error("cannot reset stop latch"))?;
            Ok(())
        })
    }
    pub fn live_view(&self, project: &str, now: i64) -> Result<Value, ApiError> {
        let mut request = self.request(project, None)?;
        if let Some(request) = &mut request {
            request.missing_ack = now.saturating_sub(request.created) >= 600;
        }
        Ok(
            serde_json::json!({"request":request,"dispatches":self.dispatches(project)?,"starts_today":self.day_starts(project,now)?,"stopped":self.stopped(project)?}),
        )
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    pub fn pending(store: &Store, candidates: &[&str], now: i64) -> Request {
        store
            .save_request(Request {
                sequence: 0,
                project: "host/project".into(),
                revision: format!("revision-{now}"),
                state: "pending".into(),
                owner: "t1".into(),
                candidates: candidates.iter().map(|s| (*s).into()).collect(),
                reasons: vec![],
                events: vec![],
                source_revision: "source".into(),
                admission: Value::Null,
                created: now,
                updated: now,
                delivery: "unsent".into(),
                attempts: 0,
                retry_at: None,
                missing_ack: false,
                ack: None,
            })
            .unwrap()
    }
    pub fn start(bead: &str) -> Ack {
        Ack {
            action: "start".into(),
            bead: Some(bead.into()),
            tier: Some("balanced".into()),
            reason: None,
            dispatch: None,
        }
    }
    fn reserve(store: &Store, bead: &str, now: i64) -> Dispatch {
        let request = pending(store, &[bead], now);
        let ack = store
            .acknowledge(
                "host/project",
                request.sequence,
                &request.revision,
                start(bead),
                now,
            )
            .unwrap();
        store
            .dispatch("host/project", ack.dispatch.as_deref().unwrap())
            .unwrap()
    }
    #[test]
    fn resetting_a_stop_audits_the_review_without_freeing_slots_or_counts() {
        let store = Store::memory();
        let d = reserve(&store, "a", 100);
        store.stop("host/project", "duplicate", 100).unwrap();
        store
            .reset_stop("host/project", "inspected panes and branches", 101)
            .unwrap();
        assert!(store.stopped("host/project").unwrap().is_none());
        assert_eq!(store.dispatch("host/project", &d.id).unwrap(), d);
        assert_eq!(store.day_starts("host/project", 101).unwrap(), 1);
        let reason: String = store
            .db
            .query_row(
                "SELECT reason FROM live_admin WHERE project='host/project'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(reason, "inspected panes and branches");
    }
    #[test]
    fn acknowledgment_replay_survives_restart_without_a_second_slot_or_start() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("journal.sqlite");
        let (request, id) = {
            let store = Store::open(&file).unwrap();
            let request = pending(&store, &["a"], 1);
            let ack = store
                .acknowledge(
                    "host/project",
                    request.sequence,
                    &request.revision,
                    start("a"),
                    1,
                )
                .unwrap();
            assert!(store
                .acknowledge("host/project", request.sequence, "stale", start("a"), 1)
                .is_err());
            (request, ack.dispatch.unwrap())
        };
        let store = Store::open(&file).unwrap();
        let replay = store
            .acknowledge(
                "host/project",
                request.sequence,
                &request.revision,
                start("a"),
                86401,
            )
            .unwrap();
        assert_eq!(replay.dispatch.as_deref(), Some(id.as_str()));
        assert_eq!(store.dispatches("host/project").unwrap().len(), 1);
        assert_eq!(store.day_starts("host/project", 1).unwrap(), 1);
        assert_eq!(store.day_starts("host/project", 86401).unwrap(), 0);
        let dispatch = store.dispatch("host/project", &id).unwrap();
        assert_eq!(dispatch.phase, "reserved");
        assert!(
            dispatch.started_at.is_none() && dispatch.pane.is_none() && dispatch.actor.is_none()
        );
        let changed = Ack {
            action: "refuse".into(),
            bead: None,
            tier: None,
            reason: Some("changed".into()),
            dispatch: None,
        };
        assert!(store
            .acknowledge(
                "host/project",
                request.sequence,
                &request.revision,
                changed,
                2
            )
            .is_err());
        let refused = pending(&store, &["b"], 3);
        let refusal = Ack {
            action: "refuse".into(),
            bead: None,
            tier: None,
            reason: Some("no lane".into()),
            dispatch: None,
        };
        assert!(store
            .acknowledge(
                "host/project",
                refused.sequence,
                &refused.revision,
                refusal,
                3
            )
            .unwrap()
            .dispatch
            .is_none());
        assert_eq!(store.dispatches("host/project").unwrap().len(), 1);
        assert_eq!(store.day_starts("host/project", 3).unwrap(), 1);
        assert!(refused.sequence > request.sequence);
    }
    #[test]
    fn concurrency_and_utc_day_caps_are_reserved_atomically_and_never_refunded() {
        let store = Store::memory();
        let mut a = reserve(&store, "a", 1);
        let mut b = reserve(&store, "b", 2);
        let request = pending(&store, &["c"], 3);
        assert!(store
            .acknowledge(
                "host/project",
                request.sequence,
                &request.revision,
                start("c"),
                3
            )
            .is_err());
        assert_eq!(store.day_starts("host/project", 3).unwrap(), 2);
        a.phase = "landed".into();
        store.save_dispatch(&a).unwrap();
        let c = store
            .acknowledge(
                "host/project",
                request.sequence,
                &request.revision,
                start("c"),
                3,
            )
            .unwrap();
        b.phase = "landed".into();
        store.save_dispatch(&b).unwrap();
        let mut c = store
            .dispatch("host/project", c.dispatch.as_deref().unwrap())
            .unwrap();
        c.phase = "landed".into();
        store.save_dispatch(&c).unwrap();
        for n in 4..=8 {
            let mut d = reserve(&store, &format!("task-{n}"), n);
            d.phase = "landed".into();
            store.save_dispatch(&d).unwrap();
        }
        assert_eq!(store.day_starts("host/project", 8).unwrap(), 8);
        let ninth = pending(&store, &["ninth"], 9);
        assert!(store
            .acknowledge(
                "host/project",
                ninth.sequence,
                &ninth.revision,
                start("ninth"),
                9
            )
            .is_err());
        assert_eq!(store.day_starts("host/project", 9).unwrap(), 8);
        store
            .acknowledge(
                "host/project",
                ninth.sequence,
                &ninth.revision,
                start("ninth"),
                86400,
            )
            .unwrap();
        assert_eq!(store.day_starts("host/project", 86400).unwrap(), 1);
    }
    #[test]
    fn a_missing_launch_receipt_keeps_the_slot_across_restart() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("journal.sqlite");
        let id = {
            let store = Store::open(&file).unwrap();
            let d = reserve(&store, "a", 1);
            let d = store.begin_launch(d, 2).unwrap();
            assert_eq!(d.phase, "launching");
            assert!(d.nonce.is_some());
            d.id
        };
        let store = Store::open(&file).unwrap();
        let d = store.dispatch("host/project", &id).unwrap();
        assert!(store.begin_launch(d.clone(), 86402).is_err());
        assert_eq!(store.dispatch("host/project", &id).unwrap(), d);
        assert_eq!(store.day_starts("host/project", 2).unwrap(), 1);
        assert_eq!(store.day_starts("host/project", 86402).unwrap(), 0);
        assert!(d.unsettled());
    }
    #[test]
    fn a_previous_days_reservation_cannot_bypass_todays_eight_start_limit() {
        let store = Store::memory();
        let old = reserve(&store, "old", 86399);
        for n in 0..8 {
            let mut d = reserve(&store, &format!("today-{n}"), 86400 + n);
            d.phase = "landed".into();
            store.save_dispatch(&d).unwrap();
        }
        assert!(store.begin_launch(old.clone(), 86420).is_err());
        assert_eq!(
            store.dispatch("host/project", &old.id).unwrap().phase,
            "reserved"
        );
        assert_eq!(store.day_starts("host/project", 86420).unwrap(), 8);
        let started = store.begin_launch(old, 172800).unwrap();
        assert_eq!(started.counted_day, 2);
        assert_eq!(store.day_starts("host/project", 172800).unwrap(), 1);
    }
}
