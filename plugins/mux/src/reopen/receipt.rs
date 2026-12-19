//! Print local spawn receipts and restore only the original linked Git checkout.
use super::{spawn_records, SpawnRecord};
use std::collections::HashSet;
use std::path::Path;
use std::process::{Command, Output};
use std::time::Duration;
use vega_herdr::mux::{self, State};
use vega_herdr::state::SpawnCheckout;
use vega_herdr::{cell, machine, output_within, Failure};

fn git(cmd: &mut Command) -> Option<Output> {
    // Always use the selected checkout, even when called from a Git hook.
    for key in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_COMMON_DIR",
        "GIT_INDEX_FILE",
    ] {
        cmd.env_remove(key);
    }
    output_within(cmd, Duration::from_secs(30)).ok().flatten()
}

fn checkout(cwd: &str) -> Option<SpawnCheckout> {
    let out = git(Command::new("git").args([
        "-C",
        cwd,
        "rev-parse",
        "--path-format=absolute",
        "--show-toplevel",
        "--git-common-dir",
        "--git-dir",
        "--symbolic-full-name",
        "HEAD",
    ]))?;
    if !out.status.success() {
        return None;
    }
    let text = std::str::from_utf8(&out.stdout).ok()?;
    let fields = text.lines().collect::<Vec<_>>();
    let [root, common, git_dir, head] = fields.as_slice() else {
        return None;
    };
    if !Path::new(root).is_absolute() || !Path::new(common).is_absolute() {
        return None;
    }
    Some(SpawnCheckout {
        root: (*root).into(),
        common: (*common).into(),
        branch: head.strip_prefix("refs/heads/").map(str::to_string),
        linked: common != git_dir,
    })
}

fn local(r: &SpawnRecord) -> bool {
    r.backend == "hc" && machine().is_none() && vega_herdr::pane::is_hc_id(&r.pane)
}

pub(crate) fn snapshot(r: &mut SpawnRecord) {
    if local(r) {
        r.checkout = checkout(&r.cwd);
    }
}

const COLUMNS: &str = "pane,name,kind,parent,branch,worktree,cwd,session";

fn row(r: &SpawnRecord) -> String {
    let parent = r.parent.as_ref().map(|p| {
        if p.host.is_empty() {
            p.pane.clone()
        } else {
            format!("{}/{}", p.host, p.pane)
        }
    });
    let tree = r.checkout.as_ref();
    [
        r.pane.as_str(),
        &r.name,
        &r.kind,
        parent.as_deref().unwrap_or("-"),
        tree.and_then(|t| t.branch.as_deref()).unwrap_or("-"),
        tree.filter(|t| t.linked).map_or("-", |t| t.root.as_str()),
        &r.cwd,
        r.session.as_deref().unwrap_or("-"),
    ]
    .into_iter()
    .map(cell)
    .collect::<Vec<_>>()
    .join(",")
}

pub(crate) fn print(r: &SpawnRecord) {
    if !local(r) {
        return;
    }
    println!("receipt[1]{{{COLUMNS}}}:\n  {}", row(r));
    match vega_herdr::resume::invocation(&r.kind, r.session.as_deref()) {
        Ok(fallback) => {
            println!("reopen: vega mux reopen {}", r.pane);
            println!("fallback: {}", cell(&fallback));
        }
        Err(err) => println!("reopen: {}", cell(&err.message)),
    }
}

pub(crate) fn closed() -> Result<(), Failure> {
    let mux = mux::current()?;
    if machine().is_some() || !mux.caps().shell_recovery {
        return Err(Failure::new(
            "unsupported_scope",
            "closed spawn records are local to the hc host",
            "run `vega mux closed` on the agent's hc host",
        ));
    }
    let live: HashSet<_> = mux
        .list()?
        .into_iter()
        .filter(|t| t.state == State::Live)
        .map(|t| t.id.record_address())
        .collect();
    let mut records: Vec<_> = spawn_records()
        .into_iter()
        .filter(local)
        .filter(|r| !live.contains(&r.pane))
        .collect();
    records.sort_by(|a, b| (&a.name, &a.pane).cmp(&(&b.name, &b.pane)));
    println!("closed[{}]{{{COLUMNS}}}:", records.len());
    for r in &records {
        println!("  {}", row(r));
    }
    if records.is_empty() {
        println!("help: no closed local spawns recorded");
    } else {
        println!("help: vega mux reopen <pane> resumes a saved session");
    }
    Ok(())
}

/// Git reports a physical worktree root. The saved cwd may use a symlink
/// above it (notably /var on macOS). Resolve the deepest existing ancestor
/// and append any missing directories without following a dangling link.
fn under_saved_root(cwd: &Path, root: &Path) -> bool {
    if !cwd.is_absolute() {
        return false;
    }
    for dir in cwd.ancestors() {
        if matches!(dir.symlink_metadata(), Err(e) if e.kind() == std::io::ErrorKind::NotFound) {
            continue;
        }
        let Ok(rest) = cwd.strip_prefix(dir) else {
            return false;
        };
        return !rest
            .components()
            .any(|c| c == std::path::Component::ParentDir)
            && dir
                .canonicalize()
                .is_ok_and(|base| base.join(rest).starts_with(root));
    }
    false
}

/// Only called for a closed spawn after the session, name and pane checks.
/// No branch creation, checkout replacement, pruning or remote lookup.
pub(crate) fn ensure_cwd(r: &SpawnRecord) -> Result<(), Failure> {
    let cwd = Path::new(&r.cwd);
    let missing = || {
        Failure::new(
            "cwd_gone",
            format!("recorded cwd {} no longer exists", cell(&r.cwd)),
            "restore the directory or worktree before reopening",
        )
    };
    let Some(tree) = r.checkout.as_ref().filter(|t| t.linked && local(r)) else {
        return if cwd.is_dir() { Ok(()) } else { Err(missing()) };
    };
    let conflict = || {
        Failure::new(
            "worktree_mismatch",
            format!(
                "{} does not match the recorded Git worktree",
                cell(&tree.root)
            ),
            "check the path, repository and branch before retrying",
        )
    };
    let root = Path::new(&tree.root);
    if !matches!(root.symlink_metadata(), Err(e) if e.kind() == std::io::ErrorKind::NotFound) {
        if checkout(&tree.root).as_ref() != Some(tree) {
            return Err(conflict());
        }
    } else {
        let branch = tree.branch.as_deref().ok_or_else(missing)?;
        if !root.is_absolute()
            || !under_saved_root(cwd, root)
            || !Path::new(&tree.common).is_absolute()
        {
            return Err(conflict());
        }
        let repo = format!("--git-dir={}", tree.common);
        let reference = format!("refs/heads/{branch}");
        let failure = || {
            Failure::new(
                "worktree_restore_failed",
                format!("cannot restore {} at {}", cell(branch), cell(&tree.root)),
                "check the saved repository and its `git worktree list` before retrying",
            )
        };
        let check =
            git(Command::new("git").args([&repo, "show-ref", "--verify", "--quiet", &reference]))
                .ok_or_else(failure)?;
        if check.status.code() == Some(1) {
            return Err(Failure::new(
                "branch_gone",
                format!("local branch {} no longer exists", cell(branch)),
                "restore that local branch in the original repository, then retry `vega mux reopen`",
            ));
        }
        if !check.status.success()
            || !git(Command::new("git").args([
                &repo,
                "worktree",
                "add",
                "--no-guess-remote",
                "--",
                &tree.root,
                branch,
            ]))
            .is_some_and(|o| o.status.success())
        {
            return Err(failure());
        }
        if checkout(&tree.root).as_ref() != Some(tree) {
            return Err(conflict());
        }
        println!("restored: {} at {}", cell(branch), cell(&tree.root));
    }
    if !cwd.is_dir() {
        return Err(missing());
    }
    if cwd != root && checkout(&r.cwd).as_ref() != Some(tree) {
        return Err(conflict());
    }
    Ok(())
}
