//! Internal services panel protocol. Both link clicks and the panel check
//! the projection for display, then start validates it again on this host.
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::fs::{self, DirBuilder, OpenOptions};
use std::io;
use std::net::{Ipv4Addr, TcpListener};
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::time::Duration;
use vega_herdr::{hosts::forwarding, state};

type Result<T> = std::io::Result<T>;
type Hosts = BTreeSet<String>;

pub(super) fn main(args: &[String]) -> ExitCode {
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    let hosts = || forwarding::load(forwarding::path().as_deref(), &state::inbox_only_hosts());
    match dispatch(
        &args,
        hosts,
        &vega_herdr::local_host().to_ascii_lowercase(),
        Path::new("/tmp"),
        &mut ssh,
    ) {
        Ok(value) => {
            println!("{value}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            println!("{}", json!({"error":e.to_string()}));
            ExitCode::FAILURE
        }
    }
}

fn approved(target: &str, allowed: &Hosts) -> bool {
    let name = if let Some((user, host)) = target.split_once('@') {
        if user.is_empty()
            || user.starts_with('-')
            || !user
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b'_'))
        {
            return false;
        }
        host
    } else {
        target
    };
    if allowed.contains(name) {
        return true;
    }
    let mut parts = name.split('.');
    let (Some(host), Some(net), Some(ts), Some(tld), None) = (
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
    ) else {
        return false;
    };
    allowed.contains(host)
        && !net.is_empty()
        && net.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        && ts.eq_ignore_ascii_case("ts")
        && tld.eq_ignore_ascii_case("net")
}

fn folder(tmp: &Path, owner: &str) -> Result<PathBuf> {
    if owner.is_empty()
        || owner.len() > 70
        || !owner
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
    {
        return Err(io::Error::other("Invalid panel owner"));
    }
    // SAFETY: geteuid has no input or failure mode.
    let uid = unsafe { libc::geteuid() };
    let root = tmp.join(format!("vega-services-{uid}"));
    let folder = root.join(owner);
    for p in [&root, &folder] {
        match DirBuilder::new().mode(0o700).create(p) {
            Ok(()) => (),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
            Err(e) => return Err(e),
        }
        let m = p.symlink_metadata()?;
        if !m.is_dir() || m.uid() != uid || m.mode() & 0o077 != 0 {
            return Err(io::Error::other("Unsafe services directory"));
        }
    }
    Ok(folder)
}

// Success or the master's diagnostic. Bound every control operation.
type Ssh<'a> = dyn FnMut(&Path, &[String]) -> Result<Option<String>> + 'a;
fn ssh(path: &Path, args: &[String]) -> Result<Option<String>> {
    let output = vega_herdr::output_within(
        Command::new("ssh").arg("-S").arg(path).args(args),
        Duration::from_secs(12),
    )?
    .ok_or_else(|| io::Error::other("SSH timed out"))?;
    Ok((!output.status.success())
        .then(|| String::from_utf8_lossy(&output.stderr).trim().to_owned()))
}
fn control(path: &Path, action: &str, run: &mut Ssh<'_>) -> Result<Option<String>> {
    run(path, &["-O".into(), action.into(), "ignored".into()])
}
fn end(path: &Path, run: &mut Ssh<'_>) -> Result<()> {
    if path.try_exists()? {
        if let Some(msg) = control(path, "exit", run)? {
            if path.try_exists()? {
                if control(path, "check", run)?.is_none() {
                    return Err(io::Error::other(format!("Could not stop forward: {msg}")));
                }
                if path.try_exists()? {
                    fs::remove_file(path)?;
                }
            }
        }
    }
    Ok(())
}

fn dispatch(
    args: &[&str],
    hosts: impl FnOnce() -> Hosts,
    local: &str,
    tmp: &Path,
    run: &mut Ssh<'_>,
) -> Result<Value> {
    if args == ["hosts"] {
        return Ok(json!({"private":hosts()}));
    }
    let [action, owner, rest @ ..] = args else {
        return Err(io::Error::other("Missing forward action or owner"));
    };
    let dir = folder(tmp, owner)?;
    let closed = dir.join("closed");
    if *action == "close" {
        fs::write(&closed, [])?;
    }
    let lock = OpenOptions::new()
        .append(true)
        .create(true)
        .open(dir.join("lock"))?;
    lock.lock()?;
    if *action == "close" {
        let mut errors = Vec::new();
        for entry in fs::read_dir(&dir)? {
            let path = entry?.path();
            if path
                .file_name()
                .unwrap_or_default()
                .as_encoded_bytes()
                .starts_with(b"s")
            {
                if let Err(e) = end(&path, run) {
                    errors.push(e.to_string())
                }
            }
        }
        if !errors.is_empty() {
            return Err(io::Error::other(errors.join(", ")));
        }
        return Ok(json!({}));
    }
    let Some((id, rest)) = rest
        .split_first()
        .filter(|(id, _)| !id.is_empty() && id.bytes().all(|c| c.is_ascii_digit()))
    else {
        return Err(io::Error::other("Invalid forward key"));
    };
    let path = dir.join(format!("s{id}"));
    match (*action, rest) {
        ("status", []) => {
            let alive = path.try_exists()? && control(&path, "check", run)?.is_none();
            Ok(json!({"alive": alive}))
        }
        ("stop", []) => {
            end(&path, run)?;
            Ok(json!({}))
        }
        ("start", [machine, target, host, port, other @ ..]) => {
            if closed.try_exists()? {
                return Err(io::Error::other("Panel closed"));
            }
            // The estate may have changed since the panel was opened, or
            // while this request waited for a prior SSH operation.
            let allowed = hosts();
            if !allowed.contains(local)
                || !allowed.contains(*machine)
                || !approved(target, &allowed)
            {
                return Err(io::Error::other(
                    "Forwarding requires a private app host, machine and SSH target",
                ));
            }
            if !matches!(*host, "127.0.0.1" | "::1") {
                return Err(io::Error::other("Invalid loopback destination"));
            }
            let extra = match other {
                [] => &[][..],
                ["same", ports @ ..] => ports,
                _ => return Err(io::Error::other("Invalid forwarding mode")),
            };
            let mut ports = Vec::new();
            for p in std::iter::once(port).chain(extra) {
                let Some(n) = p
                    .parse::<u16>()
                    .ok()
                    .filter(|n| *n > 0 && !ports.contains(n))
                else {
                    return Err(io::Error::other("Invalid forwarding ports"));
                };
                ports.push(n);
            }
            start(&path, target, host, &ports, !other.is_empty(), run)
        }
        _ => Err(io::Error::other("Invalid forward operation")),
    }
}

fn start(
    path: &Path,
    target: &str,
    host: &str,
    ports: &[u16],
    same: bool,
    run: &mut Ssh<'_>,
) -> Result<Value> {
    if same {
        // Hold the entire bundle together until the last port passes.
        let mut probes = Vec::new();
        for p in ports {
            probes.push(TcpListener::bind((Ipv4Addr::LOCALHOST, *p)).map_err(|_| {
                io::Error::other(format!(
                    "Local port 127.0.0.1:{p} unavailable; stop its owner before forwarding"
                ))
            })?);
        }
    }
    let far = if host == "::1" { "[::1]" } else { host };
    for attempt in 1..=5 {
        let local = if same {
            ports[0]
        } else {
            TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?
                .local_addr()?
                .port()
        };
        let mut args = vec!["-fNT".into(), "-M".into()];
        for setting in [
            "ControlPersist=no",
            "BatchMode=yes",
            "StrictHostKeyChecking=yes",
            "ConnectTimeout=5",
            "ExitOnForwardFailure=yes",
            "ServerAliveInterval=15",
            "ServerAliveCountMax=2",
        ] {
            args.extend(["-o".into(), setting.into()]);
        }
        for p in ports {
            let bind = if same { *p } else { local };
            args.extend(["-L".into(), format!("127.0.0.1:{bind}:{far}:{p}")]);
        }
        args.extend(["--".into(), target.into()]);
        let Some(error) = run(path, &args)? else {
            if path.with_file_name("closed").try_exists()? {
                end(path, run)?;
                return Err(io::Error::other("Panel closed"));
            }
            return Ok(json!({"local":local}));
        };
        if !error.contains("Address already in use") || attempt == 5 {
            return Err(io::Error::other(format!("SSH forwarding failed: {error}")));
        }
        if same {
            end(path, run)?;
            return Err(io::Error::other(format!(
                "Local port conflict in bundle {ports:?}: {error}"
            )));
        }
    }
    unreachable!()
}
#[cfg(test)]
mod tests {
    use super::*;
    fn hosts() -> Hosts {
        Hosts::from(["triton".into(), "proteus".into()])
    }
    fn port() -> TcpListener {
        TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap()
    }

    #[test]
    fn new_registry_member_and_ssh_name_both_require_approval() {
        let d = tempfile::tempdir().unwrap();
        let approved_hosts = hosts();
        let no_ssh = |_: &Path, _: &[String]| panic!("unexpected SSH");
        let listed = dispatch(&["hosts"], hosts, "proteus", d.path(), &mut { no_ssh }).unwrap();
        assert_eq!(listed["private"], json!(["proteus", "triton"]));
        for h in ["triton", "name@triton", "name@triton.tailnet.ts.net"] {
            assert!(approved(h, &approved_hosts));
        }
        for h in [
            "puck",
            "ganymede",
            "127.0.0.1",
            "triton.example.org",
            "evil.triton.tail.ts.net",
            "name@puck.tailnet.ts.net",
            "-invalid@triton",
            "us er@triton",
            "@triton",
        ] {
            assert!(!approved(h, &approved_hosts), "{h}");
        }
        for (local, machine, target) in [
            ("puck", "triton", "triton"),
            ("proteus", "puck", "triton"),
            ("proteus", "triton", "puck"),
            ("proteus", "triton", "unknown"),
        ] {
            let args = ["start", "test", "1", machine, target, "127.0.0.1", "8080"];
            let err = dispatch(&args, hosts, local, d.path(), &mut { no_ssh }).unwrap_err();
            assert!(err.to_string().contains("private"));
        }
    }

    #[test]
    fn revoked_after_display_cannot_start_but_can_stop() {
        let d = tempfile::tempdir().unwrap();
        let file = d.path().join("hosts.json");
        forwarding::publish(&file, hosts(), &[]).unwrap();
        let load = || forwarding::load(Some(&file), &[]);
        let mut no_ssh = |_: &Path, _: &[String]| panic!("unexpected SSH");
        let listed = dispatch(&["hosts"], load, "proteus", d.path(), &mut no_ssh).unwrap();
        assert_eq!(listed["private"], json!(["proteus", "triton"]));
        forwarding::publish(&file, ["proteus".into()], &[]).unwrap();
        let args = [
            "start",
            "test",
            "1",
            "triton",
            "triton",
            "127.0.0.1",
            "8080",
        ];
        let err = dispatch(&args, load, "proteus", d.path(), &mut no_ssh).unwrap_err();
        assert!(err.to_string().contains("private"));
        dispatch(
            &["stop", "test", "1"],
            load,
            "proteus",
            d.path(),
            &mut no_ssh,
        )
        .unwrap();
    }
    #[test]
    fn retry_ephemeral_collision_and_manage_the_same_control_socket() {
        let tmp = tempfile::tempdir().unwrap();
        let mut calls = Vec::new();
        let mut run = |path: &Path, args: &[String]| {
            calls.push(args.to_vec());
            if calls.len() == 1 {
                return Ok(Some("Address already in use".into()));
            }
            if args[0] == "-O" {
                assert!(path.exists());
                if args[1] == "exit" {
                    fs::remove_file(path)?;
                }
            } else {
                fs::write(path, [])?;
            }
            Ok(None)
        };
        let mut invoke = |args: &[&str]| dispatch(args, hosts, "proteus", tmp.path(), &mut run);
        let local = invoke(&[
            "start",
            "test",
            "1",
            "triton",
            "mhild@triton.tailnet.ts.net",
            "::1",
            "1234",
        ])
        .unwrap()["local"]
            .as_u64()
            .unwrap();
        assert_eq!(invoke(&["status", "test", "1"]).unwrap()["alive"], true);
        invoke(&["stop", "test", "1"]).unwrap();
        assert_eq!(invoke(&["status", "test", "1"]).unwrap()["alive"], false);
        invoke(&["close", "test"]).unwrap();
        assert!(invoke(&[
            "start",
            "test",
            "1",
            "triton",
            "triton",
            "127.0.0.1",
            "8080"
        ])
        .is_err());
        assert_eq!(calls.len(), 4);
        for value in [
            "StrictHostKeyChecking=yes",
            "BatchMode=yes",
            "ExitOnForwardFailure=yes",
        ] {
            assert!(calls[1].iter().any(|a| a == value));
        }
        assert!(calls[1].contains(&format!("127.0.0.1:{local}:[::1]:1234")));
    }

    #[test]
    fn holds_bundle_ports_together_and_never_retries_a_fixed_port() {
        let tmp = tempfile::tempdir().unwrap();
        let (p, q) = (port(), port());
        let a = p.local_addr().unwrap().port().to_string();
        let b = q.local_addr().unwrap().port().to_string();
        drop(p);
        let args = [
            "start",
            "panel",
            "4",
            "triton",
            "triton",
            "127.0.0.1",
            &a,
            "same",
            &b,
        ];
        let blocked = dispatch(&args, hosts, "proteus", tmp.path(), &mut |_, _| {
            panic!("one port busy")
        })
        .unwrap_err();
        assert!(blocked.to_string().contains(&format!(":{b} unavailable")));
        drop(q);
        let mut calls = 0;
        let error = dispatch(&args, hosts, "proteus", tmp.path(), &mut |_, args| {
            for n in [&a, &b] {
                assert!(args.contains(&format!("127.0.0.1:{n}:127.0.0.1:{n}")))
            }
            calls += 1;
            Ok(Some("Address already in use".into()))
        })
        .unwrap_err();
        assert!(error.to_string().contains("Local port conflict"));
        assert_eq!(calls, 1);
    }

    #[test]
    fn closing_during_start_stops_the_master_and_unsafe_directories_are_rejected() {
        let tmp = tempfile::tempdir().unwrap();
        let mut stopped = false;
        let args = [
            "start",
            "panel",
            "4",
            "triton",
            "triton",
            "127.0.0.1",
            "8080",
        ];
        let error = dispatch(&args, hosts, "proteus", tmp.path(), &mut |path, args| {
            if args[0] == "-O" {
                assert_eq!(args[1], "exit");
                stopped = true;
                fs::remove_file(path)?;
            } else {
                fs::write(path, [])?;
                fs::write(path.with_file_name("closed"), [])?;
            }
            Ok(None)
        })
        .unwrap_err();
        assert!(error.to_string().contains("Panel closed"));
        assert!(stopped);
        assert!(folder(tmp.path(), "../x").is_err());
        let dir = folder(tmp.path(), "panel").unwrap();
        std::os::unix::fs::symlink(&dir, dir.with_file_name("other")).unwrap();
        assert!(folder(tmp.path(), "other").is_err());
    }
}
