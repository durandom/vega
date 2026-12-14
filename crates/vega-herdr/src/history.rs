//! Bounded transient outbox for the central history stream, not a local archive.
//! CLI producers write one receipt; daemon producers use a nonblocking channel.
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

pub const MAX_EVENTS: usize = 256;
pub const MAX_EVENT_BYTES: usize = 256 * 1024;
static SERIAL: AtomicU64 = AtomicU64::new(0);

pub fn root() -> Option<PathBuf> {
    crate::platform::state_home().map(|p| {
        p.join("vega/history-outbox")
            .join(crate::state::post_host())
    })
}

pub fn hash(text: &str) -> String {
    format!("{:x}", Sha256::digest(text.as_bytes()))
}

/// Probe-free envelope construction for daemon producers and ID allocation.
/// A daemon may inherit a real terminal ancestry from the shell that restarted it.
pub fn event(host: &str, kind: &str, data: Value) -> Value {
    event_with_caller(host, kind, data, || None)
}

fn event_with_caller(
    host: &str,
    kind: &str,
    data: Value,
    caller: impl FnOnce() -> Option<crate::mux::TerminalId>,
) -> Value {
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let id = hash(&format!(
        "{host}:{}:{}:{}",
        ts.as_nanos(),
        std::process::id(),
        SERIAL.fetch_add(1, Ordering::Relaxed)
    ));
    // Explicit producer identity wins (including null for daemon events).
    // Only ancestry-verified mux identity may fill an absent caller terminal.
    let pane = data
        .get("pane")
        .cloned()
        .or_else(|| caller().map(|id| json!(id.record_address())));
    let session = data.get("session").cloned();
    json!({"schema":1,"id":id,"ts":ts.as_millis() as u64,"host":host,"kind":kind,
        "project":data.get("project"),"bead":data.get("bead"),"pane":pane,"session":session,"data":data})
}

/// Resolve owner-local project metadata outside the relay loop. Remote cwd
/// strings are descriptive only and must never be resolved on this machine.
pub fn enrich(event: &mut Value) {
    if !event["project"].is_null() || event["data"]["target_host"].as_str().is_some() {
        return;
    }
    let Some(cwd) = event["data"]["cwd"]
        .as_str()
        .filter(|p| Path::new(p).is_absolute() || p.starts_with("~/"))
    else {
        return;
    };
    let path = if let Some(rest) = cwd.strip_prefix("~/") {
        let Some(home) = crate::platform::home() else {
            return;
        };
        home.join(rest)
    } else {
        PathBuf::from(cwd)
    };
    if let Ok(Some(project)) =
        crate::project::resolve_optional(&path, event["host"].as_str().unwrap_or(""))
    {
        event["project"] = json!(project.id);
    }
}

/// CLI capture is best effort: history failure never changes command success.
pub fn emit(kind: &str, data: Value) {
    let host = crate::state::post_host();
    let mut event = event_with_caller(&host, kind, data, || {
        crate::mux::current()
            .and_then(|mux| mux.own())
            .ok()
            .flatten()
    });
    enrich(&mut event);
    let result = root()
        .ok_or_else(|| io::Error::other("no state directory"))
        .and_then(|dir| enqueue(&dir, &event));
    if let Err(e) = result {
        eprintln!("history: event not queued: {e}");
    }
}

/// Cross-process lock, waiting at most ~100 ms. Count and bytes are bounded; a full queue
/// rejects new events rather than deleting already accepted events.
pub fn enqueue(dir: &Path, event: &Value) -> io::Result<()> {
    let bytes = serde_json::to_vec(event)?;
    if bytes.len() > MAX_EVENT_BYTES {
        return Err(io::Error::other("event exceeds 256 KiB outbox limit"));
    }
    fs::create_dir_all(dir)?;
    crate::platform::private_dir(dir)?;
    let lock = crate::platform::private_options(&mut OpenOptions::new())
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.join("lock"))?;
    // A fork elsewhere in this process briefly shares the previous call's lock
    // until its child execs (CLOEXEC); a few short retries ride that out, a
    // real holder still fails within ~100 ms (vega-0ckc).
    let mut tries = 0;
    while !crate::platform::try_lock(&lock).unwrap_or(false) {
        tries += 1;
        if tries == 20 {
            return Err(io::Error::other("outbox busy; event not queued"));
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let id = event["id"]
        .as_str()
        .filter(|id| id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or_else(|| io::Error::other("invalid event id"))?;
    let target = dir.join(format!("{id}.json"));
    if target.exists() {
        return Ok(());
    }
    if pending(dir)?.len() >= MAX_EVENTS {
        return Err(io::Error::other(
            "outbox full (256 events); event not queued",
        ));
    }
    // A single lock protects this temporary path. Startup retries overwrite a
    // partial temp file; only .json receipts are eligible for publication.
    let tmp = dir.join("pending.tmp");
    let mut file = crate::platform::private_options(&mut OpenOptions::new())
        .write(true)
        .create(true)
        .truncate(true)
        .open(&tmp)?;
    file.write_all(&bytes)?;
    file.sync_all()?;
    crate::platform::replace(tmp, target)?;
    crate::platform::sync_dir(dir)?;
    Ok(())
}

pub fn pending(dir: &Path) -> io::Result<Vec<PathBuf>> {
    if !dir.exists() {
        return Ok(Vec::new());
    }
    let mut files = Vec::new();
    for file in fs::read_dir(dir)? {
        let file = file?;
        if file.path().extension().is_some_and(|x| x == "json") {
            files.push(file.path());
        }
    }
    files.sort();
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn caller_is_verified_and_explicit_producer_identity_wins() {
        let caller = || crate::mux::TerminalId::parse("hc:remote/t9");
        assert_eq!(
            event_with_caller("h", "test", json!({}), caller)["pane"],
            "remote/t9"
        );
        assert!(event_with_caller("h", "test", json!({}), || None)["pane"].is_null());
        for pane in [json!("t2"), Value::Null] {
            let event = event_with_caller("h", "test", json!({"pane":pane}), || {
                panic!("explicit identity must not probe mux")
            });
            assert_eq!(event["pane"], pane);
        }
    }

    #[test]
    fn bounded_durable_and_idempotent() {
        let tmp = tempfile::tempdir().unwrap();
        let e = event("h", "mail.sent", json!({"body":"full text"}));
        enqueue(tmp.path(), &e).unwrap();
        enqueue(tmp.path(), &e).unwrap();
        let files = pending(tmp.path()).unwrap();
        assert_eq!(files.len(), 1);
        let saved: Value = serde_json::from_slice(&fs::read(&files[0]).unwrap()).unwrap();
        assert_eq!(saved, e);
        // Fill the rest as receipts: 255 more enqueues cost two fsyncs each, seconds in all.
        for i in 1..MAX_EVENTS {
            let id = hash(&i.to_string());
            fs::write(tmp.path().join(format!("{id}.json")), "{}").unwrap();
        }
        let full = enqueue(tmp.path(), &event("h", "test", Value::Null));
        assert!(full.unwrap_err().to_string().contains("outbox full"));
        assert_eq!(pending(tmp.path()).unwrap().len(), MAX_EVENTS);
        let huge = event("h", "test", json!({"body":"x".repeat(MAX_EVENT_BYTES)}));
        assert!(enqueue(tmp.path(), &huge).is_err());
    }
    #[test]
    fn lock_contention_does_not_wait() {
        let tmp = tempfile::tempdir().unwrap();
        let lock = std::fs::File::create(tmp.path().join("lock")).unwrap();
        crate::platform::lock(&lock).unwrap();
        assert!(enqueue(tmp.path(), &event("h", "test", Value::Null)).is_err());
        assert!(pending(tmp.path()).unwrap().is_empty());
    }
}

/// Host-local evidence only. Unknown acknowledgements are never synthesized
/// from retries rejected by the subject compare-and-set or from local receipts.
#[derive(Default, Debug, serde::Serialize, serde::Deserialize)]
pub struct PublishStatus {
    pub last_acked_ms: Option<u64>,
    pub last_acked_seq: Option<u64>,
    pub last_error: Option<String>,
}

pub fn read_status(dir: &Path) -> io::Result<PublishStatus> {
    match fs::read(dir.join("publish.state")) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(PublishStatus::default()),
        Err(e) => Err(e),
    }
}

/// Written only by the history publisher thread, atomically outside live loops.
pub fn publish_status(dir: &Path, sequence: Option<u64>, error: Option<&str>) -> io::Result<()> {
    let mut state = read_status(dir)?;
    if let Some(seq) = sequence {
        state.last_acked_seq = Some(seq);
        state.last_acked_ms = Some(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64,
        );
    }
    state.last_error = error.map(str::to_owned);
    fs::create_dir_all(dir)?;
    let tmp = dir.join("publish.tmp");
    let mut file = crate::platform::private_options(&mut OpenOptions::new())
        .write(true)
        .create(true)
        .truncate(true)
        .open(&tmp)?;
    file.write_all(&serde_json::to_vec(&state)?)?;
    file.sync_all()?;
    crate::platform::replace(tmp, dir.join("publish.state"))?;
    crate::platform::sync_dir(dir)
}

#[cfg(test)]
mod status_tests {
    use super::*;
    #[test]
    fn evidence_survives_errors_and_has_no_receipt_extension() {
        let dir = tempfile::tempdir().unwrap();
        assert!(read_status(dir.path()).unwrap().last_acked_seq.is_none());
        publish_status(dir.path(), None, Some("broker unreachable")).unwrap();
        assert!(read_status(dir.path()).unwrap().last_acked_seq.is_none());
        publish_status(dir.path(), Some(7), None).unwrap();
        let status = read_status(dir.path()).unwrap();
        assert_eq!(status.last_acked_seq, Some(7));
        assert!(status.last_acked_ms.is_some());
        publish_status(dir.path(), None, Some("publish failed")).unwrap();
        let failed = read_status(dir.path()).unwrap();
        assert_eq!(failed.last_acked_ms, status.last_acked_ms);
        assert_eq!(failed.last_acked_seq, Some(7));
        assert_eq!(failed.last_error.as_deref(), Some("publish failed"));
        assert!(pending(dir.path()).unwrap().is_empty());
        std::fs::write(dir.path().join("publish.state"), b"bad").unwrap();
        assert!(read_status(dir.path()).is_err());
    }
}
