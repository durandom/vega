//! The process boundary used by built-ins, overrides and foreign commands.
use std::collections::BTreeSet;
use std::env;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use vega_plugin::is_executable as executable;

pub struct Builtin {
    pub name: &'static str,
    pub program: &'static str,
    pub guide: fn() -> &'static str,
    pub run: fn(&'static str, Vec<OsString>, &Resolver) -> ExitCode,
}

// API is an existing umbrella control, reserved before plugin resolution.
pub static REGISTRY: &[Builtin] = &[
    crate::statusline::BUILTIN,
    Builtin {
        name: "skills",
        program: "vega-skills",
        guide: vega_skills::guide,
        run: |program, args, resolver| vega_skills::run(program, args, resolver),
    },
    Builtin {
        name: "history",
        program: "vega-history",
        guide: vega_history::guide,
        run: |program, args, _| vega_history::run(program, args),
    },
    #[cfg(unix)]
    Builtin {
        name: "service",
        program: "vega-service",
        guide: vega_service::guide,
        run: |program, args, _| vega_service::run(program, args),
    },
];

pub enum Resolved<'a> {
    Builtin(&'a Builtin),
    Executable { path: PathBuf, overridden: bool },
}

pub struct Resolver<'a> {
    pub registry: &'a [Builtin],
    image: PathBuf,
}

/// Guide probes and regular invocations must use the same logical argv[0],
/// override diagnostic and recursion guard, including for a previous core.
pub fn plugin_command(name: &str, path: &Path, overridden: bool) -> Command {
    let mut command = Command::new(path);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.arg0(format!("vega-{name}"));
    }
    if overridden {
        eprintln!("vega: override {name}: {}", path.display());
        let active = env::var("VEGA_INTERNAL_PLUGIN_STACK").unwrap_or_default();
        command.env("VEGA_INTERNAL_PLUGIN_STACK", format!("{active}:{name}"));
    }
    command
}

impl vega_skills::Guides for Resolver<'_> {
    fn names(&self) -> BTreeSet<String> {
        self.names()
    }

    fn load(&self, name: &str) -> Result<Option<String>, String> {
        match self.resolve(name)? {
            Some(Resolved::Builtin(entry)) => Ok(Some((entry.guide)().into())),
            Some(Resolved::Executable { path, overridden }) => {
                vega_skills::probe(name, plugin_command(name, &path, overridden)).map(Some)
            }
            None => Ok(None),
        }
    }
}

/// XDG base directories and HOME must never resolve relative to a checkout.
pub(crate) fn absolute_env(name: &str) -> Option<PathBuf> {
    env::var_os(name)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
}

pub fn same_file(a: &Path, b: &Path) -> bool {
    same_file::is_same_file(a, b).unwrap_or(false)
}

impl<'a> Resolver<'a> {
    pub fn new(registry: &'a [Builtin]) -> Self {
        Self {
            registry,
            image: env::current_exe().unwrap_or_default(),
        }
    }

    pub fn names(&self) -> BTreeSet<String> {
        let mut names: BTreeSet<_> = vega_plugin::plugins()
            .into_iter()
            .filter(|n| self.foreign(n).is_some())
            .collect();
        names.extend(self.registry.iter().map(|b| b.name.to_owned()));
        names
    }

    fn foreign(&self, name: &str) -> Option<PathBuf> {
        vega_plugin::find_on_path_where(&format!("vega-{name}"), |p| !same_file(p, &self.image))
    }

    pub fn resolve(&self, name: &str) -> Result<Option<Resolved<'a>>, String> {
        if name.is_empty()
            || name.contains(['/', '\\', '\0', ':', '='])
            || matches!(name, "." | "..")
        {
            return Ok(None);
        }
        if env::var("VEGA_INTERNAL_PLUGIN_STACK")
            .unwrap_or_default()
            .split(':')
            .any(|n| n == name)
        {
            return Err(format!("recursive override for {name}; remove its override or stop delegating back to `vega {name}`"));
        }
        let key = format!(
            "VEGA_PLUGIN_{}",
            name.replace('-', "_").to_ascii_uppercase()
        );
        let target = match env::var_os(&key) {
            Some(path) => Some(PathBuf::from(path)),
            None => self.config_override(name)?,
        };
        if let Some(path) = target {
            if !path.is_absolute() || !executable(&path) || same_file(&path, &self.image) {
                return Err(format!("invalid override for {name}: {}; use an absolute executable other than the vega image or unset {key}", path.display()));
            }
            return Ok(Some(Resolved::Executable {
                path,
                overridden: true,
            }));
        }
        if let Some(builtin) = self.registry.iter().find(|b| b.name == name) {
            if let Some(path) = self.installed_target(builtin.program)? {
                if !same_file(&path, &self.image) {
                    return Ok(Some(Resolved::Executable {
                        path,
                        overridden: false,
                    }));
                }
            }
            return Ok(Some(Resolved::Builtin(builtin)));
        }
        if !self.registry.iter().any(|b| b.name == name) {
            for dir in env::split_paths(&env::var_os("PATH").unwrap_or_default()) {
                let public = dir.join(format!("vega-{name}"));
                if executable(&public) && !same_file(&public, &self.image) {
                    break;
                }
                if std::fs::read_link(&public)
                    .ok()
                    .is_some_and(|p| p.to_string_lossy().contains("vega/install/current/"))
                {
                    return Err(format!("broken generation: missing or non-executable {}; run `vega install rollback {name}` or restore the artifact then `vega install recover`", public.display()));
                }
            }
        }
        Ok(self
            .registry
            .iter()
            .find(|b| b.name == name)
            .map(Resolved::Builtin)
            .or_else(|| {
                self.foreign(name).map(|path| Resolved::Executable {
                    path,
                    overridden: false,
                })
            }))
    }

    /// Release selection is separate from developer overrides. A worktree image
    /// uses its compiled registry; installed images honor mixed-generation pins.
    fn installed_target(&self, program: &str) -> Result<Option<PathBuf>, String> {
        let Some(home) = absolute_env("HOME") else {
            return Ok(None);
        };
        let root = absolute_env("XDG_DATA_HOME")
            .unwrap_or_else(|| home.join(".local/share"))
            .join("vega/install");
        let physical = root.canonicalize().unwrap_or_else(|_| root.clone());
        if !self.image.starts_with(root.join("generations"))
            && !self.image.starts_with(physical.join("generations"))
            && !same_file(&self.image, &root.join("current/vega"))
        {
            return Ok(None);
        }
        let receipt = root.join("current/receipt.json");
        let selection: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&receipt).map_err(|e| {
                format!(
                    "broken generation: {}: {e}; run `vega install recover`",
                    receipt.display()
                )
            })?)
            .map_err(|e| format!("broken generation receipt {}: {e}", receipt.display()))?;
        let path = selection["entries"][program]["artifact"]
            .as_str()
            .ok_or_else(|| {
                format!("broken generation: no selection for {program}; run `vega install recover`")
            })?;
        let path = PathBuf::from(path);
        if !path.is_absolute() || !executable(&path) {
            return Err(format!("broken generation: missing or non-executable {}; restore the artifact or run `vega install rollback --all`", path.display()));
        }
        Ok(Some(path))
    }

    fn config_override(&self, name: &str) -> Result<Option<PathBuf>, String> {
        let config = absolute_env("XDG_CONFIG_HOME").or_else(|| {
            #[cfg(windows)]
            {
                absolute_env("APPDATA")
            }
            #[cfg(not(windows))]
            {
                absolute_env("HOME").map(|h| h.join(".config"))
            }
        });
        let Some(config) = config else {
            return Ok(None);
        };
        let path = config.join("vega/plugins.toml");
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(format!("cannot read {}: {e}", path.display())),
        };
        let config: serde_json::Value = toml_edit::de::from_str(&text)
            .map_err(|e| format!("invalid {}: {e}", path.display()))?;
        let table = config.get("plugins").and_then(|v| v.get("overrides"));
        if table.is_some_and(|v| !v.is_object()) {
            return Err(format!(
                "plugins.overrides in {} must be a table of absolute executable paths",
                path.display()
            ));
        }
        table
            .and_then(|v| v.get(name))
            .map(|v| {
                v.as_str().map(PathBuf::from).ok_or_else(|| {
                    format!(
                        "override for {name} in {} must be an absolute executable path",
                        path.display()
                    )
                })
            })
            .transpose()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[cfg(unix)]
    fn installed_registry_obeys_per_name_release_selection() {
        const CHILD: &str = "VEGA_RELEASE_RESOLVER_TEST_CHILD";
        if env::var_os(CHILD).is_none() {
            let home = tempfile::tempdir().unwrap();
            let out = std::process::Command::new(env::current_exe().unwrap())
                .args([
                    "--exact",
                    "resolver::tests::installed_registry_obeys_per_name_release_selection",
                    "--nocapture",
                ])
                .env_clear()
                .env(CHILD, "1")
                .env("HOME", home.path())
                .env("PATH", home.path())
                .env("XDG_DATA_HOME", home.path().join("data"))
                .env("XDG_CONFIG_HOME", home.path().join("config"))
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            return;
        }
        use std::os::unix::fs::PermissionsExt;
        let home = PathBuf::from(env::var_os("HOME").unwrap());
        let root = home.join("data/vega/install");
        let core = root.join("generations/new/vega");
        let previous = root.join("generations/old/vega-fixture");
        let worktree = home.join("worktree-core");
        for path in [&core, &previous, &worktree] {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "#!/bin/sh\nexit 0\n").unwrap();
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        std::fs::create_dir(root.join("current")).unwrap();
        let registry = [Builtin {
            name: "fixture",
            program: "vega-fixture",
            guide: || "guide",
            run: |_, _, _| ExitCode::SUCCESS,
        }];
        let installed = Resolver {
            registry: &registry,
            image: core.clone(),
        };
        let selection = |path: &Path| {
            std::fs::write(root.join("current/receipt.json"), serde_json::json!({"entries": {"vega": {"artifact": core}, "vega-fixture": {"artifact": path}}}).to_string()).unwrap()
        };
        selection(&core);
        assert!(matches!(
            installed.resolve("fixture").unwrap(),
            Some(Resolved::Builtin(_))
        ));
        selection(&previous);
        assert!(
            matches!(installed.resolve("fixture").unwrap(), Some(Resolved::Executable { path, overridden: false }) if path == previous)
        );
        std::fs::remove_file(&previous).unwrap();
        assert!(installed
            .resolve("fixture")
            .err()
            .unwrap()
            .contains("broken generation"));
        let development = Resolver {
            registry: &registry,
            image: worktree.clone(),
        };
        assert!(matches!(
            development.resolve("fixture").unwrap(),
            Some(Resolved::Builtin(_))
        ));
        env::set_var("VEGA_PLUGIN_FIXTURE", &worktree);
        assert!(
            matches!(installed.resolve("fixture").unwrap(), Some(Resolved::Executable { path, overridden: true }) if path == worktree)
        );
    }

    #[test]
    fn registry_has_unique_public_names_and_historical_programs() {
        let names: BTreeSet<_> = REGISTRY.iter().map(|b| b.name).collect();
        assert_eq!(names.len(), REGISTRY.len());
        for builtin in REGISTRY {
            assert_eq!(builtin.program, format!("vega-{}", builtin.name));
            vega_plugin::assert_guide((builtin.guide)(), builtin.name);
        }
    }
}
