//! Durable confirmations and write journal. A pending row commits before Beads IO.
use super::error;
use super::intent::Plan;
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use std::fs::{File, OpenOptions};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::time::Duration;
use vega_api::ApiError;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Event {
    pub id: String,
    pub seq: i64,
    pub at: String,
    pub actor: String,
    pub outcome: String,
    pub plan: Plan,
    pub retired: Vec<String>,
}

pub struct Store {
    pub(super) db: Connection,
    // All owner API operations serialize, including across vegad processes.
    _lock: Option<File>,
}
impl Store {
    pub fn open(path: &Path) -> Result<Self, ApiError> {
        let parent = path
            .parent()
            .ok_or_else(|| error("no steering state directory"))?;
        std::fs::create_dir_all(parent)
            .map_err(|_| error("cannot create steering state directory"))?;
        let lock = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .mode(0o600)
            .open(path.with_extension("lock"))
            .map_err(|_| error("cannot open steering lock"))?;
        lock.try_lock()
            .map_err(|_| error("steering operation already running; retry"))?;
        OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .open(path)
            .map_err(|_| error("cannot open steering state"))?;
        Self::init(
            Connection::open(path).map_err(|_| error("cannot open steering database"))?,
            Some(lock),
        )
    }
    fn init(db: Connection, lock: Option<File>) -> Result<Self, ApiError> {
        db.busy_timeout(Duration::from_secs(1))
            .map_err(|_| error("cannot configure steering database"))?;
        db.execute_batch(
            "PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL;
            CREATE TABLE IF NOT EXISTS steer_event (
                seq INTEGER PRIMARY KEY AUTOINCREMENT, id TEXT UNIQUE NOT NULL,
                project TEXT NOT NULL, bead TEXT NOT NULL, at TEXT NOT NULL,
                actor TEXT NOT NULL, outcome TEXT NOT NULL, plan TEXT NOT NULL,
                retired TEXT NOT NULL DEFAULT '[]');
            CREATE INDEX IF NOT EXISTS steering_project ON steer_event(project,seq);
            CREATE TABLE IF NOT EXISTS steering_epoch(id INTEGER PRIMARY KEY CHECK(id=1),version INTEGER NOT NULL);
            INSERT OR IGNORE INTO steering_epoch VALUES(1,0);
            CREATE TRIGGER IF NOT EXISTS steering_epoch_insert AFTER INSERT ON steer_event BEGIN UPDATE steering_epoch SET version=version+1; END;
            CREATE TRIGGER IF NOT EXISTS steering_epoch_update AFTER UPDATE ON steer_event BEGIN UPDATE steering_epoch SET version=version+1; END;
            CREATE TABLE IF NOT EXISTS preview_signal(project TEXT NOT NULL,id TEXT NOT NULL,PRIMARY KEY(project,id));
            CREATE TABLE IF NOT EXISTS preview_scan(seq INTEGER PRIMARY KEY AUTOINCREMENT,project TEXT NOT NULL,success INTEGER NOT NULL,record TEXT NOT NULL);",
        )
        .map_err(|_| error("cannot initialize steering database"))?;
        super::live_store::init(&db)?;
        Ok(Self { db, _lock: lock })
    }
    #[cfg(test)]
    pub fn memory() -> Self {
        Self::init(Connection::open_in_memory().unwrap(), None).unwrap()
    }
    pub fn version(&self) -> Result<i64, ApiError> {
        self.db
            .query_row("SELECT version FROM steering_epoch WHERE id=1", [], |r| {
                r.get(0)
            })
            .map_err(|_| error("cannot read steering generation"))
    }
    pub fn events(&self, project: &str) -> Result<Vec<Event>, ApiError> {
        let mut stmt = self.db.prepare("SELECT id,seq,at,actor,outcome,plan,retired FROM steer_event WHERE project=? ORDER BY seq")
            .map_err(|_| error("cannot read steering journal"))?;
        let values = stmt
            .query_map([project], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, String>(6)?,
                ))
            })
            .map_err(|_| error("cannot query steering journal"))?;
        values
            .map(|r| {
                let (id, seq, at, actor, outcome, plan, retired) =
                    r.map_err(|_| error("cannot decode steering row"))?;
                let plan: Plan = serde_json::from_str(&plan)
                    .map_err(|_| error("invalid steering event plan"))?;
                if plan.schema != 1
                    || plan.project != project
                    || plan.bead.is_empty()
                    || (actor != "Slayer via Work"
                        && !(actor == "unknown"
                            && ["conflict", "superseded"].contains(&outcome.as_str())))
                    || !["preview", "pending", "applied", "conflict", "superseded"]
                        .contains(&outcome.as_str())
                {
                    return Err(error("unsupported or inconsistent steering event"));
                }
                Ok(Event {
                    id,
                    seq,
                    at,
                    actor,
                    outcome,
                    plan,
                    retired: serde_json::from_str(&retired)
                        .map_err(|_| error("invalid steering lifecycle state"))?,
                })
            })
            .collect()
    }
    pub fn preview(&self, plan: Plan) -> Result<Event, ApiError> {
        self.record(plan, "preview", "Slayer via Work")
    }
    pub fn observed(&self, plan: Plan) -> Result<Event, ApiError> {
        self.record(plan, "conflict", "unknown")
    }
    fn record(&self, plan: Plan, outcome: &str, actor: &str) -> Result<Event, ApiError> {
        let id = nuid::next().to_string();
        let at = time::OffsetDateTime::now_utc()
            .format(&time::format_description::well_known::Rfc3339)
            .map_err(|_| error("cannot stamp steering action"))?;
        let text =
            serde_json::to_string(&plan).map_err(|_| error("cannot encode steering plan"))?;
        self.db.execute("INSERT INTO steer_event(id,project,bead,at,actor,outcome,plan) VALUES(?,?,?,?,?,?,?)",
            params![id,plan.project,plan.bead,at,actor,outcome,text]).map_err(|_| error("cannot save steering preview"))?;
        Ok(Event {
            id,
            seq: self.db.last_insert_rowid(),
            at,
            actor: actor.into(),
            outcome: outcome.into(),
            plan,
            retired: vec![],
        })
    }
    pub fn outcome(&self, id: &str, value: &str) -> Result<(), ApiError> {
        self.db
            .execute(
                "UPDATE steer_event SET outcome=? WHERE id=?",
                params![value, id],
            )
            .map_err(|_| error("cannot record steering outcome"))?;
        Ok(())
    }
    pub fn retire(&self, event: &Event, retired: &[String]) -> Result<(), ApiError> {
        let text = serde_json::to_string(retired)
            .map_err(|_| error("cannot encode steering lifecycle"))?;
        self.db
            .execute(
                "UPDATE steer_event SET retired=? WHERE id=?",
                params![text, event.id],
            )
            .map_err(|_| error("cannot save steering lifecycle"))?;
        Ok(())
    }
    pub fn applied(&self, event: &Event) -> Result<(), ApiError> {
        if event.actor != "Slayer via Work" {
            return Err(error("unattributed conflicts need a new confirmation"));
        }
        // One atomic receipt retires older unresolved writes on this target.
        self.db
            .execute_batch("BEGIN IMMEDIATE")
            .map_err(|_| error("steering journal busy"))?;
        let result = (|| {
            self.db.execute("UPDATE steer_event SET outcome='superseded' WHERE project=? AND bead=? AND seq<? AND outcome IN ('pending','conflict')",
                params![event.plan.project,event.plan.bead,event.seq]).map_err(|_| error("cannot retire older steering uncertainty"))?;
            self.outcome(&event.id, "applied")
        })();
        if result.is_ok() {
            self.db
                .execute_batch("COMMIT")
                .map_err(|_| error("cannot commit steering receipt"))?;
        } else {
            let _ = self.db.execute_batch("ROLLBACK");
        }
        result
    }
    pub fn record_scan(&self, mut scan: super::dispatch::Scan) -> Result<bool, ApiError> {
        self.db
            .execute_batch("BEGIN IMMEDIATE")
            .map_err(|_| error("preview journal busy"))?;
        let result = (|| {
            let mut fresh = vec![];
            for signal in &scan.triggers {
                let changed = self
                    .db
                    .execute(
                        "INSERT OR IGNORE INTO preview_signal(project,id) VALUES(?,?)",
                        params![scan.project, signal.id],
                    )
                    .map_err(|_| error("cannot deduplicate preview event"))?;
                if changed != 0 {
                    fresh.push(signal.clone());
                }
            }
            if fresh.is_empty() {
                return Ok(false);
            }
            scan.triggers = fresh;
            scan.would_wake = !scan.qualified.is_empty()
                || scan
                    .triggers
                    .iter()
                    .any(|e| e.kind != vega_herdr::steering::Kind::Tick);
            let text =
                serde_json::to_string(&scan).map_err(|_| error("cannot encode preview scan"))?;
            self.db
                .execute(
                    "INSERT INTO preview_scan(project,success,record) VALUES(?,?,?)",
                    params![scan.project, scan.error.is_none(), text],
                )
                .map_err(|_| error("cannot record preview scan"))?;
            Ok(true)
        })();
        if result.is_ok() {
            self.db
                .execute_batch("COMMIT")
                .map_err(|_| error("cannot commit preview scan"))?;
        } else {
            let _ = self.db.execute_batch("ROLLBACK");
        }
        result
    }
    pub fn latest_scan(
        &self,
        project: &str,
        success: bool,
    ) -> Result<Option<serde_json::Value>, ApiError> {
        use rusqlite::OptionalExtension;
        let sql = if success {
            "SELECT record FROM preview_scan WHERE project=? AND success=1 ORDER BY seq DESC LIMIT 1"
        } else {
            "SELECT record FROM preview_scan WHERE project=? ORDER BY seq DESC LIMIT 1"
        };
        let text: Option<String> = self
            .db
            .query_row(sql, [project], |r| r.get(0))
            .optional()
            .map_err(|_| error("cannot read preview scan"))?;
        text.map(|s| serde_json::from_str(&s).map_err(|_| error("invalid preview scan")))
            .transpose()
    }
}
