//! Bounded health reads plus a non-storing broker loopback through vegad's API.
use serde::Serialize;
use serde_json::Value;
use std::{
    env, fs,
    path::PathBuf,
    process::{Command, ExitCode},
    sync::mpsc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

// Generous on purpose: the check runs after installs, when the host is often loaded.
const BUDGET: Duration = Duration::from_secs(5);
// Let subprocess runners finish their deadline cleanup before main exits.
const REPORT_BUDGET: Duration = Duration::from_secs(6);
const FRESH: Duration = Duration::from_secs(15);
type Probe<T> = Result<T, String>;

#[derive(Serialize)]
struct Check {
    name: &'static str,
    ok: bool,
    detail: String,
}
impl Check {
    fn new(name: &'static str, result: Probe<String>) -> Self {
        let ok = result.is_ok();
        Self {
            name,
            ok,
            detail: result.unwrap_or_else(|why| why),
        }
    }
}

#[derive(Serialize)]
struct Report {
    ok: bool,
    checks: Vec<Check>,
    omitted: Vec<String>,
    login_service: Value,
}

// Start independent reads together; a stuck file or helper cannot hold the check open.
fn spawn<T: Send + 'static>(
    f: impl FnOnce() -> Probe<T> + Send + 'static,
) -> mpsc::Receiver<Probe<T>> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(f());
    });
    rx
}
fn receive<T>(rx: mpsc::Receiver<Probe<T>>, deadline: Instant) -> Probe<T> {
    rx.recv_timeout(deadline.saturating_duration_since(Instant::now()))
        .map_err(|_| "probe timed out after 6 s".to_string())?
}

fn output(cmd: &mut Command) -> Probe<String> {
    let out = vega_herdr::output_within(cmd, BUDGET)
        .map_err(|_| "probe command unavailable".to_string())?
        .ok_or_else(|| "probe timed out after 5 s".to_string())?;
    if !out.status.success() {
        return Err("probe command failed".into());
    }
    String::from_utf8(out.stdout).map_err(|_| "probe returned invalid text".into())
}

fn status() -> Probe<Value> {
    let exe = env::current_exe().map_err(|_| "cannot locate vega-post".to_string())?;
    let text = output(Command::new(exe).args(["relay", "status", "--json"]))?;
    let value: Value =
        serde_json::from_str(&text).map_err(|_| "invalid relay status JSON".to_string())?;
    if !value["running"].is_boolean() {
        return Err("relay status has no running state".into());
    }
    Ok(value)
}

fn installed_version() -> Probe<String> {
    // Same location as scripts/install-cli.sh. Do not compare with this probe's build stamp:
    // a developer can run it from a worktree while the installed version is different.
    let exe = env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| "HOME is not set".to_string())?
        .join(".local/bin/vega-post");
    let text = output(Command::new(exe).arg("--version"))?;
    text.trim()
        .strip_prefix("vega-post ")
        .filter(|s| !s.is_empty())
        .map(String::from)
        .ok_or_else(|| "invalid installed version".into())
}

fn inventory_age() -> Probe<String> {
    let path = crate::service::state_dir()
        .map_err(|_| "no state directory".to_string())?
        .join("mux/inventory.rev");
    let text =
        fs::read_to_string(&path).map_err(|_| "inventory.rev missing or unreadable".to_string())?;
    let rev: Value =
        serde_json::from_str(&text).map_err(|_| "invalid inventory.rev JSON".to_string())?;
    if rev["rev"].as_str().is_none_or(|s| s.is_empty()) {
        return Err("inventory.rev has no revision".into());
    }
    let at = rev["at"]
        .as_u64()
        .ok_or_else(|| "inventory.rev has no heartbeat time".to_string())?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64;
    let age = now
        .checked_sub(at)
        .ok_or_else(|| "inventory heartbeat is in the future".to_string())?;
    if age >= FRESH.as_millis() as u64 {
        return Err(format!(
            "inventory heartbeat is {age} ms old (must be younger than 15000 ms)"
        ));
    }
    Ok(format!("heartbeat {age} ms old"))
}

fn delivery() -> Probe<String> {
    // New daemons record startup failure explicitly. Preserve capability
    // discovery for old daemons, but never omit a known missing endpoint.
    if let Some(api) = crate::service::api_state().filter(|s| s != "ready") {
        return Err(format!("delivery API {api}"));
    }
    let deadline = Instant::now() + BUDGET;
    let path = vega_api::endpoint().map_err(|_| "delivery API path unavailable".to_string())?;
    let mut client = match vega_api::Client::connect_until(&path, deadline) {
        Ok(client) => client,
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused
            ) =>
        {
            return Ok("not supported: vegad has no delivery probe endpoint".into());
        }
        Err(_) => return Err("delivery API unavailable or timed out after 5 s".into()),
    };
    let hello = client
        .call("hello", serde_json::json!({}))
        .map_err(|_| "delivery capability read failed or timed out after 5 s".to_string())?;
    if !hello["methods"]
        .as_array()
        .is_some_and(|methods| methods.iter().any(|m| m == "delivery.probe"))
    {
        return Ok("not supported: vegad does not advertise delivery.probe".into());
    }
    let result = client
        .call("delivery.probe", serde_json::json!({}))
        .map_err(|e| {
            if matches!(
                e.kind(),
                std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
            ) {
                "delivery probe timed out after 5 s".into()
            } else {
                format!("delivery probe failed ({e})")
            }
        })?;
    match (result["supported"].as_bool(), result["detail"].as_str()) {
        (Some(true), Some(detail)) => Ok(detail.into()),
        (Some(false), Some(detail)) if detail.starts_with("not ready: ") => Ok(detail.into()),
        (Some(false), Some(detail)) => Ok(format!(
            "not supported: {}",
            detail.strip_prefix("not supported: ").unwrap_or(detail)
        )),
        _ => Err("invalid delivery probe reply".into()),
    }
}

fn report() -> Report {
    let deadline = Instant::now() + REPORT_BUDGET;
    let status = spawn(status);
    let version = spawn(installed_version);
    let inventory = spawn(inventory_age);
    let delivery = spawn(delivery);
    let mux = spawn(|| {
        vega_herdr::mux::current()
            .and_then(|m| m.list_within(BUDGET).map(|ts| (m.backend(), ts.len())))
            .map(|(backend, count)| if backend == vega_herdr::mux::Backend::Hc {
                format!("terminal.list answered ({count} terminals)")
            } else {
                format!("{backend} server inventory answered ({count} terminals)")
            })
            .map_err(|e| format!("mux read failed ({})", e.code))
    });
    let status = receive(status, deadline);
    let version = receive(version, deadline);
    let running = status.as_ref().map_err(Clone::clone).and_then(|v| {
        if v["running"] == true {
            Ok("lock held".into())
        } else {
            Err("vegad not running".into())
        }
    });
    let version = status.as_ref().map_err(Clone::clone).and_then(|v| {
        let installed = version?;
        let running = v["version"]
            .as_str()
            .ok_or_else(|| "running version unknown".to_string())?;
        if running != installed {
            return Err(format!("running {running}; installed {installed}"));
        }
        if v["binary"] != "current" {
            return Err("running binary is stale or unknown".into());
        }
        Ok(installed)
    });
    let broker = status.as_ref().map_err(Clone::clone).and_then(|v| {
        let state = v["broker"].as_str().unwrap_or("");
        if state == "connected" || (state.starts_with("local (") && state.ends_with(')')) {
            Ok(state.into())
        } else {
            Err("broker state unknown".into())
        }
    });
    let delivery = receive(delivery, deadline);
    let omitted = delivery
        .as_ref()
        .ok()
        .filter(|detail| detail.starts_with("not supported:") || detail.starts_with("not ready:"))
        .map(|detail| vec![format!("delivery: {detail}")])
        .unwrap_or_default();
    let checks = vec![
        Check::new("vegad", running),
        Check::new("version", version),
        Check::new("broker", broker),
        Check::new("mux", receive(mux, deadline)),
        Check::new("inventory", receive(inventory, deadline)),
        Check::new("delivery", delivery),
    ];
    Report {
        ok: checks.iter().all(|c| c.ok),
        checks,
        omitted,
        login_service: status
            .as_ref()
            .map(|v| v["login_service"].clone())
            .unwrap_or(Value::Null),
    }
}

pub fn run(json: bool) -> ExitCode {
    let report = report();
    if json {
        println!("{}", serde_json::to_string(&report).expect("health JSON"));
    } else {
        println!("healthy: {}", report.ok);
        println!("login_service: {}", report.login_service);
        println!("checks[{}]{{name,ok,detail}}:", report.checks.len());
        for c in &report.checks {
            println!(
                "  {},{},{}",
                c.name,
                c.ok,
                serde_json::to_string(&c.detail).expect("detail JSON")
            );
        }
        println!(
            "omitted: {}",
            serde_json::to_string(&report.omitted).expect("omission JSON")
        );
        if !report.ok {
            println!("help: inspect `vega post relay status --json` and `vega mux ls --json`; retry `vega post relay check`");
        }
    }
    ExitCode::from(u8::from(!report.ok))
}
