//! Read-only inventory of state a Git clone cannot carry.
use std::path::Path;
use std::process::Command;
use vega_herdr::Failure;

const HELP: &str = include_str!("../help/audit.md");

fn git(repo: &Path, args: &[&str]) -> Result<String, Failure> {
    let out = Command::new("git")
        .arg("--no-optional-locks")
        .arg("-C")
        .arg(repo)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .map_err(|_| failure())?;
    if !out.status.success() {
        return Err(failure());
    }
    String::from_utf8(out.stdout).map_err(|_| failure())
}
fn failure() -> Failure {
    Failure::new(
        "audit_failed",
        "cannot read local Git metadata",
        "check checkout access; vega uac audit --help",
    )
}
fn table(out: &mut String, name: &str, columns: &str, rows: Vec<Vec<String>>) {
    out.push_str(&format!("{name}[{}]{{{columns}}}:\n", rows.len()));
    for row in rows {
        out.push_str(&format!(
            "  {}\n",
            row.iter()
                .map(|s| serde_json::to_string(s).expect("string serializes"))
                .collect::<Vec<_>>()
                .join(",")
        ));
    }
}

pub fn run(args: &[String]) -> Result<(), Failure> {
    if args.iter().any(|a| a == "--help" || a == "-h") {
        print!("{HELP}");
        return Ok(());
    }
    let repo = match args {
        [] => Path::new("."),
        [flag, path] if flag == "--repo" && !path.starts_with('-') => Path::new(path),
        _ => {
            return Err(Failure::new(
                "usage",
                "valid flags: --repo PATH, --help",
                "vega uac audit [--repo PATH]",
            ))
        }
    };
    print!("{}", inventory(repo)?);
    Ok(())
}

fn inventory(repo: &Path) -> Result<String, Failure> {
    let mut out = String::from("scope: local refs only; no fetch; Beads is recorded vegad state\n");
    let main = ["refs/remotes/origin/main", "refs/heads/main"]
        .into_iter()
        .find(|r| git(repo, &["rev-parse", "--verify", r]).is_ok());
    let mut branches = Vec::new();
    for line in git(
        repo,
        &[
            "for-each-ref",
            "--format=%(refname)%09%(upstream)",
            "refs/heads/",
        ],
    )?
    .lines()
    {
        let (branch, upstream) = line.split_once('\t').ok_or_else(failure)?;
        let ahead = if upstream.is_empty() {
            "unknown".into()
        } else {
            git(
                repo,
                &["rev-list", "--count", &format!("{upstream}..{branch}")],
            )
            .map(|s| s.trim().to_owned())
            .unwrap_or("unknown".into())
        };
        if upstream.is_empty() || ahead != "0" {
            let patches = main.and_then(|m| git(repo, &["cherry", m, branch]).ok());
            let (unique, equivalent) = patches
                .map(|s| {
                    (
                        s.lines().filter(|l| l.starts_with('+')).count().to_string(),
                        s.lines().filter(|l| l.starts_with('-')).count().to_string(),
                    )
                })
                .unwrap_or(("unknown".into(), "unknown".into()));
            branches.push(vec![
                branch.trim_start_matches("refs/heads/").into(),
                if upstream.is_empty() {
                    "none".into()
                } else {
                    upstream.into()
                },
                ahead,
                unique,
                equivalent,
            ]);
        }
    }
    table(
        &mut out,
        "branches",
        "branch,upstream,ahead,patches_unique_main,patches_equivalent_main",
        branches,
    );
    table(
        &mut out,
        "stashes",
        "ref",
        git(repo, &["stash", "list", "--format=%gd"])?
            .lines()
            .map(|s| vec![s.into()])
            .collect(),
    );
    let mut worktrees = Vec::new();
    let mut changed = Vec::new();
    let mut untracked = Vec::new();
    let mut ignored = Vec::new();
    for record in git(repo, &["worktree", "list", "--porcelain", "-z"])?
        .split("\0\0")
        .filter(|s| !s.is_empty())
    {
        let fields: Vec<_> = record.split('\0').collect();
        let Some(path) = fields[0].strip_prefix("worktree ") else {
            continue;
        };
        let bare = fields.contains(&"bare");
        let branch = fields
            .iter()
            .find_map(|f| f.strip_prefix("branch "))
            .unwrap_or(if bare { "bare" } else { "detached" });
        let mut state = if bare { "bare" } else { "clean" };
        if !bare {
            match git(
                Path::new(path),
                &["status", "--porcelain=v1", "-z", "--untracked-files=all"],
            ) {
                Ok(status) => {
                    if !status.is_empty() {
                        state = "dirty";
                    }
                    let mut entries = status.split('\0').filter(|s| !s.is_empty());
                    while let Some(entry) = entries.next() {
                        if entry.len() < 3 {
                            return Err(failure());
                        }
                        let code = &entry[..2];
                        let row = vec![path.into(), code.into(), entry[3..].into()];
                        if code == "??" {
                            untracked.push(row);
                        } else {
                            changed.push(row);
                        }
                        if code.contains('R') || code.contains('C') {
                            if let Some(source) = entries.next() {
                                changed.push(vec![path.into(), "source".into(), source.into()]);
                            }
                        }
                    }
                    for file in git(
                        Path::new(path),
                        &[
                            "ls-files",
                            "--others",
                            "--ignored",
                            "--exclude-standard",
                            "-z",
                        ],
                    )?
                    .split('\0')
                    .filter(|s| !s.is_empty())
                    {
                        ignored.push(vec![path.into(), file.into()]);
                    }
                }
                Err(_) => state = "unavailable",
            }
        }
        worktrees.push(vec![
            path.into(),
            branch.into(),
            state.into(),
            fields.iter().any(|f| f.starts_with("locked")).to_string(),
            fields.iter().any(|f| f.starts_with("prunable")).to_string(),
        ]);
    }
    table(
        &mut out,
        "worktrees",
        "path,branch,state,locked,prunable",
        worktrees,
    );
    table(&mut out, "uncommitted", "worktree,status,path", changed);
    table(&mut out, "untracked", "worktree,status,path", untracked);
    table(&mut out, "ignored", "worktree,path", ignored);
    let common = git(
        repo,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )?;
    let common = Path::new(common.trim())
        .canonicalize()
        .map_err(|_| failure())?;
    let beads = vega_bd_sync::store::projects()
        .into_iter()
        .filter(|p| p.common == common)
        .map(|p| {
            let s = vega_bd_sync::store::state(&p.key, &p.common);
            vec![
                p.key.clone(),
                s.ahead.map(|n| n.to_string()).unwrap_or("unknown".into()),
                s.synced.to_string(),
                s.label(&p).into(),
            ]
        })
        .collect();
    table(
        &mut out,
        "beads",
        "project,ahead,last_sync_unix,state",
        beads,
    );
    out.push_str("help: Beads rows are cached; no rows means unregistered, not zero unpushed beads. Review unavailable worktrees and unknown counts before moving.\n");
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn setup() -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        g(d.path(), &["init", "-b", "main"]);
        g(
            d.path(),
            &[
                "-c",
                "user.name=test",
                "-c",
                "user.email=test@example.com",
                "commit",
                "--allow-empty",
                "-m",
                "initial",
            ],
        );
        d
    }
    fn g(p: &Path, args: &[&str]) {
        git(p, args).unwrap();
    }
    fn commit(p: &Path) {
        g(p, &["add", "."]);
        g(
            p,
            &[
                "-c",
                "user.name=test",
                "-c",
                "user.email=test@example.com",
                "commit",
                "-m",
                "SECRET_MESSAGE",
            ],
        );
    }
    #[test]
    fn branches_include_missing_upstream_and_patch_equivalence() {
        let d = setup();
        g(d.path(), &["checkout", "-b", "topic"]);
        std::fs::write(d.path().join("file"), "SECRET_VALUE").unwrap();
        commit(d.path());
        let out = inventory(d.path()).unwrap().replace('"', "");
        assert!(out.contains("topic,none,unknown,1,0"));
        g(
            d.path(),
            &["update-ref", "refs/remotes/origin/main", "HEAD"],
        );
        g(d.path(), &["branch", "--set-upstream-to=main", "topic"]);
        let out = inventory(d.path()).unwrap().replace('"', "");
        assert!(out.contains("topic,refs/heads/main,1,0,0"));
        assert!(!out.contains("SECRET"));
    }
    #[test]
    fn patch_ids_detect_rebased_equivalent_commits() {
        let d = setup();
        g(d.path(), &["checkout", "-b", "topic"]);
        std::fs::write(d.path().join("file"), "same patch").unwrap();
        commit(d.path());
        let topic = git(d.path(), &["rev-parse", "HEAD"]).unwrap();
        g(d.path(), &["checkout", "main"]);
        std::fs::write(d.path().join("other"), "diverge").unwrap();
        commit(d.path());
        g(
            d.path(),
            &[
                "-c",
                "user.name=test",
                "-c",
                "user.email=test@example.com",
                "cherry-pick",
                topic.trim(),
            ],
        );
        let out = inventory(d.path()).unwrap().replace('"', "");
        assert!(out.contains("topic,none,unknown,0,1"));
    }

    #[test]
    fn stash_refs_without_messages() {
        let d = setup();
        std::fs::write(d.path().join("file"), "SECRET_VALUE").unwrap();
        g(d.path(), &["stash", "push", "-u", "-m", "SECRET_STASH"]);
        let out = inventory(d.path()).unwrap().replace('"', "");
        assert!(out.contains("stash@{0}"));
        assert!(!out.contains("SECRET"));
    }
    #[test]
    fn uncommitted_and_untracked_paths_only() {
        let d = setup();
        std::fs::write(d.path().join("tracked"), "before").unwrap();
        commit(d.path());
        std::fs::write(d.path().join("tracked"), "SECRET_VALUE").unwrap();
        std::fs::write(d.path().join("untracked"), "SECRET_VALUE").unwrap();
        let out = inventory(d.path()).unwrap().replace('"', "");
        assert!(out.contains("uncommitted[1]"));
        assert!(out.contains("untracked[1]"));
        assert!(out.contains(",tracked"));
        assert!(out.contains(",untracked"));
        assert!(!out.contains("SECRET"));
    }
    #[test]
    fn ignored_configs_names_only() {
        let d = setup();
        std::fs::write(d.path().join(".gitignore"), ".env\n.envrc\n.claude/\n").unwrap();
        std::fs::create_dir(d.path().join(".claude")).unwrap();
        for name in [".env", ".envrc", ".claude/settings.local.json"] {
            std::fs::write(d.path().join(name), "SECRET_VALUE").unwrap();
        }
        let out = inventory(d.path()).unwrap().replace('"', "");
        assert!(out.contains("ignored[3]"));
        assert!(out.contains(".claude/settings.local.json"));
        assert!(!out.contains("SECRET"));
    }
    #[test]
    fn linked_worktree_dirty_and_detached() {
        let d = setup();
        let linked = d.path().join("linked");
        g(
            d.path(),
            &["worktree", "add", "--detach", linked.to_str().unwrap()],
        );
        std::fs::write(linked.join("local"), "SECRET_VALUE").unwrap();
        let out = inventory(&linked).unwrap().replace('"', "");
        assert!(out.contains("worktrees[2]"));
        assert!(out.contains(",detached,dirty,false,false"));
        assert!(out.contains(",local"));
    }
    #[test]
    fn beads_cached_ahead_is_scoped_to_common_dir() {
        // Child process isolates the sync registry from parallel tests and real state.
        const CHILD: &str = "VEGA_AUDIT_BEADS_TEST";
        if std::env::var_os(CHILD).is_none() {
            let state = tempfile::tempdir().unwrap();
            let out = Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "audit::tests::beads_cached_ahead_is_scoped_to_common_dir",
                ])
                .env(CHILD, "1")
                .env("XDG_STATE_HOME", state.path())
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            return;
        }
        let d = setup();
        let p = vega_bd_sync::store::Project {
            key: "example/project".into(),
            common: d.path().join(".git").canonicalize().unwrap(),
            dir: d.path().into(),
            database: "db".into(),
            remote: "SECRET_REMOTE".into(),
            bd: "bd".into(),
            data: d.path().join(".beads/dolt"),
            since: 0,
            resumed: 0,
        };
        assert!(vega_bd_sync::store::save_project(&p));
        assert!(vega_bd_sync::store::save_state(
            &p.key,
            &p.common,
            &vega_bd_sync::store::State {
                ahead: Some(3),
                synced: 123,
                error: Some("SECRET_ERROR".into()),
                ..Default::default()
            }
        ));
        let out = inventory(d.path()).unwrap().replace('"', "");
        assert!(out.contains("example/project,3,123,error"));
        assert!(!out.contains("SECRET"));
        assert!(inventory(setup().path()).unwrap().contains("beads[0]"));
    }
}
