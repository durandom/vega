//! Git owns stdout: credentials travel only over private, authenticated pipes.
use std::collections::BTreeMap;
use std::env;
use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use clap::Subcommand;
use jsonwebtoken::{encode, Algorithm, EncodingKey, Header};
use serde::Deserialize;
use serde_json::json;
use time::{format_description::well_known::Rfc3339, OffsetDateTime};
use vega_secrets::{Error, Secret, Store};

const LIMIT: u64 = 4096;
const REMOTE_COMMAND: &str = "vega secrets git-credential serve";
const API: &str = "https://api.github.com";
const HELP: &str = "ask the UAC to check sentinel Git credential wiring; see docs/design/sentinel-git-credentials.md";

#[derive(Subcommand)]
pub enum Operation {
    /// Return credentials for an exact HTTPS github.com owner/repo
    Get,
    /// Discard supplied credentials without storing them
    Store,
    /// Discard supplied credentials without storing them
    Erase,
    /// Admin-only SSH forced command; caller is bound by authorized_keys
    Serve {
        #[arg(long)]
        caller: String,
    },
}

fn failure(code: &'static str) -> Error {
    Error::new(code, "sentinel Git credential request failed", HELP)
}

fn now() -> Result<i64, Error> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|v| v.as_secs() as i64)
        .map_err(|_| failure("credential_clock"))
}

fn bounded(input: impl Read) -> Result<Secret, Error> {
    read_limited(input, LIMIT)
}

fn read_limited(mut input: impl Read, limit: u64) -> Result<Secret, Error> {
    let mut bytes = Vec::new();
    input
        .by_ref()
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| failure("credential_io"))?;
    if bytes.len() as u64 > limit {
        return Err(failure("credential_input_too_large"));
    }
    String::from_utf8(bytes)
        .map(Secret::new)
        .map_err(|_| failure("credential_protocol"))
}

/// Parse one frame only. Unknown fields are rejected on the minting boundary.
fn fields(input: &str) -> Result<BTreeMap<&str, &str>, Error> {
    parse_fields(input, false)
}

fn parse_fields(input: &str, git_metadata: bool) -> Result<BTreeMap<&str, &str>, Error> {
    if input.contains(['\r', '\0']) {
        return Err(failure("credential_protocol"));
    }
    let mut fields = BTreeMap::new();
    // Git may terminate with EOF instead of a blank line.
    let frame = input
        .strip_suffix("\n\n")
        .or_else(|| input.strip_suffix('\n'))
        .unwrap_or(input);
    for line in frame.split('\n') {
        let (key, value) = line
            .split_once('=')
            .ok_or_else(|| failure("credential_protocol"))?;
        // These repeatable Git hints do not change Basic token authentication.
        // Never forward them across the admin minting boundary.
        if git_metadata && matches!(key, "capability[]" | "wwwauth[]") {
            continue;
        }
        if key.is_empty() || fields.insert(key, value).is_some() {
            return Err(failure("credential_protocol"));
        }
    }
    Ok(fields)
}

fn repository(input: &str) -> Result<String, Error> {
    scoped_repository(fields(input)?)
}

fn git_repository(input: &str) -> Result<String, Error> {
    scoped_repository(parse_fields(input, true)?)
}

fn scoped_repository(fields: BTreeMap<&str, &str>) -> Result<String, Error> {
    if fields
        .keys()
        .any(|k| !matches!(*k, "protocol" | "host" | "path" | "username"))
        || fields.get("protocol") != Some(&"https")
        || fields.get("host") != Some(&"github.com")
        || fields
            .get("username")
            .is_some_and(|u| *u != "x-access-token")
    {
        return Err(failure("credential_scope"));
    }
    let path = fields
        .get("path")
        .ok_or_else(|| failure("credential_scope"))?;
    let path = path.strip_suffix(".git").unwrap_or(path);
    let parts: Vec<_> = path.split('/').collect();
    if parts.len() != 2
        || parts.iter().any(|part| {
            part.len() > 100
                || part.is_empty()
                || *part == "."
                || *part == ".."
                || !part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        })
    {
        return Err(failure("credential_scope"));
    }
    Ok(path.to_ascii_lowercase())
}

fn request(repo: &str) -> String {
    format!("protocol=https\nhost=github.com\npath={repo}\n\n")
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Policy {
    /// Repository names are canonical lowercase owner/repo, not wildcards.
    callers: BTreeMap<String, Vec<String>>,
    apps: BTreeMap<String, App>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct App {
    installation: u64,
    secret: String,
}

fn app_id(owner: &str) -> Result<u64, Error> {
    match owner {
        "durandom" => Ok(6284061),
        "b4mad-technologies" => Ok(6284085),
        _ => Err(failure("credential_owner")),
    }
}

impl Policy {
    fn authorize(&self, caller: &str, repo: &str) -> Result<(u64, &App), Error> {
        if !self
            .callers
            .get(caller)
            .is_some_and(|repos| repos.iter().any(|r| r == repo))
        {
            return Err(failure("credential_denied"));
        }
        let owner = repo
            .split_once('/')
            .ok_or_else(|| failure("credential_scope"))?
            .0;
        let id = app_id(owner)?;
        let app = self
            .apps
            .get(owner)
            .ok_or_else(|| failure("credential_config"))?;
        if app.installation == 0 || !vega_secrets::valid_name(&app.secret) {
            return Err(failure("credential_config"));
        }
        Ok((id, app))
    }
}

fn jwt(id: u64, pem: &Secret, now: i64) -> Result<Secret, Error> {
    let key = EncodingKey::from_rsa_pem(pem.expose().as_bytes())
        .map_err(|_| failure("credential_signing"))?;
    encode(
        &Header::new(Algorithm::RS256),
        &json!({"iss": id.to_string(), "iat": now - 60, "exp": now + 540}),
        &key,
    )
    .map(Secret::new)
    .map_err(|_| failure("credential_signing"))
}

fn valid_token(token: &str) -> bool {
    !token.is_empty()
        && token.len() <= 1024
        && token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn check_expiry(expiry: i64, now: i64) -> Result<(), Error> {
    if expiry <= now + 30 || expiry > now + 3600 + 120 {
        return Err(failure("credential_expiry"));
    }
    Ok(())
}

fn credential(token: &str, expiry: i64, now: i64) -> Result<Secret, Error> {
    check_expiry(expiry, now)?;
    if !valid_token(token) {
        return Err(failure("credential_response"));
    }
    Ok(Secret::new(format!(
        "username=x-access-token\npassword={token}\npassword_expiry_utc={expiry}\n\n"
    )))
}

fn validate_response(input: Secret) -> Result<Secret, Error> {
    let fields = fields(input.expose())?;
    if fields.len() != 3 || fields.get("username") != Some(&"x-access-token") {
        return Err(failure("credential_response"));
    }
    let token = fields
        .get("password")
        .ok_or_else(|| failure("credential_response"))?;
    let expiry = fields
        .get("password_expiry_utc")
        .and_then(|v| v.parse().ok())
        .ok_or_else(|| failure("credential_expiry"))?;
    credential(token, expiry, now()?)
}

fn mint(repo: &str, app: &App, jwt: &Secret, api: &str) -> Result<Secret, Error> {
    // `api` is a private test seam. Production supplies only the fixed GitHub URL.
    let agent = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(15))
        .redirects(0)
        .try_proxy_from_env(false)
        .https_only(api == API)
        .build();
    let response = agent
        .post(&format!(
            "{api}/app/installations/{}/access_tokens",
            app.installation
        ))
        .set("Authorization", &format!("Bearer {}", jwt.expose()))
        .set("Accept", "application/vnd.github+json")
        .set("X-GitHub-Api-Version", "2022-11-28")
        .set("User-Agent", "vega-sentinel-git-credential")
        .send_json(json!({
            "repositories": [repo.split_once('/').ok_or_else(|| failure("credential_scope"))?.1],
            "permissions": {"contents": "write"}
        }))
        .map_err(|_| failure("credential_api"))?;
    if response.status() != 201 {
        return Err(failure("credential_api"));
    }
    let body = read_limited(response.into_reader(), 128 * 1024)?;
    #[derive(Deserialize)]
    struct Token {
        token: String,
        expires_at: String,
    }
    let token: Token =
        serde_json::from_str(body.expose()).map_err(|_| failure("credential_response"))?;
    let value = Secret::new(token.token);
    let expiry = OffsetDateTime::parse(&token.expires_at, &Rfc3339)
        .map_err(|_| failure("credential_expiry"))?
        .unix_timestamp();
    credential(value.expose(), expiry, now()?)
}

fn serve(
    caller: &str,
    original: Option<&str>,
    input: &str,
    policy: &Policy,
    key: impl FnOnce(&str) -> Result<Secret, Error>,
    api: &str,
) -> Result<Secret, Error> {
    if original != Some(REMOTE_COMMAND) {
        return Err(failure("credential_forced_command"));
    }
    let repo = repository(input)?;
    let (id, app) = policy.authorize(caller, &repo)?;
    let pem = key(&app.secret).map_err(|_| failure("credential_key"))?;
    mint(&repo, app, &jwt(id, &pem, now()?)?, api)
}

/// Output is drained concurrently; no output is exposed before successful validation.
fn exchange(mut command: Command, input: &str, timeout: Duration) -> Result<(bool, Secret), Error> {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| failure("credential_transport"))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| failure("credential_transport"))?;
    let (sender, receiver) = mpsc::sync_channel(1);
    thread::spawn(move || {
        let _ = sender.send(bounded(stdout));
    });
    let write = child
        .stdin
        .take()
        .ok_or_else(|| failure("credential_transport"))?
        .write_all(input.as_bytes());
    let deadline = Instant::now() + timeout;
    let result = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Ok(status),
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(10)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break Err(failure("credential_transport_timeout"));
            }
        }
    };
    // ssh is a single direct subprocess, not a shell or a terminal transport.
    // On timeout drop the reader handle rather than waiting on an inherited pipe.
    let status = result?;
    if status.code() == Some(255) {
        return Ok((true, Secret::new(String::new())));
    }
    if !status.success() || write.is_err() {
        return Err(failure("credential_admin"));
    }
    let output = receiver
        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        .map_err(|_| failure("credential_transport_timeout"))??;
    Ok((false, validate_response(output)?))
}

fn ssh(host: &str) -> Command {
    let mut cmd = Command::new("ssh");
    cmd.args([
        "-T",
        "-o",
        "BatchMode=yes",
        "-o",
        "StrictHostKeyChecking=yes",
        "-o",
        "ConnectTimeout=5",
        "-o",
        "ServerAliveInterval=5",
        "-o",
        "ServerAliveCountMax=2",
        "-o",
        "ClearAllForwardings=yes",
        "-o",
        "ForwardAgent=no",
        "-o",
        "ControlPath=none",
        host,
        REMOTE_COMMAND,
    ]);
    cmd
}

pub fn run(op: Operation) -> Result<(), Error> {
    let original = env::var("SSH_ORIGINAL_COMMAND").ok();
    // Reject shell/alternate commands before waiting for stdin or loading policy.
    if matches!(op, Operation::Serve { .. }) && original.as_deref() != Some(REMOTE_COMMAND) {
        return Err(failure("credential_forced_command"));
    }
    let input = bounded(std::io::stdin().lock())?;
    if matches!(op, Operation::Store | Operation::Erase) {
        return Ok(());
    }
    let result = match op {
        Operation::Get => {
            let repo = git_repository(input.expose())?;
            // Validate owner before transport; authorization remains admin-owned.
            app_id(
                repo.split_once('/')
                    .ok_or_else(|| failure("credential_scope"))?
                    .0,
            )?;
            let request = request(&repo);
            let mut answer = None;
            for host in ["ganymede", "proteus"] {
                let (retry, output) = exchange(ssh(host), &request, Duration::from_secs(25))?;
                if !retry {
                    answer = Some(output);
                    break;
                }
            }
            answer.ok_or_else(|| failure("credential_transport"))?
        }
        Operation::Serve { caller } => {
            let store = Store::from_env().map_err(|_| failure("credential_config"))?;
            if !matches!(store.host.as_str(), "ganymede" | "proteus") {
                return Err(failure("credential_admin_host"));
            }
            let policy = std::fs::read(store.config.join("sentinel-git-credentials.json"))
                .map_err(|_| failure("credential_config"))?;
            let policy: Policy =
                serde_json::from_slice(&policy).map_err(|_| failure("credential_config"))?;
            serve(
                &caller,
                original.as_deref(),
                input.expose(),
                &policy,
                |name| store.get(name, "sentinel-git"),
                API,
            )?
        }
        Operation::Store | Operation::Erase => unreachable!(),
    };
    std::io::stdout()
        .lock()
        .write_all(result.expose().as_bytes())
        .map_err(|_| failure("credential_io"))
}

#[cfg(test)]
mod tests;
