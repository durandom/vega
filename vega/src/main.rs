//! `vega` umbrella CLI (git plugin model).
//!
//! `vega api` is built in; other names run `vega-<name>` found on PATH.
//! Bare `vega` lists the plugins it can find.

mod api;
#[cfg(unix)]
mod generations;
mod resolver;
mod statusline;

use resolver::{Resolved, Resolver, REGISTRY};
use std::env;
#[cfg(unix)]
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, ExitCode};
use vega_plugin::PREFIX;

fn main() -> ExitCode {
    run(REGISTRY, env::args_os())
}

fn run(
    registry: &[resolver::Builtin],
    mut argv: impl Iterator<Item = std::ffi::OsString>,
) -> ExitCode {
    let invoked = argv.next().unwrap_or_default();
    #[cfg(windows)]
    let basename = std::path::Path::new(&invoked).file_stem();
    #[cfg(not(windows))]
    let basename = std::path::Path::new(&invoked).file_name();
    let basename = basename.and_then(|s| s.to_str()).unwrap_or_default();
    let alias = basename.strip_prefix(PREFIX);
    // Inspect argv[0] before current_exe resolves any compatibility symlink.
    if let Some(name) = alias {
        if !registry.iter().any(|b| b.name == name) {
            println!("error{{code,message,hint}}:");
            println!("  unknown_entry,no compiled entry for {basename},invoke `vega {name}` to resolve a foreign plugin");
            return ExitCode::from(2);
        }
    }
    let mut args = alias
        .map(std::ffi::OsString::from)
        .into_iter()
        .chain(argv)
        .peekable();
    let Some(name) = args.next() else {
        return home(registry);
    };
    let name = name.to_string_lossy().into_owned();

    match name.as_str() {
        "-v" | "-V" | "--version" => {
            println!("{}", vega_build::version_line!());
            return ExitCode::SUCCESS;
        }
        "help" if args.peek().is_some_and(|s| s == "api") => {
            args.next();
            return api::run(
                std::iter::once(std::ffi::OsString::from("help"))
                    .chain(args)
                    .collect(),
            );
        }
        "api" => return api::run(args.collect()),
        #[cfg(unix)]
        "install" => return generations::run(args.collect()),
        "-h" | "--help" | "help" => return home(registry),
        "--skill" => {
            // Removed without alias: each plugin has its own guide behind `vega skills`.
            println!("error{{code,message,hint}}:");
            println!("  removed,vega --skill is removed,run `vega skills` for the guide index");
            return ExitCode::from(2);
        }
        _ => {}
    }

    if name != "statusline"
        && env::var_os("HC_TERMINAL_ID").is_some_and(|v| !v.is_empty())
        && ["CLAUDE_CODE_SESSION_ID", "CODEX_THREAD_ID"]
            .iter()
            .any(|k| env::var_os(k).is_some_and(|v| !v.is_empty()))
    {
        let _ = vega_herdr::mux::current().map(|m| m.own());
    }

    let bin = format!("{PREFIX}{name}");
    let resolved = match Resolver::new(registry).resolve(&name) {
        Ok(result) => result,
        Err(error) => {
            println!("error{{code,message}}:");
            println!("  resolution_failed,{}", serde_json::json!(error));
            return ExitCode::from(1);
        }
    };
    if let Some(Resolved::Builtin(builtin)) = resolved {
        debug_assert_eq!(builtin.program, bin);
        let flags: Vec<_> = args.collect();
        if flags == ["--skill"] {
            print!("{}", (builtin.guide)());
            return ExitCode::SUCCESS;
        }
        return (builtin.run)(flags);
    }
    let Some(Resolved::Executable { path, overridden }) = resolved else {
        #[cfg(windows)]
        if name == "bd" {
            let flags: Vec<_> = args.collect();
            if flags.is_empty() || flags == ["status"] {
                println!("beads_sync: unsupported on Windows");
                return ExitCode::SUCCESS;
            }
            if flags == ["--json"] || flags == ["status", "--json"] || flags == ["--json", "status"]
            {
                println!(r#"{{"schema":1,"beads_sync":"unsupported","platform":"windows"}}"#);
                return ExitCode::SUCCESS;
            }
        }
        println!("error{{code,message,hint}}:");
        println!("  unknown_plugin,no {bin} on PATH,run `vega` to list plugins");
        return ExitCode::from(2);
    };

    let mut command = Command::new(&path);
    if overridden {
        eprintln!("vega: override {name}: {}", path.display());
        let active = env::var("VEGA_INTERNAL_PLUGIN_STACK").unwrap_or_default();
        command.env("VEGA_INTERNAL_PLUGIN_STACK", format!("{active}:{name}"));
    }
    if name == "janitor" {
        command.env("JANITOR_TERMINALS_CMD", "vega mux live --json");
    }
    #[cfg(unix)]
    let err = command.arg0(&bin).args(args).exec();
    #[cfg(windows)]
    let err = match command.args(args).status() {
        Ok(status) => std::process::exit(status.code().unwrap_or(1)),
        Err(err) => err,
    };
    println!("error{{code,message}}:");
    println!("  exec_failed,{}: {err}", path.display());
    ExitCode::from(1)
}

fn home(registry: &[resolver::Builtin]) -> ExitCode {
    let mut plugins = Resolver::new(registry).names();
    plugins.insert("api".into());
    println!("bin: {}", collapse_home(env::current_exe().ok()));
    println!("description: Vega: agent tools; built-in api and `vega-<name>` on PATH");
    println!("plugins[{}]:", plugins.len());
    for p in &plugins {
        println!("  {p}");
    }
    println!("help: run `vega <plugin>` for its live view, `vega <plugin> --help` for reference, `vega skills` for the agent guides");
    ExitCode::SUCCESS
}

pub(crate) fn collapse_home(path: Option<PathBuf>) -> String {
    let Some(path) = path else {
        return "unknown".into();
    };
    let s = path.display().to_string();
    match env::var("HOME") {
        Ok(home) if s.starts_with(&home) => format!("~{}", &s[home.len()..]),
        _ => s,
    }
}

#[cfg(all(test, unix))]
mod dispatch_tests {
    use super::*;
    use std::ffi::{OsStr, OsString};
    use std::os::unix::ffi::OsStrExt;
    const FIXTURE: &[resolver::Builtin] = &[resolver::Builtin {
        name: "fixture",
        program: "vega-fixture",
        guide: || "fixture guide\n",
        run: |args| {
            assert_eq!(
                args,
                [
                    OsString::from("--"),
                    OsStr::from_bytes(b"byte\xff").to_owned()
                ]
            );
            ExitCode::from(23)
        },
    }];
    #[test]
    fn registered_basename_and_umbrella_resolve_the_same_entry_before_path() {
        if env::var_os("VEGA_RESOLVER_TEST_CHILD").is_none() {
            let home = tempfile::tempdir().unwrap();
            // A stale foreign entry must lose to a compiled entry.
            std::fs::write(home.path().join("vega-fixture"), "#!/bin/sh\nexit 99\n").unwrap();
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(
                home.path().join("vega-fixture"),
                std::fs::Permissions::from_mode(0o755),
            )
            .unwrap();
            let out = Command::new(env::current_exe().unwrap())
                .args(["--exact", "dispatch_tests::registered_basename_and_umbrella_resolve_the_same_entry_before_path", "--nocapture"])
                .env_clear().env("HOME", home.path()).env("XDG_CONFIG_HOME", home.path())
                .env("XDG_STATE_HOME", home.path()).env("PATH", home.path())
                .env("VEGA_RESOLVER_TEST_CHILD", "1").output().unwrap();
            assert!(
                out.status.success(),
                "{} {}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            return;
        }
        let flags = [
            OsString::from("--"),
            OsStr::from_bytes(b"byte\xff").to_owned(),
        ];
        let umbrella = [OsString::from("vega"), OsString::from("fixture")]
            .into_iter()
            .chain(flags.clone());
        let alias = [OsString::from("/some/link/vega-fixture")]
            .into_iter()
            .chain(flags);
        assert_eq!(run(FIXTURE, umbrella), ExitCode::from(23));
        assert_eq!(run(FIXTURE, alias), ExitCode::from(23));
        let home = PathBuf::from(env::var_os("HOME").unwrap());
        let overridden = home.join("replacement");
        std::fs::write(&overridden, "#!/bin/sh\nexit 0\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&overridden, std::fs::Permissions::from_mode(0o755)).unwrap();
        env::set_var("VEGA_PLUGIN_FIXTURE", &overridden);
        assert!(
            matches!(Resolver::new(FIXTURE).resolve("fixture").unwrap(), Some(Resolved::Executable { path, overridden: true }) if path == overridden)
        );
    }
}
