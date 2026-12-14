//! One authoritative host-local declaration; discovery never probes installed binaries.
use super::Backend;
use crate::Failure;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Declaration {
    pub machine: String,
    pub backend: Backend,
    pub explicit: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    backend: Backend,
}

pub fn path() -> Option<PathBuf> {
    crate::platform::config_home().map(|p| p.join("vega/mux.toml"))
}

/// The host declaration for publication. Process-local test selectors are not
/// machine declarations. An absent file means implicit hc during migration.
pub fn declared() -> Result<Declaration, Failure> {
    let machine = crate::state::post_host();
    let mut declared = None;
    if let Some(path) = path() {
        let invalid = |why: String| {
            Failure::new(
                "mux_config",
                format!("{}: {why}", path.display()),
                "set backend = \"hc\" or backend = \"rex\" in this file",
            )
        };
        match std::fs::read_to_string(&path) {
            Ok(text) => {
                let file: File =
                    toml_edit::de::from_str(&text).map_err(|e| invalid(e.to_string()))?;
                declared = Some(file.backend);
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(e) => return Err(invalid(format!("cannot read declaration: {e}"))),
        }
    }
    Ok(Declaration {
        machine,
        backend: declared.unwrap_or(Backend::Hc),
        explicit: declared.is_some(),
    })
}

/// VEGA_MUX is an isolated-test selector with no file; a file is authoritative.
pub fn load() -> Result<Declaration, Failure> {
    let mut declaration = declared()?;
    if let Ok(selector) = std::env::var("VEGA_MUX") {
        if declaration.explicit && selector != declaration.backend.to_string() {
            return Err(Failure::new(
                "mux_mismatch",
                format!(
                    "VEGA_MUX={selector} conflicts with machine {}, which declares {} in {}",
                    declaration.machine,
                    declaration.backend,
                    path().map(|p| p.display().to_string()).unwrap_or_default()
                ),
                "unset VEGA_MUX to use the declared mux",
            ));
        }
        declaration.backend = match selector.as_str() {
            "hc" => Backend::Hc,
            "rex" => Backend::Rex,
            other => {
                return Err(Failure::new(
                    "usage",
                    format!("unsupported multiplexer {other}"),
                    "VEGA_MUX accepts hc or rex; unset it to use the host declaration",
                ))
            }
        };
    }
    Ok(declaration)
}
