//! Bounded demand and scheduling, with a monotonic clock supplied by the caller.
use super::{error, ApiError, BTreeMap, BTreeSet, Value};
use serde_json::json;

pub(super) const SOURCE_GAP: u64 = 60_000;
pub(super) const FAST_GAP: u64 = 2_000;
pub(super) const BEAT_GAP: u64 = 5_000;
const READ_TTL: u64 = 30_000;

#[derive(Clone, Default, Debug, PartialEq, Eq)]
pub(super) struct Interest {
    pub projects: BTreeSet<String>,
    pub machines: bool,
    pub overview: bool,
    pub notes: bool,
}
impl Interest {
    pub fn method(method: &str, params: &Value) -> Self {
        let overview = method == "project.overview";
        Self {
            projects: if overview {
                params["project"]
                    .as_str()
                    .map(String::from)
                    .into_iter()
                    .collect()
            } else {
                BTreeSet::new()
            },
            machines: method.starts_with("machines."),
            overview,
            notes: method.starts_with("notes.") || overview,
        }
    }
    fn merge(&mut self, other: &Self) {
        self.projects
            .extend(other.projects.iter().take(32).cloned());
        self.machines |= other.machines;
        self.overview |= other.overview;
        self.notes |= other.notes;
    }
}
struct Grant {
    until: u64,
    interest: Interest,
    toast: bool,
}
#[derive(Default)]
pub(super) struct Demand {
    grants: BTreeMap<String, Grant>,
    watches: BTreeMap<(u64, String), Interest>,
}
impl Demand {
    pub fn read(&mut self, now: u64, method: &str, params: &Value) {
        self.prune(now);
        let key = format!("read:{method}:{}", params["project"].as_str().unwrap_or(""));
        if self.grants.len() < 128 || self.grants.contains_key(&key) {
            self.grants.insert(
                key,
                Grant {
                    until: now + READ_TTL,
                    interest: Interest::method(method, params),
                    toast: false,
                },
            );
        }
    }
    pub fn want(&mut self, now: u64, params: &Value) -> Result<(u64, Interest), ApiError> {
        let toast = params.get("toast").map_or(Ok(false), |v| {
            v.as_bool().ok_or_else(|| error("invalid_params", "toast must be a boolean"))
        })?;
        let ttl = params["ttl_s"]
            .as_u64()
            .filter(|n| *n <= 300)
            .ok_or_else(|| error("invalid_params", "ttl_s must be an integer from 0 to 300"))?;
        let client = params
            .get("client")
            .map_or(Some("default"), Value::as_str)
            .filter(|s| !s.is_empty() && s.len() <= 128)
            .ok_or_else(|| {
                error(
                    "invalid_params",
                    "client must be a nonempty string of at most 128 bytes",
                )
            })?;
        let mut projects = BTreeSet::new();
        if let Some(value) = params.get("projects") {
            let rows = value
                .as_array()
                .filter(|rows| rows.len() <= 32)
                .ok_or_else(|| {
                    error(
                        "invalid_params",
                        "projects must be an array of at most 32 project IDs",
                    )
                })?;
            for row in rows {
                projects.insert(
                    row.as_str()
                        .filter(|s| !s.is_empty() && s.len() <= 1024)
                        .ok_or_else(|| {
                            error(
                                "invalid_params",
                                "project IDs must be nonempty strings of at most 1024 bytes",
                            )
                        })?
                        .to_owned(),
                );
            }
        }
        let interest = Interest {
            projects,
            machines: true,
            overview: true,
            notes: true,
        };
        self.prune(now);
        let key = format!("lease:{client}");
        if ttl == 0 {
            self.grants.remove(&key);
        } else {
            if self.grants.len() >= 128 && !self.grants.contains_key(&key) {
                return Err(error("busy", "too many UI leases"));
            }
            self.grants.insert(
                key,
                Grant {
                    until: now + ttl * 1000,
                    interest: interest.clone(),
                    toast,
                },
            );
        }
        Ok((ttl, interest))
    }
    pub fn watch(&mut self, connection: u64, method: &str, params: &Value) {
        self.watches.insert(
            (connection, method.into()),
            Interest::method(method, params),
        );
    }
    pub fn disconnect(&mut self, connection: u64) {
        self.watches.retain(|(id, _), _| *id != connection);
    }
    fn prune(&mut self, now: u64) {
        self.grants.retain(|_, g| g.until > now);
    }
    pub fn toast_reader(&mut self, now: u64) -> bool {
        self.prune(now);
        self.grants.values().any(|g| g.toast)
    }
    pub fn active(&mut self, now: u64) -> Option<(Interest, u64)> {
        self.prune(now);
        if self.grants.is_empty() && self.watches.is_empty() {
            return None;
        }
        let mut interest = Interest::default();
        let mut until = now;
        for grant in self.grants.values() {
            interest.merge(&grant.interest);
            until = until.max(grant.until);
        }
        for watch in self.watches.values() {
            interest.merge(watch);
            until = u64::MAX;
        }
        Some((interest, until))
    }
}
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Source {
    Machines,
    Notes,
    Capacity,
    Ci,
    Sync,
    Beads(String),
}
impl Source {
    pub fn name(&self) -> String {
        match self {
            Self::Machines => "machines".into(),
            Self::Notes => "notes".into(),
            Self::Capacity => "capacity".into(),
            Self::Ci => "ci".into(),
            Self::Sync => "beads_sync".into(),
            Self::Beads(p) => format!("beads:{p}"),
        }
    }
}
#[derive(Default)]
pub(super) struct Schedule {
    last: BTreeMap<Source, u64>,
}
impl Schedule {
    pub fn due(&mut self, now: u64, demand: Option<&Interest>) -> Vec<Source> {
        let Some(d) = demand else {
            return Vec::new();
        };
        let mut wanted = Vec::new();
        if d.machines {
            wanted.push(Source::Machines);
        }
        if d.notes {
            wanted.push(Source::Notes);
        }
        if d.overview {
            wanted.extend([Source::Capacity, Source::Ci, Source::Sync]);
        }
        wanted.extend(d.projects.iter().map(|p| Source::Beads(p.clone())));
        wanted.retain(|s| {
            self.last
                .get(s)
                .is_none_or(|last| now.saturating_sub(*last) >= SOURCE_GAP)
        });
        for source in &wanted {
            self.last.insert(source.clone(), now);
        }
        wanted
    }
}

pub(super) fn lease_reply(ttl: u64, interest: &Interest, wall_ms: u64) -> Value {
    json!({"ttl_s":ttl,"expires_at_ms":wall_ms+ttl*1000,"projects":interest.projects})
}
