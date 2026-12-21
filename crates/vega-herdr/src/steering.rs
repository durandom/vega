//! Preview configuration and small review hints. Hints never authorize work.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{fs, io, path::PathBuf};

mod tier;
pub use tier::bead_tier;
pub const HEADER: &str = "Vega-Steering-Review";
pub const ENV: &str = "VEGA_STEERING_REVIEW";
#[cfg(unix)]
pub mod guard;
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Context {
    pub project: String,
    pub owner: String,
    pub bead: String,
    pub dispatch: Option<String>,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    #[default]
    Off,
    Preview,
    Live,
}
impl Mode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Preview => "preview",
            Self::Live => "live",
        }
    }
}
#[derive(Clone, Debug, Default)]
pub struct Settings {
    pub owner: String,
    pub mode: Mode,
}
pub fn projects() -> io::Result<Vec<(String, Settings)>> {
    let Some(root) = crate::platform::config_home() else {
        return Ok(vec![]);
    };
    let text = match fs::read_to_string(root.join("vega/steering.toml")) {
        Ok(t) => t,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(vec![]),
        Err(e) => return Err(e),
    };
    parse(&text)
}
pub fn parse(text: &str) -> io::Result<Vec<(String, Settings)>> {
    let doc = text
        .parse::<toml_edit::DocumentMut>()
        .map_err(io::Error::other)?;
    let Some(table) = doc.get("projects").and_then(toml_edit::Item::as_table_like) else {
        return Ok(vec![]);
    };
    table
        .iter()
        .map(|(id, v)| {
            let owner = v
                .get("owner")
                .and_then(toml_edit::Item::as_str)
                .unwrap_or("")
                .to_owned();
            let mode_text = match v.get("mode") {
                None => "off",
                Some(item) => item
                    .as_str()
                    .ok_or_else(|| io::Error::other("steering mode must be a string"))?,
            };
            let mode = match mode_text {
                "off" => Mode::Off,
                "preview" => Mode::Preview,
                "live" => Mode::Live,
                _ => {
                    return Err(io::Error::other(
                        "steering mode must be off, preview or live",
                    ))
                }
            };
            Ok((id.into(), Settings { owner, mode }))
        })
        .collect()
}
pub fn settings(project: &str) -> io::Result<Settings> {
    Ok(projects()?
        .into_iter()
        .find(|(id, _)| id == project)
        .map(|(_, s)| s)
        .unwrap_or_default())
}
/// A durable database latch also blocks live work if this config write fails.
pub fn force_off(project: &str) -> io::Result<()> {
    let path = crate::platform::config_home()
        .ok_or_else(|| io::Error::other("no steering config directory"))?
        .join("vega/steering.toml");
    let text = fs::read_to_string(&path)?;
    let mut doc = text
        .parse::<toml_edit::DocumentMut>()
        .map_err(io::Error::other)?;
    if doc
        .get("projects")
        .and_then(|v| v.get(project))
        .and_then(|v| v.get("owner"))
        .and_then(toml_edit::Item::as_str)
        != Some(crate::state::post_host().as_str())
    {
        return Err(io::Error::other(
            "steering owner changed; database stop remains in force",
        ));
    }
    doc["projects"][project]["mode"] = toml_edit::value("off");
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("no steering config parent"))?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    use std::io::Write;
    tmp.write_all(doc.to_string().as_bytes())?;
    tmp.as_file().sync_all()?;
    tmp.persist(&path).map_err(|e| e.error)?;
    fs::File::open(parent)?.sync_all()
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    DecisionAnswered,
    SteeringChanged,
    SentinelDone,
    SentinelBlocked,
    MainRed,
    Tick,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Signal {
    pub id: String,
    pub project: String,
    pub kind: Kind,
    pub at_ms: i64,
    pub reference: String,
}
impl Signal {
    pub fn valid(&self) -> bool {
        !self.id.is_empty()
            && self.id.len() <= 1024
            && self.project.contains('/')
            && self.project.len() <= 1024
            && self.reference.len() <= 4096
            && self.at_ms >= 0
    }
    pub fn now(project: &str, kind: Kind, reference: &str, id: &str) -> Self {
        Self {
            id: id.into(),
            project: project.into(),
            kind,
            reference: reference.into(),
            at_ms: crate::notes::now_ms().min(i64::MAX as u64) as i64,
        }
    }
}
pub fn queue_dir() -> io::Result<PathBuf> {
    crate::platform::state_home()
        .map(|p| p.join("vega/steering-signals"))
        .ok_or_else(|| io::Error::other("no steering state directory"))
}
/// Off never queues automation hints. Enabled hints authorize no action.
pub fn enqueue(signal: &Signal) -> io::Result<bool> {
    let cfg = settings(&signal.project)?;
    if cfg.owner != crate::state::post_host() || !matches!(cfg.mode, Mode::Preview | Mode::Live) {
        return Ok(false);
    };
    static SEEN: std::sync::OnceLock<
        std::sync::Mutex<std::collections::BTreeSet<(String, String)>>,
    > = std::sync::OnceLock::new();
    let mut seen = SEEN
        .get_or_init(Default::default)
        .lock()
        .map_err(|_| io::Error::other("review hint lock unavailable"))?;
    let key = (signal.project.clone(), signal.id.clone());
    if seen.contains(&key) {
        return Ok(false);
    }
    let result = enqueue_at(&queue_dir()?, signal)?;
    if seen.len() > 10000 {
        seen.clear();
    }
    seen.insert(key);
    Ok(result)
}
pub fn enqueue_at(dir: &std::path::Path, signal: &Signal) -> io::Result<bool> {
    if !signal.valid() {
        return Err(io::Error::other("invalid steering review hint"));
    }
    fs::create_dir_all(dir)?;
    let name = filename(signal);
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    use std::io::Write;
    serde_json::to_writer(&mut tmp, signal)?;
    tmp.flush()?;
    tmp.as_file().sync_all()?;
    match tmp.persist_noclobber(dir.join(name)) {
        Ok(_) => Ok(true),
        Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => Ok(false),
        Err(e) => Err(e.error),
    }
}
fn filename(signal: &Signal) -> String {
    format!(
        "{:x}.json",
        Sha256::digest(format!("{}\n{}", signal.project, signal.id).as_bytes())
    )
}
/// A journaled event can be removed from the inbox; durable IDs still deduplicate it.
pub fn acknowledge(signal: &Signal) -> io::Result<()> {
    match fs::remove_file(queue_dir()?.join(filename(signal))) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mode_defaults_off_and_rejects_unknown() {
        assert_eq!(
            parse("[projects.\"host/repo\"]\nowner='h'").unwrap()[0]
                .1
                .mode,
            Mode::Off
        );
        for mode in ["off", "preview", "live"] {
            assert_eq!(
                parse(&format!("[projects.\"h/r\"]\nmode='{mode}'")).unwrap()[0]
                    .1
                    .mode
                    .as_str(),
                mode
            );
        }
        assert!(parse("[projects.\"h/r\"]\nmode='typo'").is_err());
        assert!(parse("[projects.\"h/r\"]\nmode=7").is_err());
    }
    #[test]
    fn signal_queue_is_durable_and_deduplicates_without_other_effects() {
        let dir = tempfile::tempdir().unwrap();
        let e = Signal::now("host/repo", Kind::SentinelDone, "pane", "mail-id");
        assert!(enqueue_at(dir.path(), &e).unwrap());
        assert!(!enqueue_at(dir.path(), &e).unwrap());
        let files: Vec<_> = fs::read_dir(dir.path()).unwrap().collect();
        assert_eq!(files.len(), 1);
        assert_eq!(
            serde_json::from_slice::<Signal>(&fs::read(files[0].as_ref().unwrap().path()).unwrap())
                .unwrap(),
            e
        );
    }
}
