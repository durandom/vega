use std::ffi::OsString;
use std::os::unix::process::ExitStatusExt;
use std::{env, process::Command, process::ExitCode};

const GUIDE: &str = include_str!("../SKILL.md");
// One self-contained backend travels both with this binary and panel scans over hc.
const BACKEND: &str = include_str!("../../../config/herdr-app/mods/vega-services/helper.py");

pub fn guide() -> &'static str {
    GUIDE
}

pub fn run(program: &str, args: Vec<OsString>) -> ExitCode {
    match args.as_slice() {
        [arg] if ["--version", "-v", "-V"].iter().any(|flag| arg == flag) => {
            println!("{program} {}", env!("VEGA_VERSION"));
            return ExitCode::SUCCESS;
        }
        [arg] if arg == "--skill" => {
            print!("{GUIDE}");
            return ExitCode::SUCCESS;
        }
        _ => {}
    }
    // Resolve once on the registering host, using the same identity as UAC labels.
    // Pass failures to the backend so argument validation/help still comes first.
    let mut project = String::new();
    let mut project_error = String::new();
    if args
        .iter()
        .find(|arg| *arg != "--json")
        .is_some_and(|arg| arg == "register")
        && !args.iter().any(|arg| arg == "--help")
    {
        match env::current_dir() {
            Ok(cwd) => {
                match vega_herdr::project::resolve_optional(&cwd, &vega_herdr::state::post_host()) {
                    Ok(Some(owner)) => project = owner.id.to_string(),
                    Ok(None) => {}
                    Err(error) => project_error = format!("{}; {}", error.message, error.hint),
                }
            }
            Err(error) => project_error = format!("Could not read registration cwd: {error}"),
        }
    }
    // Keep Python's parser, formatting and ownership of the terminal streams at
    // this command boundary. Environment additions apply only to the child.
    let result = Command::new("python3")
        .args(["-c", BACKEND, "cli"])
        .args(args)
        .env("VEGA_SERVICE_PROJECT", project)
        .env("VEGA_SERVICE_PROJECT_ERROR", project_error)
        .env("VEGA_SERVICE_BIN", env::current_exe().unwrap_or_default())
        .status();
    match result {
        Ok(status) => ExitCode::from(
            status
                .code()
                .unwrap_or_else(|| 128 + status.signal().unwrap_or(1)) as u8,
        ),
        Err(error) => {
            println!("error: python3 could not start ({error})\nhelp: install Python 3 and retry vega service ls");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn guide() {
        vega_plugin::assert_guide(super::GUIDE, "service");
    }
}
