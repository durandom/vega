//! The triton sentinel account. The kernel identity is independent of Post
//! settings. An SSH alias or a saved launch record alone proves nothing.
use crate::{mux, state, Failure};
use std::env;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path};
use std::time::Duration;

pub const HOST: &str = "triton";
pub const TARGET: &str = "triton-builder";
const HOME: &str = "/home/builder";
const SOURCE: &str = "/home/builder/src";
pub const UID: u32 = 1001;

pub fn denied() -> Failure {
    Failure::new(
        "builder_required",
        "triton requires the builder account, its own hc core and a builder checkout",
        "check the triton-builder SSH target, UID 1001, builder environment and /home/builder/src",
    )
}

fn native_host() -> Result<String, Failure> {
    let mut buf = [0u8; 256];
    // SAFETY: the buffer is writable for exactly the requested length.
    if unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) } != 0 {
        return Err(denied());
    }
    let end = buf
        .iter()
        .position(|&b| b == 0 || b == b'.')
        .ok_or_else(denied)?;
    Ok(String::from_utf8_lossy(&buf[..end]).to_ascii_lowercase())
}

/// Refuse a sudo-account launch even if its shell selects another Post host.
pub fn local(required: bool) -> Result<bool, Failure> {
    local_on(required, &native_host()?, &state::post_host())
}

fn local_on(required: bool, native: &str, post: &str) -> Result<bool, Failure> {
    let native = native == HOST;
    // Integration tests run the CLI as a separate process, so cfg(test)
    // alone misses them. Only debug builds recognize the fixture marker.
    // Never override a required builder check or the Post identity.
    #[cfg(debug_assertions)]
    let native = native
        && (required
            || post == HOST
            || env::var("VEGA_TEST_NATIVE_HOST").as_deref() != Ok("fixture"));
    if !native && !required && post != HOST {
        return Ok(false);
    }
    // SAFETY: these getters have no arguments or preconditions.
    let ids = unsafe {
        (
            libc::getuid(),
            libc::geteuid(),
            libc::getgid(),
            libc::getegid(),
        )
    };
    if !identity(native, ids, post)
        || mux::current()?.backend() != mux::Backend::Hc
        || env::var_os("HOME").as_deref() != Some(HOME.as_ref())
        || env::var_os("SSH_AUTH_SOCK").is_some()
        || env::var_os("SSH_AGENT_PID").is_some()
        || env::var_os("HC_SESSION").is_some_and(|s| !s.is_empty() && s != "default")
    {
        return Err(denied());
    }
    owned_dir(Path::new(HOME), UID)?;
    for key in [
        "XDG_CONFIG_HOME",
        "XDG_STATE_HOME",
        "XDG_CACHE_HOME",
        "XDG_DATA_HOME",
        "CODEX_HOME",
        "CARGO_HOME",
        "RUSTUP_HOME",
        "VEGA_NATS_NKEY",
    ] {
        if let Some(value) = env::var_os(key) {
            below(Path::new(&value), Path::new(HOME))?;
        }
    }
    Ok(true)
}

fn identity(native: bool, ids: (u32, u32, u32, u32), post: &str) -> bool {
    native && ids == (UID, UID, UID, UID) && post == HOST
}

fn below(path: &Path, root: &Path) -> Result<(), Failure> {
    if path == root
        || !path.starts_with(root)
        || path.components().any(|c| matches!(c, Component::ParentDir))
    {
        return Err(denied());
    }
    Ok(())
}

pub fn path(cwd: &str) -> Result<(), Failure> {
    below(Path::new(cwd), Path::new(SOURCE))
}

/// Run on the owner before trust changes or worktree hooks.
pub fn checkout(cwd: &str) -> Result<(), Failure> {
    path(cwd)?;
    owned_dir(Path::new(cwd), UID)
}

fn owned_dir(dir: &Path, uid: u32) -> Result<(), Failure> {
    let meta = dir.metadata().map_err(|_| denied())?;
    if !meta.is_dir() || meta.uid() != uid || dir.canonicalize().map_err(|_| denied())? != dir {
        return Err(denied());
    }
    Ok(())
}

fn triton(value: &str) -> bool {
    let host = value
        .trim()
        .rsplit('@')
        .next()
        .unwrap_or("")
        .trim_start_matches("ssh://");
    let name = host.split(['.', ':']).next().unwrap_or("");
    name.eq_ignore_ascii_case(HOST) || name.eq_ignore_ascii_case(TARGET)
}

/// Evidence retained by the coordinator, never taken from terminal labels.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Route {
    Local,
    Remote(String),
}

/// Reject aliases to either the old admin endpoint or the new builder.
pub fn route(label: &str, machines: &[mux::Machine]) -> Result<Option<Route>, Failure> {
    let mut matches = machines.iter().filter(|m| m.name == label);
    let row = matches.next();
    if matches.next().is_some() {
        return Err(denied());
    }
    if !triton(label) && !row.is_some_and(|m| triton(&m.target) || triton(&m.host)) {
        return Ok(None);
    }
    let row = row.ok_or_else(denied)?;
    if label != HOST
        || row.target != TARGET
        || row.via
        || !row
            .host
            .split('.')
            .next()
            .is_some_and(|h| h.eq_ignore_ascii_case(HOST))
        || row.default_core_id.is_none()
    {
        return Err(denied());
    }
    Ok(row.default_core_id.clone().map(Route::Remote))
}

/// Probe through the exact mux connection used for terminal.run. Never SSH
/// separately, expose stderr, or accept a partial result.
pub fn core(api: &dyn mux::Mux, machine: Option<&str>, start: bool) -> Result<(), Failure> {
    if api.backend() != mux::Backend::Hc {
        return Err(denied());
    }
    let run = |args: &[&str]| {
        let result = api
            .exec(
                machine,
                &mux::Exec {
                    argv: args.iter().map(|s| (*s).into()).collect(),
                    timeout: Duration::from_secs(8),
                    ..Default::default()
                },
            )
            .map_err(|_| denied())?;
        if result.code != Some(0) || result.signal.is_some() || result.truncated || result.timed_out
        {
            return Err(denied());
        }
        Ok(result.stdout)
    };
    if run(&["/usr/bin/id", "-u"])? != b"1001\n" {
        return Err(denied());
    }
    if start {
        run(&["vega-post", "relay", "start", "--require-builder"])?;
    }
    Ok(())
}

/// Resolve a launch again after preparation. A saved label can be rebound
/// while worktree hooks run. Never fall through to a different machine.
pub fn endpoint(api: &dyn mux::Mux, machine: Option<&str>) -> Result<Option<Route>, Failure> {
    let here = local(false)?;
    match machine {
        Some(_) if here => Err(denied()),
        Some(label) => route(label, &api.machines()?),
        None => Ok(here.then_some(Route::Local)),
    }
}

/// All hc launchers pass this point, including standalone programs and
/// reviewers which have no checked sentinel route.
pub(crate) fn before_run(api: &dyn mux::Mux, spec: &mux::Spawn) -> Result<(), Failure> {
    let machine = spec.machine.as_deref();
    if endpoint(api, machine)? != spec.builder_route {
        return Err(denied());
    }
    if spec.builder_route.is_some() {
        preflight(api, machine, spec.cwd.as_deref().ok_or_else(denied)?, false)?;
    }
    Ok(())
}

pub fn preflight(
    api: &dyn mux::Mux,
    machine: Option<&str>,
    cwd: &str,
    start: bool,
) -> Result<(), Failure> {
    if machine.is_some() {
        path(cwd)?;
    } else {
        checkout(cwd)?;
    }
    core(api, machine, start)
}

fn token(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with('-')
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

/// The first lane has only a Codex login. Accept model selection and resume,
/// never arbitrary config, alternate profiles, environment or cwd flags.
pub fn launch(kind: &str, user: &[String], args: &[String]) -> Result<(), Failure> {
    if kind != "codex"
        || user.iter().any(|e| {
            !matches!(
                e.as_str(),
                "VEGA_GATE_ROLE=reviewer" | "FORCE_COLOR=1" | "FORCE_COLOR=0"
            )
        })
    {
        return Err(denied());
    }
    let mut args = args.iter().map(String::as_str);
    while let Some(flag) = args.next() {
        let valid = match flag {
            "-m" | "--model" | "resume" => args.next().is_some_and(token),
            "-c" | "--config" => args.next().is_some_and(effort),
            _ => {
                flag.strip_prefix("--model=").is_some_and(token)
                    || flag.strip_prefix("--config=").is_some_and(effort)
            }
        };
        if !valid {
            return Err(denied());
        }
    }
    Ok(())
}

fn effort(value: &str) -> bool {
    value
        .strip_prefix("model_reasoning_effort=")
        .is_some_and(|s| token(s.trim_matches('"')))
}

/// A recovered shell replays the saved argv and environment without spawn.
pub fn recovery(r: &state::SpawnRecord, session: Option<&str>) -> Result<bool, Failure> {
    if r.backend == "hc" && r.pane.contains('/') {
        return Err(Failure::new(
            "remote_recovery",
            "cannot replay a remote launch locally",
            "run reopen on the owning host",
        ));
    }
    if !local(false)? {
        return Ok(false);
    }
    checkout(&r.cwd)?;
    validate_record(r, session)?;
    Ok(true)
}

fn validate_record(r: &state::SpawnRecord, session: Option<&str>) -> Result<(), Failure> {
    launch(&r.kind, &[], &r.extra)?;
    if session.is_some_and(|s| !token(s))
        || r.env.iter().any(|e| {
            !matches!(
                e.as_str(),
                "FORCE_COLOR=1" | "GIT_SSH_COMMAND=ssh -o BatchMode=yes"
            ) && !e.starts_with("BEADS_ACTOR=")
        })
    {
        return Err(denied());
    }
    let mut expected = vec![r.kind.clone()];
    expected.extend(
        crate::launch::default_args(&r.kind)
            .iter()
            .map(|s| s.to_string()),
    );
    expected.extend([
        "-c".into(),
        "shell_environment_policy.inherit=\"all\"".into(),
    ]);
    expected.extend_from_slice(&r.extra);
    if r.argv != expected {
        return Err(denied());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_triton_guard_in_debug_and_release() {
        // Isolate environment changes from parallel tests. Simulate the
        // kernel hostname even when this test runs on another machine.
        const PROBE: &str = "VEGA_GUARD_TEST_CASE";
        const MARKER: &str = "VEGA_TEST_NATIVE_HOST";
        if let Ok(case) = env::var(PROBE) {
            let result = local_on(false, HOST, "other");
            if cfg!(debug_assertions) && case == "fixture" {
                assert!(!result.unwrap());
            } else {
                assert_eq!(result.unwrap_err().code, "builder_required");
            }
            assert!(local_on(true, HOST, "other").is_err());
            assert!(local_on(false, "other", HOST).is_err());
            return;
        }
        for case in ["unset", "invalid", "fixture"] {
            let mut child = std::process::Command::new(env::current_exe().unwrap());
            child
                .args([
                    "--exact",
                    "builder::tests::native_triton_guard_in_debug_and_release",
                ])
                .env_clear()
                .env(PROBE, case);
            if case != "unset" {
                child.env(MARKER, case);
            }
            let out = child.output().unwrap();
            assert!(
                out.status.success() && String::from_utf8_lossy(&out.stdout).contains("1 passed"),
                "{case}: {out:?}"
            );
        }
    }

    #[test]
    fn triton_builder_requires_kernel_and_post_identity_and_owned_real_path() {
        let ids = (UID, UID, UID, UID);
        assert!(identity(true, ids, HOST));
        assert!(!identity(false, ids, HOST));
        assert!(!identity(true, ids, "other"));
        assert!(!identity(true, (UID, 0, UID, UID), HOST));
        assert!(!identity(true, (0, UID, UID, UID), HOST));
        assert!(!identity(true, (UID, UID, 0, UID), HOST));
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().canonicalize().unwrap();
        let uid = dir.metadata().unwrap().uid();
        owned_dir(&dir, uid).unwrap();
        assert!(owned_dir(&dir, uid.wrapping_add(1)).is_err());
        let alias = dir.join("alias");
        std::os::unix::fs::symlink(&dir, &alias).unwrap();
        assert!(owned_dir(&alias, uid).is_err());
    }

    #[test]
    fn triton_builder_recovery_checks_saved_argv_and_environment() {
        let mut r = state::SpawnRecord {
            kind: "codex".into(),
            extra: vec!["-m".into(), "chosen".into()],
            env: vec![
                "FORCE_COLOR=1".into(),
                "GIT_SSH_COMMAND=ssh -o BatchMode=yes".into(),
            ],
            ..Default::default()
        };
        r.argv = vec!["codex".into()];
        r.argv.extend(
            crate::launch::default_args("codex")
                .iter()
                .map(|s| s.to_string()),
        );
        r.argv.extend([
            "-c".into(),
            "shell_environment_policy.inherit=\"all\"".into(),
        ]);
        r.argv.extend_from_slice(&r.extra);
        validate_record(&r, Some("session-1")).unwrap();
        assert!(validate_record(&r, Some("--config")).is_err());
        r.env.push("HOME=/other".into());
        assert!(validate_record(&r, None).is_err());
        r.env.pop();
        r.argv.push("--cd=/other".into());
        assert!(validate_record(&r, None).is_err());
        r.argv.pop();
        r.extra.push("--profile=other".into());
        assert!(validate_record(&r, None).is_err());
    }
}
