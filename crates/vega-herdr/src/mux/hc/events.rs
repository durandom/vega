//! A bounded subscription over hc connect. Drop tears down only this client.
use super::*;
use std::{
    io::{BufRead, BufReader, Write},
    process::{Child, ChildStdin, Command, Stdio},
    sync::{mpsc, Arc, Mutex},
    time::Instant,
};

pub(super) struct Stream {
    child: Option<Child>,
    _tree: crate::platform::ProcessTree,
    _stdin: ChildStdin,
    lines: mpsc::Receiver<std::io::Result<String>>,
    stderr: Arc<Mutex<Vec<u8>>>,
    seq: u64,
    synced: bool,
    pending: Option<Event>,
    terminals: BTreeMap<String, Value>,
}

impl Stream {
    pub(super) fn start() -> Result<Self, Failure> {
        let mut cmd = Command::new("hc");
        crate::platform::isolate(&mut cmd);
        let mut child = cmd
            .arg("connect")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(crate::hc::transport_error)?;
        let tree = match crate::platform::ProcessTree::attach(&mut child) {
            Ok(tree) => tree,
            Err(e) => {
                crate::kill_and_reap(child);
                return Err(crate::hc::transport_error(e));
            }
        };
        let stdin = child.stdin.take().expect("piped stdin");
        let stdout = child.stdout.take().expect("piped stdout");
        let stderr = child.stderr.take().expect("piped stderr");
        let (tx, lines) = mpsc::sync_channel(256);
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let failed = line.is_err();
                if tx.send(line).is_err() || failed {
                    break;
                }
            }
        });
        let tail = Arc::new(Mutex::new(Vec::new()));
        let captured = Arc::clone(&tail);
        std::thread::spawn(move || crate::drain_rpc_stderr(stderr, &captured));
        // Bound writing as well as reading, even if a broken client never reads stdin.
        let (written, result) = mpsc::channel();
        std::thread::spawn(move || {
            let mut stdin = stdin;
            let result = stdin.write_all(&crate::hc::request("events.subscribe", json!({})));
            let _ = written.send(result.map(|()| stdin));
        });
        let stdin = match result.recv_timeout(crate::DAEMON_CALL_TIMEOUT) {
            Ok(Ok(stdin)) => stdin,
            result => {
                crate::kill_and_reap(child);
                return Err(match result {
                    Ok(Err(e)) => crate::hc::transport_error(e),
                    _ => crate::hc::timeout_error(),
                });
            }
        };
        Ok(Self {
            child: Some(child),
            _tree: tree,
            _stdin: stdin,
            lines,
            stderr: tail,
            seq: 0,
            synced: false,
            pending: None,
            terminals: BTreeMap::new(),
        })
    }

    fn snapshot(&mut self, v: &Value) -> Result<Event, Failure> {
        crate::hc::validate_result("events.subscribe", v)?;
        let mut terminals = BTreeMap::new();
        let mut rows = vec![];
        for raw in v["terminals"]
            .as_array()
            .ok_or_else(|| bad("event snapshot has no terminals"))?
        {
            let t = terminal(raw)?;
            terminals.insert(t.id.address(), raw.clone());
            rows.push(t);
        }
        self.seq = v["seq"].as_u64().unwrap_or(0);
        self.terminals = terminals;
        self.synced = true;
        Ok(Event::Snapshot(rows))
    }

    fn parse(&mut self, v: Value) -> Result<Option<Event>, Failure> {
        if !self.synced {
            validate_subscription_reply(&v)?;
            let result = crate::hc::decode(
                "events.subscribe",
                crate::RpcLine {
                    line: Ok(v.to_string().into_bytes()),
                    stderr: self.stderr.lock().expect("stderr tail lock").clone(),
                },
            )?;
            return self.snapshot(&result).map(Some);
        }
        // Also accept a separately delivered snapshot from compatible transports.
        if v.get("terminals").is_some() {
            return self.snapshot(&v).map(Some);
        }
        match v["method"].as_str() {
            Some("heartbeat") => return Ok(Some(Event::Heartbeat)),
            Some("missed") => {
                self.terminals.clear();
                // hc 0.1.19's missed notification carries the replacement
                // snapshot itself. Expose both facts in the typed stream.
                if v["params"].get("terminals").is_some() {
                    self.pending = Some(self.snapshot(&v["params"])?);
                }
                return Ok(Some(Event::Missed));
            }
            Some("snapshot") => return self.snapshot(&v["params"]).map(Some),
            Some("event") => (),
            _ => return Err(bad("unknown hc stream envelope")),
        }
        let e = &v["params"];
        let seq = e["seq"]
            .as_u64()
            .ok_or_else(|| bad("event without sequence"))?;
        if seq <= self.seq {
            return Ok(None);
        }
        self.seq = seq;
        let Some(address) = e["terminal"].as_str() else {
            return Ok(None);
        };
        let id = TerminalId::parse(address)
            .filter(|id| id.backend == Backend::Hc)
            .ok_or_else(|| bad("event has invalid terminal address"))?;
        let kind = e["type"]
            .as_str()
            .ok_or_else(|| bad("event without type"))?;
        if kind == "removed" {
            self.terminals.remove(address);
            return Ok(Some(Event::Removed(id)));
        }
        if matches!(kind, "created" | "restarted") {
            let t = terminal(&e["data"])?;
            self.terminals.insert(address.into(), e["data"].clone());
            return Ok(Some(Event::Created(t)));
        }
        if !matches!(
            kind,
            "finished"
                | "lost"
                | "foreground"
                | "status"
                | "turn"
                | "title"
                | "labels"
                | "keep"
                | "size"
        ) {
            return Ok(None);
        }
        let Some(raw) = self.terminals.get_mut(address) else {
            // No partial terminal escapes after a missed snapshot.
            return Ok(None);
        };
        if kind == "foreground" {
            raw["foreground"] = e["data"].clone();
        } else {
            let data = e["data"]
                .as_object()
                .ok_or_else(|| bad("terminal event has no data"))?;
            for (k, v) in data {
                // A turn's state is the agent's word, not live/finished.
                if kind == "turn" && k == "state" {
                    continue;
                }
                raw[k] = v.clone();
            }
        }
        if matches!(kind, "finished" | "lost") {
            raw["state"] = if kind == "finished" {
                "finished"
            } else {
                "live"
            }
            .into();
            raw["status"] = Value::Null;
            raw["foreground"] = Value::Null;
            if kind == "lost" {
                raw["pid"] = Value::Null;
            }
        }
        let t = terminal(raw)?;
        Ok(Some(if kind == "finished" {
            Event::Finished(t)
        } else {
            Event::Changed(t)
        }))
    }
}

impl Events for Stream {
    fn next(&mut self, timeout: Duration) -> Result<Option<Event>, Failure> {
        if let Some(event) = self.pending.take() {
            return Ok(Some(event));
        }
        let deadline = Instant::now() + timeout;
        loop {
            let line = match self
                .lines
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            {
                Ok(line) => line.map_err(crate::hc::transport_error)?,
                Err(mpsc::RecvTimeoutError::Timeout) => return Ok(None),
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(Failure::new(
                        "hc_unavailable",
                        "hc event stream closed",
                        "reconnect and take a fresh snapshot",
                    ))
                }
            };
            let v = serde_json::from_str(&line).map_err(|_| bad("invalid hc event JSON"))?;
            if let Some(event) = self.parse(v)? {
                return Ok(Some(event));
            }
            if Instant::now() >= deadline {
                return Ok(None);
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

fn validate_subscription_reply(v: &Value) -> Result<(), Failure> {
    if v["jsonrpc"] != "2.0" || v["id"] != 1 {
        return Err(bad("invalid events.subscribe reply"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subscription_rejects_mismatched_envelopes_before_accepting_a_snapshot() {
        for value in [json!({"jsonrpc":"2.0","id":2}), json!({"id":1})] {
            let error = validate_subscription_reply(&value).unwrap_err();
            assert!(error.is_bad_output());
            assert_eq!(error.message, "invalid events.subscribe reply");
        }
        assert!(validate_subscription_reply(&json!({"jsonrpc":"2.0","id":1})).is_ok());
    }
}
