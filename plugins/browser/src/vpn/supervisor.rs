//! Detached observer: autossh remains the tunnel owner. Drain stderr into a
//! bounded two-file log and retain its actual exit status after the CLI exits.
use super::*;
use std::io::{Read, Write};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::process::Child;
use std::time::{SystemTime, UNIX_EPOCH};

pub(crate) const WORKER: &str = "__vpn-supervisor";
const LOG_LIMIT: u64 = 64 * 1024;

pub(super) fn spawn() -> Result<Child, Failure> {
    let mut command = Command::new("nohup");
    command
        .arg(env::current_exe().map_err(|e| fail(e.to_string()))?)
        .arg(WORKER)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // A caller's terminal/process group must not own this long-lived observer.
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    command.spawn().map_err(|e| fail(e.to_string()))
}

fn timestamp() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub(super) fn last_exit(state: &std::path::Path) -> serde_json::Value {
    fs::read(state.join("supervisor-exit.json"))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or(serde_json::Value::Null)
}

fn log(state: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    let path = state.join("supervisor.log");
    if fs::metadata(&path).is_ok_and(|m| m.len() + bytes.len() as u64 > LOG_LIMIT) {
        fs::rename(&path, state.join("supervisor.log.1"))?;
    }
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?
        .write_all(bytes)
}

pub(crate) fn run() -> Result<(), Failure> {
    let v = Vpn::load(true)?;
    let started = timestamp();
    let result = observe(&v, started);
    let record = match &result {
        Ok(status) => serde_json::json!({"started_unix":started, "exited_unix":timestamp(),
            "code":status.code(), "signal":status.signal()}),
        Err(error) => serde_json::json!({"started_unix":started, "exited_unix":timestamp(),
            "error":error.message}),
    };
    let mut file = tempfile::NamedTempFile::new_in(&v.state).map_err(|e| fail(e.to_string()))?;
    serde_json::to_writer(&mut file, &record).map_err(|e| fail(e.to_string()))?;
    file.persist(v.state.join("supervisor-exit.json"))
        .map_err(|e| fail(e.to_string()))?;
    result.map(|_| ())
}

fn observe(v: &Vpn, started: u64) -> Result<std::process::ExitStatus, Failure> {
    log(
        &v.state,
        format!("\n[{started}] starting autossh for {}\n", v.host).as_bytes(),
    )
    .map_err(|e| fail(e.to_string()))?;
    let mut child = Command::new("autossh")
        .args(["-M", "0", "-N", "-T", "-a", "-D"])
        .arg(format!("127.0.0.1:{}", v.socks))
        .args([
            "-o",
            "BatchMode=yes",
            "-o",
            "ExitOnForwardFailure=yes",
            "-o",
            "ConnectTimeout=10",
            "-o",
            "ServerAliveInterval=30",
            "-o",
            "ServerAliveCountMax=3",
            "-o",
            "ControlMaster=yes",
            "-o",
            "ControlPersist=no",
            "-S",
        ])
        .arg(v.socket())
        .arg(&v.host)
        // Retry transient first-connect failures too; the caller still has a
        // bounded startup wait. Don't inherit a session's restart limit.
        .env("AUTOSSH_GATETIME", "0")
        .env("AUTOSSH_MAXSTART", "-1")
        .env("AUTOSSH_LOGLEVEL", "6")
        .env("AUTOSSH_LOGFILE", "/dev/stderr")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| fail(e.to_string()))?;
    if let Err(e) = fs::write(v.state.join("autossh.pid"), child.id().to_string()) {
        let _ = child.kill();
        let _ = child.wait();
        return Err(fail(e.to_string()));
    }
    let mut stderr = child.stderr.take().expect("piped stderr");
    let state = v.state.clone();
    let (done, drained) = std::sync::mpsc::channel();
    thread::spawn(move || {
        let mut buffer = [0; 4096];
        // Keep draining even if disk writes fail, so diagnostics cannot block SSH.
        while let Ok(n) = stderr.read(&mut buffer) {
            if n == 0 {
                break;
            }
            let _ = log(&state, &buffer[..n]);
        }
        let _ = done.send(());
    });
    let status = child.wait().map_err(|e| fail(e.to_string()))?;
    // A surviving SSH descendant can retain stderr after autossh is killed.
    // Never let that hide the supervisor's death record.
    let _ = drained.recv_timeout(Duration::from_millis(200));
    Ok(status)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logs_rotate_with_bounded_retention() {
        let dir = tempfile::tempdir().unwrap();
        let chunk = [b'x'; 4096];
        for _ in 0..100 {
            log(dir.path(), &chunk).unwrap();
        }
        for name in ["supervisor.log", "supervisor.log.1"] {
            assert!(fs::metadata(dir.path().join(name)).unwrap().len() <= LOG_LIMIT);
        }
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
    }
}
