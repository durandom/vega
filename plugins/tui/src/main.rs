use std::process::ExitCode;

const HELP: &str = include_str!("../help/tui.md");
const SKILL: &str = include_str!("../SKILL.md");

#[cfg(unix)]
mod model;
#[cfg(unix)]
mod network;
#[cfg(unix)]
mod screen;

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args().skip(1).collect();
    match args.as_slice() {
        [a] if ["-v", "-V", "--version"].contains(&a.as_str()) => {
            println!("{}", vega_build::version_line!());
            return ExitCode::SUCCESS;
        }
        [a] if a == "--skill" => {
            print!("{SKILL}");
            return ExitCode::SUCCESS;
        }
        _ if args.iter().any(|a| a == "--help" || a == "-h") => {
            print!("{HELP}");
            return ExitCode::SUCCESS;
        }
        _ => {}
    }
    let host = match args.as_slice() {
        [] => None,
        [flag, host] if flag == "--host" && !host.is_empty() && !host.starts_with('-') => {
            Some(host.as_str())
        }
        _ => {
            println!("error: usage\nmessage: \"invalid arguments; valid flags: --host --help --skill --version\"\nhelp: \"vega tui [--host <label>]\"");
            return ExitCode::from(2);
        }
    };
    #[cfg(unix)]
    {
        if let Err(e) = screen::run(host) {
            println!("error: tui_unavailable\nmessage: {}\nhelp: run vega tui in an interactive terminal", serde_json::to_string(&model::clean(&e.to_string())).expect("error string"));
            return ExitCode::from(1);
        }
    }
    #[cfg(not(unix))]
    {
        let _ = host;
        println!("error: unsupported\nmessage: vega tui requires Unix\nhelp: use vega tui on a Unix host");
        return ExitCode::from(1);
    }
    #[cfg(unix)]
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    #[test]
    fn guide() {
        vega_plugin::assert_guide(super::SKILL, "tui");
    }
}
