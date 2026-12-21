//! Central mode is selected only by the presence of the host config.
use super::{cell, client, git_status, store, unix_now, Failure, Project};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};
use vega_bd_sync::central::{Config, Health, Report};
use vega_secrets::Secret;

const PROBE: Duration = Duration::from_secs(3);
const BUDGET: Duration = Duration::from_secs(5);

pub fn init(database: Option<&str>, prefix: Option<&str>) -> Result<(), Failure> {
    let config = Config::load()?;
    let cwd = std::env::current_dir().map_err(|_| {
        Failure::new(
            "no_cwd",
            "Cannot read current directory",
            "cd into a checkout",
        )
    })?;
    let p = config.attach(&cwd, database, prefix, |p, db| {
        client::probe(&config, p, db, client::credential()?, PROBE)
    })?;
    println!("attached: {}", cell(&p.key));
    println!("database: {}", cell(&p.database));
    println!("endpoint: {}:{}", config.host, config.port);
    println!("help: vega bd run -- ready");
    Ok(())
}

pub fn retired(adopt: bool) -> Failure {
    if adopt {
        Failure::new(
            "central_adopt",
            "Central mode cannot adopt a local database",
            "preserve the local history for UAC migration, then use vega bd init to attach",
        )
    } else {
        Failure::new(
            "central_resume",
            "Central mode has no replication to resume",
            "check vega bd status and contact the UAC if the server is unavailable",
        )
    }
}

// One budget for the entire inventory, including host and Git probes. A
// wedged checkout must not prevent reporting completed checks on others.
fn health(
    config: Arc<Config>,
    projects: &[Project],
    credential: fn() -> Result<Secret, Failure>,
    budget: Duration,
) -> Vec<String> {
    let deadline = Instant::now() + budget;
    let (tx, rx) = mpsc::channel();
    let mut states = vec![String::from("unknown"); projects.len()];
    let workers = projects.len().min(4);
    for start in 0..workers {
        let jobs: Vec<_> = projects
            .iter()
            .cloned()
            .enumerate()
            .skip(start)
            .step_by(workers)
            .collect();
        let tx = tx.clone();
        let config = config.clone();
        let _ = std::thread::Builder::new().spawn(move || {
            for (index, p) in jobs {
                if Instant::now() >= deadline {
                    break;
                }
                let check = || {
                    let db = config.validate(&p)?;
                    p.validate_location()?;
                    let secret = credential()?;
                    let remaining = deadline.saturating_duration_since(Instant::now());
                    // Leave time for the bounded runner to reap the child.
                    let limit = PROBE.min(remaining.saturating_sub(Duration::from_millis(150)));
                    if limit.is_zero() {
                        return Ok("unknown");
                    }
                    client::probe(&config, &p, db, secret, limit)?;
                    Ok("ok")
                };
                let state = match check() {
                    Ok(state) => state.to_owned(),
                    Err(Failure { code, .. }) => code,
                };
                if tx.send((index, state)).is_err() {
                    break;
                }
            }
        });
    }
    drop(tx);
    while let Ok((index, state)) =
        rx.recv_timeout(deadline.saturating_duration_since(Instant::now()))
    {
        states[index] = state;
    }
    states
}

pub fn status(json: bool, project: Option<&str>) -> Result<(), Failure> {
    let config = Arc::new(Config::load()?);
    let endpoint = format!("{}:{}", config.host, config.port);
    let projects: Vec<_> = store::projects()
        .into_iter()
        .filter(|p| project.is_none_or(|id| id == p.key))
        .collect();
    let states = health(config.clone(), &projects, client::credential, BUDGET);
    if json {
        let projects = projects
            .into_iter()
            .zip(states)
            .map(|(p, state)| {
                let db = config.projects.get(&p.key);
                Health {
                    project: p.key,
                    common_dir: p.common,
                    checkout: p.dir,
                    database: p.database,
                    prefix: db.map(|db| db.prefix.clone()),
                    project_id: db.map(|db| db.project_id.clone()),
                    state,
                }
            })
            .collect();
        let report = Report {
            schema: 2,
            mode: "central".into(),
            endpoint,
            projects,
        };
        println!("{}", serde_json::json!(report));
        return Ok(());
    }
    if config.tls() {
        println!("beads: central SQL over TLS");
    } else {
        println!("beads: central SQL (tailnet required, SQL TLS off)");
    }
    println!("endpoint: {endpoint}");
    if projects.is_empty() {
        println!("projects: 0 registered on this host");
    } else {
        println!(
            "projects[{}]{{project,location,database,prefix,project_id,state}}:",
            projects.len()
        );
    }
    for (p, state) in projects.iter().zip(&states) {
        let db = config.projects.get(&p.key);
        println!(
            "  {},{},{},{},{},{}",
            cell(&p.key),
            cell(&p.common.display().to_string()),
            cell(&p.database),
            cell(db.map_or("-", |d| &d.prefix)),
            cell(db.map_or("-", |d| &d.project_id)),
            cell(state)
        );
    }
    git_status(unix_now(), true);
    if states.iter().any(|s| s != "ok") {
        println!("help: check the host assignment and SQL access with the UAC before retrying");
    } else if projects.is_empty() {
        println!("help: vega bd init   # attach an assigned checkout");
    }
    Ok(())
}

#[cfg(all(test, unix))]
#[path = "central_tests.rs"]
mod tests;
