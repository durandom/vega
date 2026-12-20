//! Local checks of a `.beads` dir. A data dir copied from another machine
//! carries that machine's server config and lock files (rally-ng,
//! 2026-10-11); `vega bd init` therefore always clones fresh from the remote,
//! and `vega bd status` flags what such a copy left behind.

use std::fs;
use std::io;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

const LIMIT: Duration = Duration::from_millis(500);

/// Findings for `beads` (the `.beads` dir), one line each; empty when clean.
pub fn check(beads: &Path) -> Vec<String> {
    Check::start(beads).finish()
}

/// One local check in the short-lived status CLI. Start it while printing
/// the project rows and collect it afterwards, in the same project order.
pub struct Check<'a> {
    beads: &'a Path,
    deadline: Instant,
    result: mpsc::Receiver<Vec<String>>,
}

impl<'a> Check<'a> {
    pub fn start(beads: &'a Path) -> Self {
        Self::spawn(beads, LIMIT, inspect)
    }

    fn spawn(
        beads: &'a Path,
        limit: Duration,
        inspect: impl FnOnce(&Path) -> Vec<String> + Send + 'static,
    ) -> Self {
        let deadline = Instant::now() + limit;
        let (tx, result) = mpsc::channel();
        let dir = beads.to_owned();
        // Even stat or canonicalize can block on a file provider. Never join
        // a stuck worker. A failed spawn drops tx and reports unavailable.
        let _ = std::thread::Builder::new()
            .name("bd-doctor".into())
            .spawn(move || {
                let _ = tx.send(inspect(&dir));
            });
        Self {
            beads,
            deadline,
            result,
        }
    }

    /// Waiting for an earlier clone spends this clone's budget too.
    pub fn finish(self) -> Vec<String> {
        let left = self.deadline.saturating_duration_since(Instant::now());
        let issue = match self.result.recv_timeout(left) {
            Ok(findings) => return findings,
            Err(RecvTimeoutError::Timeout) => "timed out",
            Err(RecvTimeoutError::Disconnected) => "unavailable",
        };
        vec![format!(
            "unknown: local Beads check {issue} for {}",
            self.beads.display()
        )]
    }
}

fn inspect(beads: &Path) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(cfg) = read(beads, "dolt-server-config.yaml", &mut out) {
        if let Some(dir) = cfg_dir(&cfg) {
            let canon = beads.canonicalize().unwrap_or_else(|_| beads.to_path_buf());
            let d = Path::new(&dir);
            let d = d.canonicalize().unwrap_or_else(|_| d.to_path_buf());
            if !d.starts_with(&canon) {
                out.push(format!(
                    "foreign server config: dolt-server-config.yaml points at {dir}, not below {}; copied from another machine? Provision a fresh clone with vega bd init",
                    beads.display()
                ));
            }
        }
    }
    if let Some(pid) =
        read(beads, "dolt-server.pid", &mut out).and_then(|s| s.trim().parse::<u32>().ok())
    {
        if !alive(pid) {
            out.push(format!(
                "stale server pid: dolt-server.pid names {pid}, which is not running here (a copy, or a crash); bd dolt stop, then bd dolt start"
            ));
        }
    }
    out
}

fn read(beads: &Path, name: &str, out: &mut Vec<String>) -> Option<String> {
    let path = beads.join(name);
    match read_local(&path) {
        Ok(text) => Some(text),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => {
            out.push(format!("unknown: {} ({e})", path.display()));
            None
        }
    }
}

fn read_local(path: &Path) -> io::Result<String> {
    // Follow symlinks just as open would. A named pipe could wait for a
    // writer forever, and opening an iCloud placeholder can start a download.
    let meta = path.metadata()?;
    if !meta.is_file() {
        return Err(io::Error::other("expected a regular file"));
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::macos::fs::MetadataExt;
        check_flags(meta.st_flags())?;
    }
    fs::read_to_string(path)
}

#[cfg(any(target_os = "macos", test))]
fn check_flags(flags: u32) -> io::Result<()> {
    // Darwin <sys/stat.h>, a read-only synthetic flag.
    const SF_DATALESS: u32 = 0x4000_0000;
    if flags & SF_DATALESS != 0 {
        return Err(io::Error::other(
            "dataless file, download it to check locally",
        ));
    }
    Ok(())
}

fn cfg_dir(yaml: &str) -> Option<String> {
    yaml.lines().find_map(|l| {
        l.trim()
            .strip_prefix("cfg_dir:")
            .map(|v| v.trim().trim_matches('"').trim_matches('\'').to_string())
    })
}

fn alive(pid: u32) -> bool {
    Command::new("kill")
        .args(["-0", &pid.to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stalled_check_expires_without_joining_or_losing_another_result() {
        let (release, held) = mpsc::channel();
        let (started, ready) = mpsc::channel();
        let slow = Check::spawn(Path::new("slow"), Duration::from_millis(100), move |_| {
            started.send(()).unwrap();
            let _ = held.recv_timeout(Duration::from_secs(5));
            vec!["late result".into()]
        });
        ready.recv_timeout(Duration::from_secs(3)).unwrap();
        let other = Check::spawn(Path::new("other"), Duration::from_secs(3), |_| {
            vec!["other finding".into()]
        });
        let result = slow.finish();
        assert_eq!(other.finish(), ["other finding"]);
        release.send(()).expect("slow probe must still be waiting");
        assert_eq!(result, ["unknown: local Beads check timed out for slow"]);
    }

    #[test]
    fn darwin_dataless_flag_is_checked_even_with_other_flags_set() {
        assert!(check_flags(0).is_ok());
        assert!(check_flags(0x0000_8020).is_ok());
        let err = check_flags(0x4000_8020).unwrap_err();
        assert!(err.to_string().contains("dataless"));
    }

    #[test]
    fn missing_files_are_normal_but_an_unreadable_pid_is_unknown() {
        let t = tempfile::tempdir().unwrap();
        assert!(check(t.path()).is_empty());
        fs::create_dir(t.path().join("dolt-server.pid")).unwrap();
        let out = check(t.path());
        assert_eq!(out.len(), 1, "{out:?}");
        assert!(
            out[0].starts_with("unknown") && out[0].contains("dolt-server.pid"),
            "{out:?}"
        );
    }

    #[test]
    fn flags_a_copied_config_and_a_dead_pid() {
        let t = tempfile::tempdir().unwrap();
        let b = t.path().join(".beads");
        fs::create_dir_all(b.join("dolt/.doltcfg")).unwrap();
        fs::write(
            b.join("dolt-server-config.yaml"),
            format!(
                "listener:\n  port: 1\ncfg_dir: {}\n",
                b.join("dolt/.doltcfg").display()
            ),
        )
        .unwrap();
        fs::write(b.join("dolt-server.pid"), std::process::id().to_string()).unwrap();
        assert!(check(&b).is_empty(), "{:?}", check(&b));

        fs::write(
            b.join("dolt-server-config.yaml"),
            "cfg_dir: /Users/other/src/x/.beads/dolt/.doltcfg\n",
        )
        .unwrap();
        // A pid far above any real one.
        fs::write(b.join("dolt-server.pid"), "4000000000").unwrap();
        let f = check(&b);
        assert_eq!(f.len(), 2, "{f:?}");
        assert!(f[0].starts_with("foreign server config"));
        assert!(f[1].starts_with("stale server pid"));
    }
}
