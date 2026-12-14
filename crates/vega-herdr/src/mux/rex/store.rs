//! Atomic owner-local state. The advisory lock also serializes independent CLI processes.
use super::*;
use std::{
    fs::{self, File, OpenOptions},
    io::Write,
    path::PathBuf,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct Record {
    pub identity: Identity,
    pub terminal: Terminal,
    pub closed: bool,
}
pub(super) struct Store {
    pub root: PathBuf,
    _lock: File,
}
fn failure(e: impl std::fmt::Display) -> Failure {
    Failure::new(
        "rex_metadata",
        format!("Rex owner metadata: {e}"),
        "restore owner state access; reconcile created terminals before retrying spawn",
    )
}
impl Store {
    pub fn open(deadline: Deadline) -> Result<Self, Failure> {
        let root = crate::platform::state_home()
            .ok_or_else(|| failure("state directory unavailable"))?
            .join("vega/mux-meta");
        fs::create_dir_all(&root).map_err(failure)?;
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(root.join("owner.lock"))
            .map_err(failure)?;
        loop {
            if crate::platform::try_lock(&lock).map_err(failure)? {
                break;
            }
            std::thread::sleep(deadline.left()?.min(Duration::from_millis(10)));
        }
        Ok(Self { root, _lock: lock })
    }
    fn path(&self, id: &TerminalId) -> PathBuf {
        self.root.join(format!(
            "{}.json",
            id.local_on(&crate::state::post_host()).storage_token()
        ))
    }
    pub fn read(&self, id: &TerminalId, identity: &Identity) -> Result<Option<Record>, Failure> {
        let path = self.path(id);
        let Some(mut record) = self.load::<Record>(&path)? else {
            return Ok(None);
        };
        if record.identity != *identity {
            // Never graft old lineage onto a recycled UUID. Keep evidence for manual reconciliation.
            let quarantine = self.root.join("quarantine");
            fs::create_dir_all(&quarantine).map_err(failure)?;
            let target = tempfile::NamedTempFile::new_in(&quarantine).map_err(failure)?;
            crate::platform::replace(&path, target.path()).map_err(failure)?;
            target.keep().map_err(failure)?;
            crate::platform::sync_dir(&quarantine).map_err(failure)?;
            return Ok(None);
        }
        record.terminal.id = record.terminal.id.local_on(&crate::state::post_host());
        Ok(Some(record))
    }
    pub fn records(&self, identity: &Identity) -> Result<Vec<Record>, Failure> {
        let mut records = vec![];
        for entry in fs::read_dir(&self.root).map_err(failure)? {
            let path = entry.map_err(failure)?.path();
            if !path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("rex-") && n.ends_with(".json"))
            {
                continue;
            }
            let r: Record = self
                .load(&path)?
                .ok_or_else(|| failure("record vanished under lock"))?;
            if let Some(record) = self.read(&r.terminal.id, identity)? {
                records.push(record);
            }
        }
        Ok(records)
    }
    pub fn load<T: serde::de::DeserializeOwned>(
        &self,
        path: &std::path::Path,
    ) -> Result<Option<T>, Failure> {
        match fs::read(path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map(Some).map_err(failure),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(failure(e)),
        }
    }
    pub fn write<T: Serialize>(&self, path: &std::path::Path, value: &T) -> Result<(), Failure> {
        let mut tmp = tempfile::NamedTempFile::new_in(&self.root).map_err(failure)?;
        serde_json::to_writer(&mut tmp, value).map_err(failure)?;
        tmp.flush().map_err(failure)?;
        tmp.as_file().sync_all().map_err(failure)?;
        crate::platform::replace(tmp.path(), path).map_err(failure)?;
        crate::platform::sync_dir(&self.root).map_err(failure)
    }
    pub fn put(&self, record: &Record) -> Result<(), Failure> {
        let mut stored = record.clone();
        stored.terminal.id = stored.terminal.id.on_owner(&crate::state::post_host());
        self.write(&self.path(&record.terminal.id), &stored)
    }
    pub fn forget(&self, id: &TerminalId) -> Result<(), Failure> {
        self.delete(&self.path(id))
    }
    pub fn delete(&self, path: &std::path::Path) -> Result<(), Failure> {
        match fs::remove_file(path) {
            Ok(()) => crate::platform::sync_dir(&self.root).map_err(failure),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(failure(e)),
        }
    }
}
