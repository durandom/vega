//! Reopen from durable spawn identity; supervision itself remains ephemeral.
use super::*;
use vega_herdr::state::{save_spawn, spawn_records, SpawnRecord};

/// Store an absolute cwd without changing the path passed to a fresh spawn.
pub fn recorded_cwd(cwd: &str) -> String {
    let path = Path::new(cwd);
    if path.is_absolute() || machine().is_some() {
        cwd.into()
    } else {
        env::current_dir()
            .unwrap_or_default()
            .join(path)
            .display()
            .to_string()
    }
}

pub fn save(record: &SpawnRecord) -> Result<(), Failure> {
    save_spawn(record).map_err(|e| {
        Failure::new(
            "state_write",
            format!("cannot save spawn {}: {e}", record.pane),
            "check the vega state directory permissions and disk space",
        )
    })
}

pub fn save_best_effort(record: &SpawnRecord) -> bool {
    match save(record) {
        Ok(()) => true,
        Err(f) => {
            eprintln!("vega mux: {}; {}", f.message, f.hint);
            false
        }
    }
}

pub fn capture(record: &mut SpawnRecord) {
    // A record of the removed herdr TUI backend is stale: nothing to capture.
    if record.backend != "hc" {
        return;
    }
    if let Some(saved) =
        vega_herdr::state::spawn_of_on(machine(), &record.pane, &record.name, &record.kind)
    {
        record.session = saved.session;
    }
    // pi exports no session id: its session file names it.
    if record.session.is_none() && machine().is_none() {
        record.session = vega_herdr::resume::session_of(record);
    }
}

pub fn snapshot(agent: &Value) {
    let pane = str_of(agent, "pane_id");
    if let Some(mut r) = spawn_records()
        .into_iter()
        .find(|r| r.pane == pane && r.name == agent_name(agent) && r.kind == str_of(agent, "agent"))
    {
        capture(&mut r);
        r.parent = parent_of(pane, &r.name);
        r.mode = mode_of(machine(), pane, &r.name).as_str().into();
        r.task = saved_task(pane);
        save_best_effort(&r);
    }
}

use vega_herdr::resume::resume_args;

fn find(target: &str, records: Vec<SpawnRecord>) -> Result<SpawnRecord, Failure> {
    // An exact pane takes precedence over a name; names may have been reused.
    if let Some(r) = records.iter().find(|r| r.pane == target) {
        return Ok(r.clone());
    }
    let mut matches = records.into_iter().filter(|r| r.name == target);
    let r = matches.next().ok_or_else(|| {
        Failure::new(
            "spawn_not_found",
            format!("no spawn record for {target}"),
            "older spawns have no durable record; resume the harness session on its host, then run `vega uac adopt hc:<host>/<pane>` from the current UAC (see `vega mux reopen --help`)",
        )
    })?;
    if matches.next().is_some() {
        return Err(Failure::new(
            "ambiguous_name",
            format!("several spawn records name {target}"),
            "use the original pane id with `vega mux reopen <pane>`",
        ));
    }
    Ok(r)
}

/// `vega mux reopen <target>...`: each in turn; the first failure stops.
pub fn run_all(targets: &[String]) -> Result<(), Failure> {
    for t in targets {
        run(t)?;
    }
    Ok(())
}

pub fn run(target: &str) -> Result<(), Failure> {
    if machine().is_some() {
        return Err(Failure::new(
            "unsupported",
            "reopen needs local session files and cwd",
            "run `vega mux reopen` on the spawning machine",
        ));
    }
    let r = find(target, spawn_records())?;
    if !vega_herdr::mux::current()?.caps().shell_recovery {
        return Err(Failure::new("mux_unsupported", "shell recovery unavailable for this spawn", "use vega mux spawn with a new name and the harness resume arguments"));
    }
    // A record of the removed herdr TUI backend is stale: never reopened.
    if r.backend != "hc" {
        return Err(Failure::new(
            "spawn_not_found",
            format!("the spawn record for {target} is from the removed herdr TUI backend"),
            "resume the harness session on its host, then run `vega uac adopt hc:<host>/<pane>` from the current UAC (see `vega mux reopen --help`)",
        ));
    }
    // A kept terminal whose agent was lost (reboot) shows a shell: resume in place.
    if let Some((r, session)) = vega_herdr::resume::lost(&r.pane) {
        vega_herdr::resume::resume_in_place(&r, &session)?;
        println!(
            "resumed: {} ({}, session {session}) in place\nhelp: vega mux show {}",
            r.pane, r.kind, r.pane
        );
        return Ok(());
    }
    let mut extra = r.extra.clone();
    extra.extend(resume_args(&r.kind, r.session.as_deref())?);
    if !Path::new(&r.cwd).is_dir() {
        return Err(Failure::new(
            "cwd_gone",
            format!("recorded cwd {} no longer exists", cell(&r.cwd)),
            "restore the directory or worktree before reopening",
        ));
    }
    crate::hc_spawn::reopen(&r, &extra)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn recorded_cwd_is_absolute_without_resolving_symlinks() {
        assert_eq!(recorded_cwd("/tmp/symlink"), "/tmp/symlink");
        assert_eq!(
            recorded_cwd("relative"),
            env::current_dir()
                .unwrap()
                .join("relative")
                .display()
                .to_string()
        );
    }

    #[test]
    fn resume_cli_syntax_and_errors() {
        assert_eq!(
            resume_args("codex", Some("uuid")).unwrap(),
            ["resume", "uuid"]
        );
        assert_eq!(
            resume_args("claude", Some("uuid")).unwrap(),
            ["--resume", "uuid"]
        );
        assert_eq!(
            resume_args("agy", Some("uuid")).unwrap_err().code,
            "unsupported_kind"
        );
        assert_eq!(resume_args("codex", None).unwrap_err().code, "no_session");
        assert_eq!(
            resume_args("claude", Some("")).unwrap_err().code,
            "no_session"
        );
    }
    #[test]
    fn reopen_parser_rejects_unknown_flags() {
        assert!(Cli::try_parse_from(["vega-mux", "reopen", "fix"]).is_ok());
        assert!(Cli::try_parse_from(["vega-mux", "reopen", "fix", "--resume"]).is_err());
        assert!(Cli::try_parse_from(["vega-mux", "reopen"]).is_err());
    }
}
