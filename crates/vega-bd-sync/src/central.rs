//! Host-only routing for the staged direct SQL client (docs/design/beads-central.md).
use crate::{bd, group, store, Project};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use vega_herdr::{project, service_config, state, Failure};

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
        "verify the project and host registration with the UAC",
    )
}

pub fn client_dir(key: &str, common: &Path) -> Result<PathBuf, Failure> {
    let file = store::file("clients", key, common).ok_or_else(detached)?;
    if !file.is_absolute() {
        return Err(detached());
    }
    Ok(file.with_extension("").join(".beads"))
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
        if !config.tls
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
        let db = self.projects.get(&p.key).ok_or_else(detached)?;
        let dir = client_dir(&p.key, &p.common)?;
        if p.database != db.database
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
        Ok(p)
    }
}
