//! Internal owner-local command execution. Callers authorize before entering Mux.
use super::*;
use std::{
    io::{Read, Seek, Write},
    process::{Command, Stdio},
    sync::mpsc,
};
const LIMIT: usize = 8 * 1024 * 1024;
fn drain(mut pipe: impl Read + Send + 'static) -> mpsc::Receiver<(Vec<u8>, bool)> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let mut buf = [0u8; 8192];
        let mut truncated = false;
        while let Ok(n) = pipe.read(&mut buf) {
            if n == 0 {
                break;
            }
            let keep = n.min(LIMIT.saturating_sub(bytes.len()));
            bytes.extend_from_slice(&buf[..keep]);
            truncated |= keep < n;
        }
        let _ = tx.send((bytes, truncated));
    });
    rx
}
pub(super) fn run(spec: &Exec) -> Result<ExecOutput, Failure> {
    let start = Instant::now();
    let deadline = Deadline::new(spec.timeout);
    let (bin, args) = spec
        .argv
        .split_first()
        .ok_or_else(|| Failure::new("usage", "exec requires direct argv", "supply a program"))?;
    let mut input = tempfile::tempfile().map_err(transport::io_error)?;
    input
        .write_all(spec.stdin.as_deref().unwrap_or_default())
        .map_err(transport::io_error)?;
    input.rewind().map_err(transport::io_error)?;
    let mut cmd = Command::new(bin);
    cmd.args(args)
        .stdin(Stdio::from(input))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    crate::platform::isolate(&mut cmd);
    deadline.left()?;
    let mut child = cmd.spawn().map_err(transport::io_error)?;
    let _tree = match crate::platform::ProcessTree::attach(&mut child) {
        Ok(t) => t,
        Err(e) => {
            crate::kill_and_reap(child);
            return Err(transport::io_error(e));
        }
    };
    let out = drain(
        child
            .stdout
            .take()
            .ok_or_else(|| bad("stdout pipe missing"))?,
    );
    let err = drain(
        child
            .stderr
            .take()
            .ok_or_else(|| bad("stderr pipe missing"))?,
    );
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break Some(s),
            Ok(None) => (),
            Err(e) => {
                crate::kill_and_reap(child);
                return Err(transport::io_error(e));
            }
        }
        if deadline.left().is_err() {
            break None;
        }
        std::thread::sleep(
            deadline
                .left()
                .unwrap_or_default()
                .min(Duration::from_millis(10)),
        );
    };
    let timed_out = status.is_none();
    if timed_out {
        crate::kill_and_reap(child);
    } else {
        crate::platform::kill_tree(&mut child);
    }
    let mut truncated = false;
    let mut receive =
        |rx: mpsc::Receiver<(Vec<u8>, bool)>| match rx.recv_timeout(Duration::from_millis(100)) {
            Ok((bytes, t)) => {
                truncated |= t;
                bytes
            }
            Err(_) => {
                truncated = true;
                vec![]
            }
        };
    let stdout = receive(out);
    let stderr = receive(err);
    #[cfg(unix)]
    let signal = {
        use std::os::unix::process::ExitStatusExt;
        status.as_ref().and_then(|s| s.signal())
    };
    #[cfg(windows)]
    let signal = None;
    Ok(ExecOutput {
        code: status.and_then(|s| s.code()),
        signal,
        stdout,
        stderr,
        elapsed: start.elapsed(),
        truncated,
        timed_out,
    })
}
