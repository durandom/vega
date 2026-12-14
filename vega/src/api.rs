use clap::{Parser, Subcommand};
use serde_json::{json, Value};
use std::ffi::OsString;
use std::process::ExitCode;

#[derive(Parser)]
#[command(name = "vega api", about = "Call the local vegad API", after_help = include_str!("../help/api.md"))]
struct Args {
    #[command(subcommand)]
    command: Operation,
}
#[derive(Subcommand)]
enum Operation {
    /// Call one method. Print its result as one JSON line.
    Call {
        method: String,
        /// An object, default: {}.
        json: Option<String>,
    },
    /// Subscribe, print snapshot and events, reconnect after a disconnect.
    Watch { method: String },
}

pub fn run(args: Vec<OsString>) -> ExitCode {
    let args = match Args::try_parse_from(std::iter::once(OsString::from("vega api")).chain(args)) {
        Ok(args) => args,
        Err(e) if e.use_stderr() => {
            return error("usage", &e.to_string(), "run `vega api --help`", 2)
        }
        Err(e) => {
            print!("{e}");
            return ExitCode::SUCCESS;
        }
    };
    let (method, params, watching) = match args.command {
        Operation::Call {
            method,
            json: input,
        } => {
            let params: Value = match input
                .as_deref()
                .map_or_else(|| Ok(json!({})), serde_json::from_str)
            {
                Ok(v) if v.is_object() => v,
                _ => {
                    return error(
                        "usage",
                        "params must be a JSON object",
                        "vega api call hello '{}'",
                        2,
                    )
                }
            };
            (method, params, false)
        }
        Operation::Watch { method } => {
            if !["inventory.watch", "attention.watch", "notes.watch"].contains(&method.as_str()) {
                return error(
                    "usage",
                    "unsupported watch method",
                    "vega api watch inventory.watch|attention.watch|notes.watch",
                    2,
                );
            }
            (method, json!({}), true)
        }
    };
    execute(&method, params, watching)
}

fn error(code: &str, message: &str, hint: &str, status: u8) -> ExitCode {
    println!(
        "{}",
        json!({"error": {"code": code, "message": message, "hint": hint}})
    );
    ExitCode::from(status)
}

#[cfg(not(unix))]
fn execute(_: &str, _: Value, _: bool) -> ExitCode {
    error(
        "unsupported",
        "vegad API transport is not available on this platform",
        "use vega post relay status",
        1,
    )
}

#[cfg(unix)]
fn execute(method: &str, params: Value, watching: bool) -> ExitCode {
    let path = match vega_api::endpoint() {
        Ok(path) => path,
        Err(e) => {
            return error(
                "api_unavailable",
                &e.to_string(),
                "set XDG_STATE_HOME or HOME",
                1,
            )
        }
    };
    let mut connected = false;
    let mut backoff = std::time::Duration::from_millis(100);
    loop {
        let result = (|| -> std::io::Result<()> {
            let mut client = vega_api::Client::connect(&path)?;
            let reply = client.call(method, params.clone())?;
            if watching {
                println!("{}", json!({"id": 2, "result": reply}));
            } else {
                println!("{reply}");
            }
            connected = true;
            backoff = std::time::Duration::from_millis(100);
            if watching {
                loop {
                    println!("{}", serde_json::to_string(&client.event()?)?);
                }
            }
            Ok(())
        })();
        match result {
            Ok(()) => return ExitCode::SUCCESS,
            Err(e) if !watching || !connected => {
                if let Some(api_error) = e
                    .get_ref()
                    .and_then(|e| e.downcast_ref::<vega_api::ApiError>())
                {
                    return error(&api_error.code, &api_error.message, &api_error.hint, 1);
                }
                return error(
                    "api_unavailable",
                    &e.to_string(),
                    "check `vega post relay status`",
                    1,
                );
            }
            Err(e) => eprintln!("vegad API disconnected: {e}; reconnecting"),
        }
        std::thread::sleep(backoff);
        backoff = (backoff * 2).min(std::time::Duration::from_secs(5));
    }
}
