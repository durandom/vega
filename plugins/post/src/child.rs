//! Child ownership for commands that can outlive a relay request.
use std::ops::{Deref, DerefMut};
use std::process::Child;

/// exec keeps children but removes their waiter threads. Snapshot them before
/// starting any new workers, then wait only on those PIDs (never steal a new
/// worker's exit status with waitpid(-1)). Also collects old relay zombies.
#[cfg(all(unix, not(feature = "client-only")))]
pub fn reap_inherited() -> std::io::Result<()> {
    let output = std::process::Command::new("ps")
        .args(["-ax", "-o", "pid=,ppid="])
        .output()?;
    if !output.status.success() {
        return Err(std::io::Error::other(
            "cannot list inherited relay children",
        ));
    }
    let parent = std::process::id();
    for line in String::from_utf8_lossy(&output.stdout).lines() {
        let mut fields = line.split_whitespace();
        let pid = fields.next().and_then(|p| p.parse::<libc::pid_t>().ok());
        let ppid = fields.next().and_then(|p| p.parse::<u32>().ok());
        if let Some(pid) = pid.filter(|p| *p > 0 && ppid == Some(parent)) {
            // SAFETY: positive PID from our direct children. Reap zombies now;
            // ps itself has already been waited by output(), so skip ECHILD.
            if unsafe { libc::waitpid(pid, std::ptr::null_mut(), libc::WNOHANG) } != 0 {
                continue;
            }
            std::thread::spawn(move || loop {
                // SAFETY: this PID was our child before workers started.
                let result = unsafe { libc::waitpid(pid, std::ptr::null_mut(), 0) };
                if result >= 0
                    || std::io::Error::last_os_error().raw_os_error() != Some(libc::EINTR)
                {
                    break;
                }
            });
        }
    }
    Ok(())
}

/// Keep normal Child operations, but always hand an unwaited child to a waiter.
/// Dropping a daemon starter must not kill the daemon or block the relay.
pub struct ReapOnDrop(Option<Child>);

impl ReapOnDrop {
    pub fn new(child: Child) -> Self {
        Self(Some(child))
    }
}

impl Deref for ReapOnDrop {
    type Target = Child;

    fn deref(&self) -> &Child {
        self.0.as_ref().expect("owned child")
    }
}

impl DerefMut for ReapOnDrop {
    fn deref_mut(&mut self) -> &mut Child {
        self.0.as_mut().expect("owned child")
    }
}

impl Drop for ReapOnDrop {
    fn drop(&mut self) {
        let Some(mut child) = self.0.take() else {
            return;
        };
        if matches!(child.try_wait(), Ok(Some(_))) {
            return;
        }
        std::thread::spawn(move || {
            let _ = child.wait();
        });
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::{
        process::Command,
        time::{Duration, Instant},
    };

    #[cfg(not(feature = "client-only"))]
    #[test]
    fn self_exec_reaps_inherited_live_and_exited_children() {
        use std::os::unix::process::CommandExt;
        const FIXTURE: &str = "VEGA_POST_EXEC_REAP_FIXTURE";
        let run = || {
            let mut command = Command::new(std::env::current_exe().unwrap());
            command.args([
                "--exact",
                "child::tests::self_exec_reaps_inherited_live_and_exited_children",
            ]);
            command
        };
        let Ok(value) = std::env::var(FIXTURE) else {
            assert!(run().env(FIXTURE, "spawn").status().unwrap().success());
            return;
        };
        if value == "spawn" {
            let mut pids = Vec::new();
            for delay in ["0", "0.2", "0", "0.2"] {
                // Deliberately leave Child handles behind, as an exec does to
                // the old image's waiters. The new image must collect them.
                #[allow(clippy::zombie_processes)]
                let child = Command::new("/bin/sleep")
                    .arg(delay)
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .spawn()
                    .unwrap();
                pids.push(child.id().to_string());
            }
            panic!("exec failed: {}", run().env(FIXTURE, pids.join(",")).exec());
        }
        reap_inherited().unwrap();
        let pids: Vec<i32> = value.split(',').map(|s| s.parse().unwrap()).collect();
        let until = Instant::now() + Duration::from_secs(5);
        loop {
            // SAFETY: signal zero checks existence, including zombie PIDs.
            if pids.iter().all(|pid| unsafe { libc::kill(*pid, 0) } == -1) {
                break;
            }
            assert!(Instant::now() < until, "inherited children were not reaped");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn repeated_request_cycles_reap_children_without_blocking() {
        const FIXTURE: &str = "VEGA_POST_REAP_FIXTURE";
        if std::env::var_os(FIXTURE).is_none() {
            assert!(Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "child::tests::repeated_request_cycles_reap_children_without_blocking"
                ])
                .env(FIXTURE, "1")
                .status()
                .unwrap()
                .success());
            return;
        }
        // Isolated fixture: no other tests can add children to this parent.
        let zombies = || {
            let out = Command::new("ps")
                .args(["-ax", "-o", "ppid,stat,comm"])
                .output()
                .unwrap();
            assert!(out.status.success());
            String::from_utf8_lossy(&out.stdout)
                .lines()
                .filter(|line| {
                    let mut fields = line.split_whitespace();
                    fields.next().and_then(|p| p.parse::<u32>().ok()) == Some(std::process::id())
                        && fields.next().is_some_and(|s| s.contains('Z'))
                })
                .count()
        };
        let before = zombies();
        let mut pids = Vec::new();
        for _ in 0..32 {
            let mut child = ReapOnDrop::new(
                Command::new("/bin/sh")
                    .args(["-c", "read line"])
                    .stdin(std::process::Stdio::piped())
                    .spawn()
                    .unwrap(),
            );
            let pid = child.id();
            let input = child.stdin.take();
            drop(child);
            // SAFETY: signal zero only checks this child's existence. It is
            // still waiting for EOF, proving that drop did not block or kill.
            assert_eq!(unsafe { libc::kill(pid as i32, 0) }, 0);
            drop(input);
            pids.push(pid);
        }
        let until = Instant::now() + Duration::from_secs(5);
        loop {
            // Zombies still exist to kill(pid, 0); only a reaped PID disappears.
            if pids
                .iter()
                .all(|pid| unsafe { libc::kill(*pid as i32, 0) } == -1)
            {
                break;
            }
            assert!(Instant::now() < until, "children were not reaped");
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(zombies(), before);
        for pid in pids {
            // SAFETY: WNOHANG never blocks; ECHILD proves our waiter reaped it.
            assert_eq!(
                unsafe { libc::waitpid(pid as i32, std::ptr::null_mut(), libc::WNOHANG) },
                -1
            );
            assert_eq!(
                std::io::Error::last_os_error().raw_os_error(),
                Some(libc::ECHILD)
            );
        }
    }
}
