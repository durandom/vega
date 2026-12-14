//! `vega` umbrella CLI (git plugin model).
//!
//! `vega api` is built in; other names run `vega-<name>` found on PATH.
//! Bare `vega` lists the plugins it can find.

mod api;

use std::env;
#[cfg(unix)]
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, ExitCode};
use vega_plugin::{find_on_path, plugins, PREFIX};

fn main() -> ExitCode {
    let mut args = env::args_os().skip(1).peekable();
    let Some(name) = args.next() else {
        return home();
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
        "-h" | "--help" | "help" => return home(),
        "--skill" => {
            // Removed without alias: each plugin has its own guide behind `vega skills`.
            println!("error{{code,message,hint}}:");
            println!("  removed,vega --skill is removed,run `vega skills` for the guide index");
            return ExitCode::from(2);
        }
        _ => {}
    }

    if env::var_os("HC_TERMINAL_ID").is_some_and(|v| !v.is_empty())
        && ["CLAUDE_CODE_SESSION_ID", "CODEX_THREAD_ID"]
            .iter()
            .any(|k| env::var_os(k).is_some_and(|v| !v.is_empty()))
    {
        let _ = vega_herdr::mux::current().map(|m| m.own());
    }

    let bin = format!("{PREFIX}{name}");
    let Some(path) = find_on_path(&bin) else {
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

fn home() -> ExitCode {
    let mut plugins = plugins();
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

fn collapse_home(path: Option<PathBuf>) -> String {
    let Some(path) = path else {
        return "unknown".into();
    };
    let s = path.display().to_string();
    match env::var("HOME") {
        Ok(home) if s.starts_with(&home) => format!("~{}", &s[home.len()..]),
        _ => s,
    }
}
