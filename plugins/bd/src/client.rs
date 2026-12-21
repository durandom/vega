//! Only this process decrypts the host credential. Callers pass plain bd argv.
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Output, Stdio};
use std::time::Duration;
use vega_bd_sync::{
    central::{Config, Database, IDENTITY_SQL},
    store, Project,
};
use vega_herdr::Failure;
use vega_secrets::{Secret, Store};

fn unavailable() -> Failure {
    Failure::new(
        "central_unavailable",
        "Central bd is unavailable",
        "check this host's client, tailnet and service before retrying",
    )
}

pub(super) fn credential() -> Result<Secret, Failure> {
    let denied = || {
        Failure::new(
            "central_credential",
            "No approved Beads credential on this host",
            "ask the UAC to verify this host's Beads-only grant",
        )
    };
    let store = Store::from_env().map_err(|_| denied())?;
    if store.host == "unknown" || !vega_bd_sync::bd::valid_database(&store.host) {
        return Err(denied());
    }
    // Admin recipients can decrypt for rotation. Require an explicit host
    // grant as well, including on build hosts.
    let name = format!("beads-sql-{}", store.host);
    let entry = store
        .manifest()
        .map_err(|_| denied())?
        .entry(&name)
        .ok_or_else(denied)?;
    if !entry.hosts.contains(&store.host) {
        return Err(denied());
    }
    store.get(&name, "vega-bd").map_err(|_| denied())
}

/// Resolve -C once, before looking up the registration. Do not allow bd to
/// change directory again or select another workspace after credential lookup.
fn invocation(args: &[String]) -> Result<(PathBuf, Vec<&str>), Failure> {
    let invalid = || {
        Failure::new(
            "usage",
            "Central bd requires one checkout and a project command",
            "vega bd run -- -C <checkout> ready (manage attachments with vega bd)",
        )
    };
    let mut it = args.iter().map(String::as_str);
    let mut dir = None;
    let mut out = Vec::new();
    let mut verb = None;
    while let Some(arg) = it.next() {
        if arg == "--" {
            out.push(arg);
            out.extend(it);
            break;
        }
        let (flag, value) = arg
            .split_once('=')
            .map_or((arg, None), |(k, v)| (k, Some(v)));
        match flag {
            "--global" | "--database" | "--db" | "--server" | "--external" | "--shared-server"
            | "--proxied-server" | "--mem-profile" | "--cpu-profile" => return Err(invalid()),
            "-C" | "--directory" => {
                let path = value
                    .or_else(|| it.next())
                    .filter(|s| !s.is_empty())
                    .ok_or_else(invalid)?;
                if dir.replace(path).is_some() {
                    return Err(invalid());
                }
                continue;
            }
            _ if flag.starts_with("--server-")
                || (flag.starts_with('-') && !flag.starts_with("--") && flag.contains('C')) =>
            {
                return Err(invalid())
            }
            "--actor" | "--dolt-auto-commit" if value.is_none() => {
                out.push(arg);
                out.push(
                    it.next()
                        .filter(|s| !s.starts_with('-'))
                        .ok_or_else(invalid)?,
                );
                continue;
            }
            _ if !arg.starts_with('-') && verb.is_none() => verb = Some(arg),
            _ => {}
        }
        out.push(arg);
    }
    if matches!(
        verb,
        None | Some("init" | "bootstrap" | "dolt" | "migrate" | "serve")
    ) {
        return Err(invalid());
    }
    Ok((
        std::env::current_dir()
            .map_err(|_| invalid())?
            .join(dir.unwrap_or(".")),
        out,
    ))
}

fn binary(config: &Config) -> Command {
    let mut cmd = Command::new(&config.bd);
    // A mistakenly pinned Vega shim must stop before it calls us again.
    cmd.env("VEGA_BD_SHIM_ACTIVE", "1");
    for (name, _) in std::env::vars_os() {
        let k = name.to_string_lossy();
        if (k.starts_with("BEADS_") || k.starts_with("BD_") || k.starts_with("DOLT_"))
            && !matches!(&*k, "BEADS_ACTOR" | "BD_JSON_ENVELOPE")
            || matches!(&*k, "SSL_CERT_FILE" | "SSL_CERT_DIR")
        {
            cmd.env_remove(name);
        }
    }
    cmd
}

fn command(config: &Config, p: &Project, cwd: &Path) -> Command {
    let mut cmd = binary(config);
    cmd.current_dir(cwd)
        .env(
            "BEADS_DIR",
            p.beads_dir().expect("verified client directory"),
        )
        .env("BEADS_DOLT_SERVER_HOST", &config.host)
        .env("BEADS_DOLT_SERVER_PORT", config.port.to_string())
        .env("BEADS_DOLT_SERVER_USER", &config.user)
        .env(
            "BEADS_DOLT_SERVER_TLS",
            if config.tls() { "1" } else { "0" },
        )
        .env("BEADS_DOLT_POOL_READ_TIMEOUT", "3s")
        .env("BEADS_DOLT_POOL_WRITE_TIMEOUT", "3s");
    cmd
}

fn connection_error(output: &Output) -> bool {
    if output.status.success() {
        return false;
    }
    let text = String::from_utf8_lossy(&output.stderr).to_ascii_lowercase();
    [
        "dial tcp",
        "connection refused",
        "connection reset",
        "invalid connection",
        "server unreachable",
        "i/o timeout",
        "access denied for user",
        "error 1045",
        "tls:",
        "x509:",
        "does not support tls",
        "broken pipe",
        "no such host",
    ]
    .iter()
    .any(|message| text.contains(message))
}

// Label-free counters, one sample per attempted project command. Never
// persist argv, diagnostics, project names or connection settings.
fn record(dir: &Path, failed: bool) -> io::Result<()> {
    use std::fs;
    fs::create_dir_all(dir)?;
    let guard = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join("client.lock"))?;
    vega_herdr::platform::lock(&guard)?;
    let path = dir.join("client.prom");
    let (attempts, failures) = match fs::read_to_string(&path) {
        Ok(text) => {
            let mut values = text
                .lines()
                .filter_map(|s| s.split_once(' ')?.1.parse::<u64>().ok());
            (
                values.next().unwrap_or_default(),
                values.next().unwrap_or_default(),
            )
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => (0, 0),
        Err(e) => return Err(e),
    };
    let tmp = dir.join("client.prom.tmp");
    fs::write(
        &tmp,
        format!(
            "vega_bd_client_attempts_total {}\nvega_bd_client_connection_failures_total {}\n",
            attempts.saturating_add(1),
            failures.saturating_add(u64::from(failed))
        ),
    )?;
    vega_herdr::platform::replace(tmp, path)
}

fn redact(bytes: &mut Vec<u8>, secret: &Secret) {
    let needle = secret.expose().as_bytes();
    if let Some(at) = bytes.windows(needle.len()).position(|w| w == needle) {
        bytes.truncate(at);
        bytes.extend_from_slice(b"[redacted]\n");
    }
}

fn invoke(
    mut cmd: Command,
    secret: Secret,
    metrics: &Path,
    limit: Duration,
    stdin: Stdio,
) -> Result<Output, Failure> {
    if secret.expose().is_empty() {
        return Err(unavailable());
    }
    cmd.env("BEADS_DOLT_PASSWORD", secret.expose());
    let result =
        vega_herdr::output_with_stdin_within(&mut cmd, limit, stdin).map_err(|_| unavailable())?;
    if record(metrics, result.as_ref().is_none_or(connection_error)).is_err() {
        eprintln!("vega bd: could not record client counters");
    }
    let mut output = result.ok_or_else(unavailable)?;
    for bytes in [&mut output.stdout, &mut output.stderr] {
        redact(bytes, &secret);
    }
    Ok(output)
}

/// Query the server, not the database name copied into client metadata.
pub(super) fn probe(
    config: &Config,
    p: &Project,
    db: &Database,
    secret: Secret,
    limit: Duration,
) -> Result<(), Failure> {
    let mut cmd = command(config, p, p.beads_dir().ok_or_else(unavailable)?);
    cmd.env_remove("BD_JSON_ENVELOPE")
        .args(["sql", "--readonly", "--json", IDENTITY_SQL]);
    let out = invoke(
        cmd,
        secret,
        &store::dir().ok_or_else(unavailable)?,
        limit,
        Stdio::null(),
    )?;
    let mismatch = || {
        Failure::new(
            "central_identity",
            "Server identity differs from this host's assignment",
            "stop and check the database, project ID and prefix with the UAC",
        )
    };
    if !out.status.success() {
        return Err(
            if String::from_utf8_lossy(&out.stderr).contains("PROJECT IDENTITY MISMATCH") {
                mismatch()
            } else {
                unavailable()
            },
        );
    }
    let rows: Vec<serde_json::Value> =
        serde_json::from_slice(&out.stdout).map_err(|_| unavailable())?;
    if !matches!(rows.as_slice(), [row] if row["db"] == db.database
        && row["project_id"] == db.project_id && row["prefix"] == db.prefix)
    {
        return Err(mismatch());
    }
    Ok(())
}

pub fn run(args: &[String], require_central: bool) -> Result<ExitCode, Failure> {
    if !require_central && vega_herdr::service_config::central_bd_path().is_none() {
        let mut bd = Command::new("bd");
        bd.args(args);
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            let _ = bd.exec();
            return Err(unavailable());
        }
        #[cfg(not(unix))]
        return bd
            .status()
            .map(|s| ExitCode::from(s.code().unwrap_or(1) as u8))
            .map_err(|_| unavailable());
    }
    let started = std::time::Instant::now();
    let config = Config::load()?;
    if matches!(args, [arg] if matches!(arg.as_str(), "--version" | "-V" | "--help" | "-h" | "version" | "help"))
    {
        return binary(&config)
            .args(args)
            .status()
            .map(|s| ExitCode::from(s.code().unwrap_or(1) as u8))
            .map_err(|_| unavailable());
    }
    let (cwd, args) = invocation(args)?;
    let project = config.attachment(&cwd)?;
    let mut cmd = command(&config, &project, &cwd);
    cmd.args(args);
    let secret = credential()?;
    // vegad bounds the wrapper at five seconds. Reap the separately
    // isolated bd process before that, including time spent on setup.
    let limit = if require_central && std::env::var_os("VEGA_BD_BACKGROUND_READ").is_some() {
        Duration::from_secs(3)
            .checked_sub(started.elapsed())
            .ok_or_else(unavailable)?
    } else {
        Duration::from_secs(30)
    };
    let output = invoke(
        cmd,
        secret,
        &store::dir().ok_or_else(unavailable)?,
        limit,
        Stdio::inherit(),
    )?;
    let _ = io::stdout().write_all(&output.stdout);
    let _ = io::stderr().write_all(&output.stderr);
    Ok(ExitCode::from(output.status.code().unwrap_or(1) as u8))
}

#[cfg(all(test, unix))]
#[path = "client_tests.rs"]
mod tests;
