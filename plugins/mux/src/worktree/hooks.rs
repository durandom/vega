//! Worktrunk normally detaches post-start and leaves the outcome out of
//! switch's JSON. When there is setup to wait for, ask wt to run each
//! configured phase once. It still owns templates, approvals and ordering
//! inside each phase. A reused worktree never runs creation hooks.
use super::{approval, git, strip_ansi, SETUP_TIMEOUT};
use serde_json::Value;
use std::io::{Read, Seek, SeekFrom};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};
use vega_herdr::{cell, collapse_home, output_within, Failure};

pub(super) struct Setup {
    pre_start: bool,
    post_switch: bool,
    base: Option<String>,
}

fn checkout(repo: &str, branch: &str) -> Option<String> {
    git(
        repo,
        &[
            "for-each-ref",
            "--format=%(worktreepath)",
            &format!("refs/heads/{branch}"),
        ],
    )
    .filter(|s| !s.is_empty())
}

fn wt(repo: &str, phase: &str, base: Option<&str>) -> Command {
    let mut cmd = Command::new("wt");
    cmd.args(["-C", repo, "hook", phase]);
    if let Some(b) = base {
        cmd.arg(format!("--base={b}"));
        if let Some(path) = checkout(repo, b) {
            cmd.arg(format!("--base_worktree_path={path}"));
        }
    }
    cmd
}

fn hook_error(phase: &str, path: &str) -> Failure {
    Failure::new(
        "wt_failed",
        format!("worktrunk {phase} failed in {}", cell(path)),
        &format!("check `wt hook {phase} --help` and hook approvals in that checkout"),
    )
}

fn blocking(cmd: &mut Command, phase: &str, path: &str) -> Result<Output, Failure> {
    let out = output_within(cmd, SETUP_TIMEOUT)
        .ok()
        .flatten()
        .ok_or_else(|| hook_error(phase, path))?;
    if out.status.success() {
        return Ok(out);
    }
    let stderr = strip_ansi(&String::from_utf8_lossy(&out.stderr));
    if stderr.contains("needs approval") {
        return Err(approval(path));
    }
    Err(hook_error(phase, path))
}

pub(super) fn before(
    repo: &str,
    branch: &str,
    exists: bool,
    base: Option<&str>,
) -> Result<Option<Setup>, Failure> {
    if exists && checkout(repo, branch).is_some() {
        return Ok(None);
    }
    let out = blocking(wt(repo, "show", None).arg("--format=json"), "show", repo)?;
    let hooks: Vec<Value> =
        serde_json::from_slice(&out.stdout).map_err(|_| hook_error("show", repo))?;
    let has = |kind: &str| hooks.iter().any(|h| h["type"] == kind);
    if !has("post-start") {
        return Ok(None);
    }
    // Preserve switch's refusal before creating a worktree. Every manual
    // hook command checks its own project approvals again on the target.
    if hooks.iter().any(|h| {
        matches!(
            h["type"].as_str(),
            Some("pre-switch" | "post-switch" | "pre-start" | "post-start")
        ) && h["needs_approval"] == true
    }) {
        return Err(approval(repo));
    }
    let base = if exists {
        git(repo, &["branch", "--show-current"]).filter(|s| !s.is_empty())
    } else {
        base.map(String::from)
    };
    if has("pre-switch") {
        blocking(
            wt(repo, "pre-switch", base.as_deref()).arg(format!("--branch={branch}")),
            "pre-switch",
            repo,
        )?;
    }
    Ok(Some(Setup {
        pre_start: has("pre-start"),
        post_switch: has("post-switch"),
        base,
    }))
}

impl Setup {
    pub(super) fn after(&self, path: &str, result: &Value) -> Result<Option<String>, Failure> {
        let created = result["action"] == "created";
        let base = result["base_branch"]
            .as_str()
            .filter(|s| !s.is_empty())
            .or(self.base.as_deref());
        if created {
            check_mise(path)?;
            if self.pre_start {
                blocking(&mut wt(path, "pre-start", base), "pre-start", path)?;
            }
        }
        // post-switch keeps its normal background semantics.
        if self.post_switch {
            blocking(&mut wt(path, "post-switch", base), "post-switch", path)?;
        }
        if !created {
            return Ok(None);
        }
        post_start(
            wt(path, "post-start", base).arg("--foreground"),
            path,
            SETUP_TIMEOUT,
        )
    }
}

fn post_start(cmd: &mut Command, path: &str, timeout: Duration) -> Result<Option<String>, Failure> {
    // Long-running hooks can start services. Stop waiting at the deadline,
    // leaving setup running, just as a regular wt switch would. A private
    // file avoids a blocked pipe if mux exits first.
    let fail = |_| hook_error("post-start", path);
    let mut log = tempfile::tempfile().map_err(fail)?;
    let mut child = cmd
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(log.try_clone().map_err(fail)?)
        .spawn()
        .map_err(fail)?;
    let start = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().map_err(fail)? {
            break status;
        }
        if start.elapsed() >= timeout {
            std::thread::spawn(move || child.wait());
            return Ok(Some(format!(
                "warning: post-start timed out after {}s, setup may still be running",
                timeout.as_secs()
            )));
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    // Diagnostics are at the end of the stream, after dependency install logs.
    let end = log.metadata().map_err(fail)?.len();
    log.seek(SeekFrom::Start(end.saturating_sub(256 * 1024)))
        .map_err(fail)?;
    let mut bytes = Vec::new();
    log.take(256 * 1024).read_to_end(&mut bytes).map_err(fail)?;
    let stderr = strip_ansi(&String::from_utf8_lossy(&bytes));
    if !status.success() && stderr.contains("needs approval") {
        return Err(approval(path));
    }
    // wt 0.83 reports individual failures on stderr even when the phase
    // exits zero. Forward names only. Hook output can include credentials.
    let failed: Vec<_> = stderr
        .lines()
        .filter_map(|s| s.trim().strip_prefix("✗ post-start "))
        .filter_map(|s| s.split_once(" failed").map(|(name, _)| cell(name)))
        .collect();
    if !failed.is_empty() {
        return Ok(Some(format!(
            "warning: post-start failed: {}",
            failed.join(", ")
        )));
    }
    if !status.success() {
        return Err(hook_error("post-start", path));
    }
    Ok(None)
}

// Normal mise reports a directory grant (including inherited worktree
// trust). In paranoid mode each file has to be trusted individually.
fn trusted(status: &str, path: &Path) -> bool {
    let full = path.to_string_lossy();
    let short = collapse_home(&full);
    status.lines().any(|line| {
        line.strip_suffix(": trusted")
            .is_some_and(|p| p == full || p == short)
    })
}

/// Check the target after checkout, before setup. A grant can cover the
/// whole directory, so never issue one on behalf of the user.
fn check_mise(path: &str) -> Result<(), Failure> {
    let untrusted = || {
        Failure::new(
            "mise_untrusted",
            format!("cannot confirm mise trust in {} before worktree setup", cell(path)),
            "review that checkout with `mise trust --show`, approve if appropriate, then run its wt start hooks before retrying",
        )
    };
    let dir = Path::new(path).canonicalize().map_err(|_| untrusted())?;
    let configs: Vec<_> = ["mise.toml", ".mise.toml", ".config/mise/config.toml"]
        .into_iter()
        .map(|name| dir.join(name))
        .filter(|file| file.is_file())
        .collect();
    if configs.is_empty() {
        return Ok(());
    }
    let out = output_within(
        Command::new("mise")
            .current_dir(&dir)
            .args(["trust", "--show"])
            .env("NO_COLOR", "1"),
        Duration::from_secs(5),
    )
    .ok()
    .flatten()
    .filter(|out| out.status.success())
    .ok_or_else(untrusted)?;
    let status = String::from_utf8_lossy(&out.stdout);
    if trusted(&status, &dir) || configs.iter().all(|file| trusted(&status, file)) {
        return Ok(());
    }
    Err(untrusted())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slow_post_start_has_a_bound() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("complete");
        let warning = post_start(
            Command::new("sh")
                .current_dir(dir.path())
                .args(["-c", "sleep 0.4; touch complete"]),
            ".",
            Duration::from_millis(100),
        )
        .unwrap()
        .unwrap();
        assert!(warning.contains("post-start timed out"), "{warning}");
        let start = Instant::now();
        while !marker.is_file() {
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "timeout killed the hook"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}
