//! The service panel and its forward helper consume the same local estate
//! projection. No membership is inferred from mux labels or SSH aliases.
use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

type Hosts = BTreeSet<String>;

pub fn path() -> Option<PathBuf> {
    Some(
        crate::platform::state_home()?
            .join("vega")
            .join("service-hosts.json"),
    )
}

fn valid(name: &str) -> bool {
    // Registry tokens may start with a digit. Keep address literals and
    // option-like aliases out of the set passed to SSH.
    !name.starts_with('-')
        && !name.bytes().all(|c| c.is_ascii_digit())
        && !name
            .strip_prefix("0x")
            .is_some_and(|s| s.bytes().all(|c| c.is_ascii_hexdigit()))
        && name
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'-' | b'_'))
}

fn allowed(name: &str, denied: &[String]) -> bool {
    valid(name)
        && name != "puck"
        && !denied
            .iter()
            .any(|d| d == name || (name == "io-wsl" && d == "io"))
}

fn private(hosts: impl IntoIterator<Item = String>, denied: &[String]) -> Hosts {
    let mut hosts: Hosts = hosts.into_iter().filter(|h| allowed(h, denied)).collect();
    // The documented SSH endpoint of the io registry owner. It only
    // follows an eligible io and remains subject to its own exclusions.
    if hosts.contains("io") && allowed("io-wsl", denied) {
        hosts.insert("io-wsl".into());
    }
    hosts
}

const MAX_BYTES: u64 = 128 * 1024;
fn read(path: &Path) -> io::Result<Option<Vec<u8>>> {
    let meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    if !meta.is_file() || meta.len() > MAX_BYTES {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut bytes = Vec::new();
    File::open(path)?
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(Some(bytes))
}

/// Called on a successful registry reconciliation. A stale beat proves
/// membership just as it does in View::check_hc_machine.
pub fn publish(
    path: &Path,
    hosts: impl IntoIterator<Item = String>,
    denied: &[String],
) -> io::Result<()> {
    let private = private(hosts, denied);
    let next = serde_json::to_vec(&serde_json::json!({"schema":1,"private":private}))?;
    if next.len() as u64 > MAX_BYTES {
        return Err(io::ErrorKind::InvalidData.into());
    }
    if read(path)?.as_deref() == Some(next.as_slice()) {
        return Ok(());
    }
    let root = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    fs::create_dir_all(root)?;
    let mut f = tempfile::NamedTempFile::new_in(root)?;
    f.write_all(&next)?;
    f.persist(path)?;
    Ok(())
}

pub fn load(path: Option<&Path>, denied: &[String]) -> Hosts {
    let Some(path) = path else {
        return Hosts::new();
    };
    let bytes = match read(path) {
        Ok(Some(data)) => data,
        Ok(None) => {
            return private(
                ["proteus", "ganymede", "io", "io-wsl", "rhea", "titan"].map(str::to_owned),
                denied,
            );
        }
        Err(_) => return Hosts::new(),
    };
    #[derive(serde::Deserialize)]
    struct Inventory {
        schema: u8,
        private: Hosts,
    }
    let Ok(data) = serde_json::from_slice::<Inventory>(&bytes) else {
        return Hosts::new();
    };
    if data.schema != 1 || !data.private.iter().all(|h| valid(h)) {
        return Hosts::new();
    }
    // Recheck local exclusions, including changes since the last publish.
    // Do not infer aliases again; the producer may have excluded one.
    data.private
        .into_iter()
        .filter(|h| allowed(h, denied))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn membership_replaces_the_fallback_and_excludes_inbox_only() {
        let d = tempfile::tempdir().unwrap();
        let file = d.path().join("hosts.json");
        let read = |denied: &[String]| load(Some(&file), denied);
        let old = read(&[]);
        assert!(old.contains("io-wsl") && old.contains("rhea") && !old.contains("puck"));
        assert!(!read(&["rhea".into()]).contains("rhea"));
        assert!(!read(&["io".into()]).contains("io-wsl"));
        publish(
            &file,
            [
                "triton",
                "part.time",
                "10.0.0.1",
                "puck",
                "corp",
                "io",
                "-bad",
            ]
            .map(str::to_owned),
            &["corp".into(), "io-wsl".into()],
        )
        .unwrap();
        assert_eq!(read(&[]), Hosts::from(["triton".into(), "io".into()]));
        assert_eq!(read(&["io".into()]), Hosts::from(["triton".into()]));
        publish(&file, ["io".into()], &[]).unwrap();
        assert!(read(&[]).contains("io-wsl"));
        assert!(read(&["io".into()]).is_empty()); // exclusion added after the last publish
        assert_eq!(read(&["io-wsl".into()]), Hosts::from(["io".into()]));
        publish(&file, ["puck".into()], &[]).unwrap();
        assert!(read(&[]).is_empty());
        publish(
            &file,
            ["3d-lab", "127", "0x7f000001"].map(str::to_owned),
            &[],
        )
        .unwrap();
        assert_eq!(read(&[]), Hosts::from(["3d-lab".into()]));
    }

    #[test]
    fn malformed_or_unsafe_files_never_enable_the_fallback() {
        let d = tempfile::tempdir().unwrap();
        let file = d.path().join("hosts.json");
        for text in [
            "{",
            r#"{"schema":2,"private":["triton"]}"#,
            r#"{"schema":1,"private":["triton","-bad"]}"#,
        ] {
            fs::write(&file, text).unwrap();
            assert!(load(Some(&file), &[]).is_empty());
        }
        let mut bytes = br#"{"schema":1,"private":["triton"]}"#.to_vec();
        bytes.resize(MAX_BYTES as usize + 1, b' ');
        fs::write(&file, bytes).unwrap();
        assert!(load(Some(&file), &[]).is_empty());
        #[cfg(unix)]
        {
            let stale = d.path().join("missing-alias");
            std::os::unix::fs::symlink(d.path().join("gone"), &stale).unwrap();
            assert!(load(Some(&stale), &[]).is_empty());
        }
    }
}
