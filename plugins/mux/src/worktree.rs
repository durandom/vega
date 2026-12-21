//! `vega mux spawn --worktree`: get a git worktree for a branch.
//!
//! Worktrunk (`wt`) owns the layout and the lifecycle hooks (bootstrap):
//! `wt switch` for the checkout and `wt hook` for synchronous setup.

mod hooks;

pub(super) const SETUP_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(90);

use std::process::{Command, Stdio};

use serde_json::Value;
use vega_herdr::{collapse_home, str_of, Failure};

/// hc needs only the worktree path; herdr-app owns its visual space.
pub fn hc_worktree(
    repo: &str,
    branch: &str,
    base: Option<&str>,
) -> Result<(String, String), Failure> {
    if !wt_installed() {
        return Err(Failure::new(
            "wt_not_found",
            "hc worktrees require worktrunk",
            "install worktrunk, or pass --cwd for an existing checkout",
        ));
    }
    wt_switch(repo, branch, base)
}

fn wt_installed() -> bool {
    Command::new("wt")
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// `wt switch` the branch into a worktree; hooks run as configured. An existing
/// branch (local or on a remote) is switched to, never created. Returns the
/// worktree path and how it came to be.
fn wt_switch(repo: &str, branch: &str, base: Option<&str>) -> Result<(String, String), Failure> {
    let exists = branch_exists(repo, branch);
    let setup = hooks::before(repo, branch, exists, base)?;
    let mut args = vec!["-C", repo, "switch"];
    if !exists {
        args.push("--create");
    }
    args.push(branch);
    if let (false, Some(b)) = (exists, base) {
        args.extend(["--base", b]);
    }
    if setup.is_some() {
        // Run these phases explicitly, once. Worktrunk honors its normal
        // approval rules on each invocation, with no background setup race.
        args.push("--no-hooks");
    }
    // Never `--yes`: approving a project's hook commands is the user's call.
    args.extend(["--no-cd", "--format=json"]);
    let out = Command::new("wt")
        .args(&args)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| Failure::new("wt_not_found", e.to_string(), "install worktrunk"))?;
    let stderr = strip_ansi(&String::from_utf8_lossy(&out.stderr));
    let json: Option<Value> = serde_json::from_slice(&out.stdout).ok();
    let path = json.as_ref().map(|v| str_of(v, "path")).unwrap_or("");
    if !out.status.success() || path.is_empty() || path == "-" {
        return Err(wt_failure(&stderr, repo));
    }
    if vega_herdr::builder::local(false)? {
        vega_herdr::builder::checkout(path)?;
    }
    let v = json.as_ref().unwrap();
    let mut how = match (str_of(v, "action"), exists, base) {
        ("created", false, _) => format!("created from {} via wt", str_of(v, "base_branch")),
        ("created", true, _) => "created for the existing branch via wt".into(),
        (_, _, Some(_)) => "reused via wt; --base ignored, the branch exists".into(),
        _ => "reused via wt".into(),
    };
    if let Some(setup) = setup {
        if let Some(warning) = setup.after(path, v)? {
            how.push_str(&format!(", {warning}"));
        }
    }
    Ok((path.to_string(), how))
}

fn approval(repo: &str) -> Failure {
    Failure::new(
        "approval_required",
        format!("worktrunk hooks need approval in {}", collapse_home(repo)),
        &format!("ask the user to approve them with `wt -C {} config approvals add`; vega never approves hooks", collapse_home(repo)),
    )
}

/// Translates a failed `wt switch`: its error lines go into the message, the
/// progress noise is dropped.
fn wt_failure(stderr: &str, repo: &str) -> Failure {
    if stderr.contains("needs approval") {
        return approval(repo);
    }
    let lines: Vec<&str> = stderr
        .lines()
        .map(str::trim)
        .filter(|l| {
            let git = l.starts_with("fatal:") || l.starts_with("error:");
            let hint = l.starts_with('↳') && !l.contains("Failed command");
            l.starts_with('✗') || git || hint
        })
        .collect();
    let message = if lines.is_empty() {
        stderr
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .collect::<Vec<_>>()
            .join(" / ")
    } else {
        lines.join(" / ")
    };
    Failure::new(
        "wt_failed",
        format!("wt switch failed: {message}"),
        "fix the cause above, or pick another --worktree branch",
    )
}

/// Local branch `b`, or `b` on any remote: `wt switch b` checks either out.
fn branch_exists(repo: &str, branch: &str) -> bool {
    git(
        repo,
        &[
            "for-each-ref",
            "--count=1",
            "--format=%(refname)",
            &format!("refs/heads/{branch}"),
            &format!("refs/remotes/*/{branch}"),
        ],
    )
    .is_some_and(|s| !s.is_empty())
}

/// `git -C <dir> <args>`, trimmed stdout on success.
fn git(dir: &str, args: &[&str]) -> Option<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .stderr(Stdio::null())
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// Drops ANSI CSI sequences (`ESC [ … letter`), e.g. wt's colors.
fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            if chars.next() == Some('[') {
                for c in chars.by_ref() {
                    if c.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wt_failure_keeps_error_lines_and_drops_noise() {
        let stderr = "\u{1b}[1m✗ Branch x already exists\u{1b}[0m\n↳ To switch, run: wt switch x\n";
        let f = wt_failure(&strip_ansi(stderr), "/r");
        assert_eq!(f.code, "wt_failed");
        assert_eq!(
            f.message,
            "wt switch failed: ✗ Branch x already exists / ↳ To switch, run: wt switch x"
        );
    }

    #[test]
    fn wt_failure_keeps_the_git_error() {
        let stderr = "✗ Failed to create worktree for a..b from base main\n  Preparing worktree (new branch 'a..b')\n  fatal: 'a..b' is not a valid branch name\n  hint: See 'git help check-ref-format'\n↳ Failed command, exit code 255:\n  git worktree add -b a..b -- /r.a..b main\n";
        assert_eq!(
            wt_failure(stderr, "/r").message,
            "wt switch failed: ✗ Failed to create worktree for a..b from base main / fatal: 'a..b' is not a valid branch name"
        );
    }

    #[test]
    fn wt_failure_maps_hook_approval() {
        let stderr = "▲ vega needs approval to execute 1 command:\n✗ Cannot prompt for approval in non-interactive environment\n";
        assert_eq!(wt_failure(stderr, "/r").code, "approval_required");
    }

    #[test]
    fn strip_ansi_removes_color_codes() {
        assert_eq!(strip_ansi("\u{1b}[31mred\u{1b}[0m ok"), "red ok");
    }
}
