//! CLI event stream plus periodic complete reconciliation (also sees sidecar changes).
//! The CLI exposes no attach acknowledgement. Reconcile again after startup and on
//! every wake, rather than treating its process start as an atomic snapshot barrier.
use super::*;
use std::{
    collections::VecDeque,
    io::{BufRead, BufReader},
    process::{Child, Stdio},
    sync::mpsc,
};

pub(super) struct Stream {
    child: Option<Child>,
    _tree: crate::platform::ProcessTree,
    lines: mpsc::Receiver<std::io::Result<String>>,
    rows: BTreeMap<TerminalId, Terminal>,
    pending: VecDeque<Event>,
    seq: Option<u64>,
    synced: bool,
    checked: Instant,
    heartbeat: Instant,
}
impl Stream {
    pub fn start(deadline: Deadline) -> Result<Self, Failure> {
        Identity::read(deadline)?;
        let mut cmd = transport::command(deadline)?;
        crate::platform::isolate(&mut cmd);
        let mut child = cmd
            .args(["events", "--all", "--json"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(transport::io_error)?;
        let tree = match crate::platform::ProcessTree::attach(&mut child) {
            Ok(t) => t,
            Err(e) => {
                crate::kill_and_reap(child);
                return Err(transport::io_error(e));
            }
        };
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| bad("event pipe unavailable"))?;
        let (tx, lines) = mpsc::sync_channel(256);
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        Ok(Self {
            child: Some(child),
            _tree: tree,
            lines,
            rows: BTreeMap::new(),
            pending: VecDeque::new(),
            seq: None,
            synced: false,
            checked: Instant::now(),
            heartbeat: Instant::now(),
        })
    }
    fn reconcile(&mut self, deadline: Deadline, snapshot: bool) -> Result<(), Failure> {
        let ts = Rex.scan(deadline)?;
        let rows: BTreeMap<_, _> = ts.iter().map(|t| (t.id.clone(), t.clone())).collect();
        if snapshot {
            self.pending.push_back(Event::Snapshot(ts));
        } else {
            for t in rows.values() {
                match self.rows.get(&t.id) {
                    None => self.pending.push_back(Event::Created(t.clone())),
                    Some(old) if old != t => self.pending.push_back(
                        if old.state == State::Live && matches!(t.state, State::Finished { .. }) {
                            Event::Finished(t.clone())
                        } else {
                            Event::Changed(t.clone())
                        },
                    ),
                    _ => (),
                }
            }
            for id in self.rows.keys() {
                if !rows.contains_key(id) {
                    self.pending.push_back(Event::Removed(id.clone()));
                }
            }
        }
        self.rows = rows;
        self.synced = true;
        self.checked = Instant::now();
        Ok(())
    }
    fn parse(&mut self, line: &str, deadline: Deadline) -> Result<(), Failure> {
        let v: Value = serde_json::from_str(line).map_err(|_| bad("invalid Rex event JSON"))?;
        let kind = string(&v, "type")?;
        let seq = v["seq"]
            .as_u64()
            .ok_or_else(|| bad("event lacks sequence"))?;
        if self.seq.is_some_and(|old| seq <= old) {
            return Ok(());
        }
        let gap = self.seq.is_some_and(|old| seq != old + 1);
        self.seq = Some(seq);
        if gap {
            self.pending.push_back(Event::Missed);
            return self.reconcile(deadline, true);
        }
        if kind == "block_event" && v["event"]["type"] == "child_exited" {
            let id = block_id(string(&v, "block_id")?)?;
            let identity = Identity::read(deadline)?;
            let store = Store::open(deadline)?;
            if let Some(mut r) = store.read(&id, &identity)? {
                let code = v["event"]["payload"]["exit_code"]
                    .as_i64()
                    .and_then(|n| i32::try_from(n).ok())
                    .filter(|n| *n >= 0);
                finish(&mut r.terminal, code);
                store.put(&r)?;
            }
        }
        self.reconcile(deadline, false)
    }
}
impl Events for Stream {
    fn next(&mut self, timeout: Duration) -> Result<Option<Event>, Failure> {
        let deadline = Deadline::new(timeout);
        if let Some(e) = self.pending.pop_front() {
            return Ok(Some(e));
        }
        if !self.synced {
            self.reconcile(deadline, true)?;
            return Ok(self.pending.pop_front());
        }
        loop {
            let left = match deadline.left() {
                Ok(d) => d,
                Err(_) => return Ok(None),
            };
            match self
                .lines
                .recv_timeout(left.min(Duration::from_millis(100)))
            {
                Ok(Ok(line)) => self.parse(&line, deadline)?,
                Ok(Err(_)) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(Failure::new(
                        "rex_unavailable",
                        "Rex event stream disconnected",
                        "resubscribe for a fresh terminal snapshot",
                    ))
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if self.checked.elapsed() >= Duration::from_secs(1) {
                        self.reconcile(deadline, false)?;
                    }
                    if self.heartbeat.elapsed() >= Duration::from_secs(10) {
                        self.heartbeat = Instant::now();
                        return Ok(Some(Event::Heartbeat));
                    }
                }
            }
            if let Some(e) = self.pending.pop_front() {
                return Ok(Some(e));
            }
        }
    }
}
impl Drop for Stream {
    fn drop(&mut self) {
        if let Some(child) = self.child.take() {
            crate::kill_and_reap(child);
        }
    }
}
