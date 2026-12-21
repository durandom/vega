//! Host-only routing for the staged direct SQL client (docs/design/beads-central.md).
use crate::{bd, group, store, Project};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use vega_herdr::{project, service_config, state, Failure};

// Slayer decision vega-w60ws.4.4.11. Only this tailnet service may
// receive the host credential without SQL TLS. Never retry a TLS failure.
const TAILNET_SQL: (&str, u16) = ("beads-sql.tailc66a3b.ts.net", 3306);

pub const IDENTITY_SQL: &str = include_str!("central-identity.sql");

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub bd: PathBuf,
    tls: bool,
    pub projects: BTreeMap<String, Database>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Database {
    pub database: String,
    pub project_id: String,
    pub prefix: String,
}

fn invalid() -> Failure {
    Failure::new(
        "central_config",
        "Missing or invalid central Beads configuration",
        "check this host's vega/bd-central.toml with the UAC",
    )
}

fn detached() -> Failure {
    Failure::new(
        "central_attachment",
        "No matching central Beads attachment for this checkout",
        "check this clone's host registration with the UAC before running vega bd init",
    )
}

pub fn client_dir(key: &str, common: &Path) -> Result<PathBuf, Failure> {
    let file = store::file("clients", key, common).ok_or_else(detached)?;
    let synced = |path: &Path| {
        path.ancestors().any(|dir| {
            dir.ends_with("Library/Mobile Documents") || dir.ends_with("Library/CloudStorage")
        })
    };
    if !file.is_absolute()
        || synced(&file)
        || file
            .components()
            .any(|part| part == std::path::Component::ParentDir)
    {
        return Err(detached());
    }
    // Resolve the existing part before creating anything. An XDG symlink
    // must not put client metadata back inside a checkout or iCloud.
    let parent = file.with_extension("");
    for ancestor in parent.ancestors() {
        match ancestor.canonicalize() {
            Ok(base) if !synced(&base) => {
                let suffix = parent.strip_prefix(ancestor).map_err(|_| detached())?;
                return Ok(base.join(suffix).join(".beads"));
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            _ => return Err(detached()),
        }
    }
    Err(detached())
}

impl Config {
    pub fn load() -> Result<Self, Failure> {
        let path = service_config::central_bd_path().ok_or_else(invalid)?;
        if !path.is_absolute() || !path.is_file() {
            return Err(invalid());
        }
        let text = fs::read_to_string(path).map_err(|_| invalid())?;
        // Never reproduce a TOML fragment in an error.
        let config: Self = toml_edit::de::from_str(&text).map_err(|_| invalid())?;
        let mut names = BTreeSet::new();
        let mut identities = BTreeSet::new();
        if (!config.tls && (config.host.as_str(), config.port) != TAILNET_SQL)
            || config.port == 0
            || !config.bd.is_absolute()
            || !config.bd.is_file()
            || !bd::valid_database(&config.user)
            || config.user.eq_ignore_ascii_case("root")
            || config.host.eq_ignore_ascii_case("localhost")
            || config.host.parse::<std::net::IpAddr>().is_ok()
            || !config.host.split('.').all(|label| {
                !label.is_empty()
                    && !label.starts_with('-')
                    && !label.ends_with('-')
                    && label
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || c == b'-')
            })
            || config.projects.values().any(|db| {
                !bd::valid_database(&db.database)
                    || !bd::valid_database(&db.prefix)
                    || db.project_id.trim().is_empty()
                    || !names.insert(db.database.to_ascii_lowercase())
                    || !identities.insert(&db.project_id)
            })
        {
            return Err(invalid());
        }
        Ok(config)
    }

    pub fn tls(&self) -> bool {
        self.tls
    }

    /// The host pins both the SQL name and the immutable Beads identity.
    /// No local port file, socket, embedded mode or alternate connection.
    pub fn metadata(&self, db: &Database) -> serde_json::Value {
        serde_json::json!({
            "database": "dolt", "backend": "dolt", "dolt_mode": "server",
            "dolt_server_host": self.host, "dolt_server_user": self.user,
            "dolt_database": db.database, "project_id": db.project_id
        })
    }

    pub fn attachment(&self, cwd: &Path) -> Result<Project, Failure> {
        let here = project::resolve(cwd, &state::post_host())?;
        let p = match store::project(here.id.as_str(), &here.location.common_dir) {
            Some(p) => p,
            None if self.projects.contains_key(here.id.as_str()) => return Err(detached()),
            None => group::registered_group(&here)
                .map_err(|mut error| {
                    error.hint =
                        "check the host registrations and .vega/group.toml with the UAC".into();
                    error
                })?
                .ok_or_else(detached)?,
        };
        self.validate(&p)?;
        Ok(p)
    }

    pub fn validate(&self, p: &Project) -> Result<&Database, Failure> {
        let db = self.projects.get(&p.key).ok_or_else(detached)?;
        let dir = client_dir(&p.key, &p.common)?;
        if !p.remote.is_empty() || p.database != db.database
            || p.data != dir.join("dolt")
            || dir.is_symlink()
            || dir.join("metadata.json").is_symlink()
            || ["redirect", "config.yaml", "dolt-server.port", "dolt"].iter().any(|name| {
                !matches!(dir.join(name).symlink_metadata(), Err(e) if e.kind() == std::io::ErrorKind::NotFound)
            })
            || store::read::<serde_json::Value>(&dir.join("metadata.json"))
                != Some(self.metadata(db))
        {
            return Err(detached());
        }
        Ok(db)
    }

    /// Only publish a registration after reading the provisioner's identity
    /// through bd. The metadata alone is never sufficient for client access.
    pub fn attach(
        &self,
        cwd: &Path,
        database: Option<&str>,
        prefix: Option<&str>,
        probe: impl FnOnce(&Project, &Database) -> Result<(), Failure>,
    ) -> Result<Project, Failure> {
        let host = state::post_host();
        let here = project::resolve(cwd, &host)?;
        let key = here.id.to_string();
        let common = here.location.common_dir;
        let db = self.projects.get(&key).ok_or_else(|| {
            Failure::new(
                "central_unprovisioned",
                "No central database assigned to this project",
                "ask the UAC to arrange one-time provisioning and a host grant",
            )
        })?;
        if database.is_some_and(|s| s != db.database) || prefix.is_some_and(|s| s != db.prefix) {
            return Err(Failure::new(
                "central_identity",
                "Database or prefix differs from the host assignment",
                "omit --database and --prefix or check the assignment with the UAC",
            ));
        }
        let dir = client_dir(&key, &common)?;
        let primary = project::resolve(&common, &host)?;
        if primary.id != here.id
            || primary.location.common_dir != common
            || dir.starts_with(&here.location.checkout)
            || dir.starts_with(&primary.location.checkout)
        {
            return Err(detached());
        }
        let _lock = store::try_lock_project(&key, &common)
            .map_err(|_| detached())?
            .ok_or_else(|| {
                Failure::new(
                    "sync_busy",
                    "This clone is busy",
                    "retry vega bd init when registration or sync finishes",
                )
            })?;
        if store::projects()
            .iter()
            .any(|p| p.common == common && p.key != key)
        {
            return Err(detached());
        }
        let existing = store::project(&key, &common);
        if let Some(p) = existing {
            let db = self.validate(&p)?;
            probe(&p, db)?;
            return Ok(p);
        }
        let record = store::project_path(&key, &common).ok_or_else(detached)?;
        let metadata = dir.join("metadata.json");
        if record.try_exists().unwrap_or(true) || dir.is_symlink() || metadata.is_symlink() {
            return Err(detached());
        }
        let p = Project {
            key,
            common,
            dir: if primary.location.checkout == primary.location.common_dir {
                here.location.checkout
            } else {
                primary.location.checkout
            },
            database: db.database.clone(),
            remote: String::new(),
            bd: self.bd.clone(),
            data: dir.join("dolt"),
            since: crate::unix_now(),
            resumed: 0,
        };
        // A crash between writing metadata and publishing the record is
        // recoverable only when the complete pinned metadata still matches.
        let fresh = !metadata.try_exists().map_err(|_| detached())?;
        if fresh && !store::write(&metadata, &self.metadata(db)) {
            return Err(detached());
        }
        let result = (|| {
            self.validate(&p)?;
            probe(&p, db)?;
            p.validate_location()?;
            self.validate(&p)?;
            if !store::save_project(&p) {
                return Err(detached());
            }
            Ok(p)
        })();
        if fresh && result.is_err() {
            let _ = fs::remove_file(metadata);
        }
        result
    }
}

/// Shared schema for the CLI and the two host-local status consumers.
#[derive(Deserialize, serde::Serialize)]
pub struct Report {
    pub schema: u32,
    pub mode: String,
    pub endpoint: String,
    pub projects: Vec<Health>,
}

#[derive(Deserialize, serde::Serialize)]
pub struct Health {
    pub project: String,
    pub common_dir: PathBuf,
    pub checkout: PathBuf,
    pub database: String,
    pub prefix: Option<String>,
    pub project_id: Option<String>,
    pub state: String,
}

/// Only vega-bd owns credentials. Reject legacy output if configuration
/// changed while launching. The plugin budgets five seconds for its probes.
pub fn report() -> Result<Report, String> {
    let unavailable = || "central Beads health unavailable".to_string();
    let result = vega_herdr::output_within(
        std::process::Command::new("vega-bd").args(["status", "--json"]),
        std::time::Duration::from_secs(7),
    )
    .map_err(|_| unavailable())?
    .filter(|o| o.status.success())
    .ok_or_else(unavailable)?;
    let report: Report = serde_json::from_slice(&result.stdout).map_err(|_| unavailable())?;
    if report.schema != 2 || report.mode != "central" {
        return Err(unavailable());
    }
    Ok(report)
}
