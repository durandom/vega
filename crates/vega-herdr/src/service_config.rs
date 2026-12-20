//! Host-specific service endpoints: environment, then a local first-line file.
//! No estate addresses are compiled in. See docs/design/config.md.
use std::path::Path;

pub fn get(variable: &str, file: &str) -> Option<String> {
    let config = crate::platform::config_home();
    resolve(
        std::env::var(variable).ok().as_deref(),
        config.as_deref(),
        file,
    )
}

pub fn resolve(value: Option<&str>, config: Option<&Path>, file: &str) -> Option<String> {
    if let Some(v) = value.filter(|v| !v.trim().is_empty()) {
        return Some(v.trim().to_string());
    }
    let text = std::fs::read_to_string(config?.join("vega").join(file)).ok()?;
    text.lines()
        .next()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_string)
}

/// The host opts in by installing this file. Even a broken symlink or an
/// unreadable configuration must route through the client and fail closed.
pub fn central_bd_path() -> Option<std::path::PathBuf> {
    let path = crate::platform::config_home()?.join("vega/bd-central.toml");
    match path.symlink_metadata() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        _ => Some(path),
    }
}

/// All interactive and background Beads consumers share this dispatch.
/// Only the plugin sees credentials. Without central configuration use
/// the original command. Central mode skips replication in project_cycle.
pub fn bd_command(legacy: impl AsRef<std::ffi::OsStr>) -> std::process::Command {
    if central_bd_path().is_some() {
        return central_bd_command();
    }
    std::process::Command::new(legacy)
}

pub fn central_bd_command() -> std::process::Command {
    let mut command = std::process::Command::new("vega-bd");
    command.args(["run", "--require-central", "--"]);
    command
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endpoints_require_explicit_configuration_and_environment_wins() {
        let dir = tempfile::tempdir().unwrap();
        let root = Some(dir.path());
        for file in ["nats.url", "bd.remote", "bd.sql", "janitor-embed.url"] {
            assert_eq!(resolve(None, root, file), None);
            std::fs::create_dir_all(dir.path().join("vega")).unwrap();
            let path = dir.path().join("vega").join(file);
            std::fs::write(&path, "  service.example:1234  \n# comment\n").unwrap();
            assert_eq!(
                resolve(None, root, file).as_deref(),
                Some("service.example:1234")
            );
            assert_eq!(
                resolve(Some(""), root, file).as_deref(),
                Some("service.example:1234")
            );
            assert_eq!(
                resolve(Some("override.example:5678"), root, file).as_deref(),
                Some("override.example:5678")
            );
            std::fs::write(&path, "  \n").unwrap();
            assert_eq!(resolve(None, root, file), None);
        }
        assert_eq!(resolve(None, None, "nats.url"), None);
    }
}
