use std::process::ExitCode;

const HELP: &str = include_str!("../help/tui.md");
const SKILL: &str = include_str!("../SKILL.md");

#[cfg(unix)]
mod attach;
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
    #[cfg(unix)]
    if let [flag, target, rest @ ..] = args.as_slice() {
        let observe = matches!(rest, [option] if option == "--observe");
        if flag == "--attach"
            && !target.is_empty()
            && !target.starts_with('-')
            && (rest.is_empty() || observe)
        {
            return match attach::run(target, observe) {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    println!("error: attach_unavailable\nmessage: {}\nhelp: check the terminal ID, local vegad and api.ui", serde_json::to_string(&model::clean(&e.to_string())).expect("error string"));
                    ExitCode::from(1)
                }
            };
        }
    }
    let host = match args.as_slice() {
        [] => None,
        [flag, host] if flag == "--host" && !host.is_empty() && !host.starts_with('-') => {
            Some(host.as_str())
        }
        _ => {
            println!("error: usage\nmessage: \"invalid arguments; valid flags: --host --attach --observe --help --skill --version\"\nhelp: \"vega tui [--host <label>] | --attach <terminal> [--observe]\"");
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
