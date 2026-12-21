//! Explicit UAC review receipts. This command never claims or launches work.
use super::*;
use serde_json::json;
use vega_herdr::steering::guard;

const HELP: &str = include_str!("../help/dispatch.md");
fn usage() -> Failure {
    Failure::new(
        "usage",
        "invalid dispatch arguments",
        "vega uac dispatch --help",
    )
}
pub fn run(args: &[String]) -> Result<(), Failure> {
    if args.iter().any(|a| matches!(a.as_str(), "--help" | "-h")) {
        print!("{HELP}");
        return Ok(());
    }
    let json_output = args.iter().any(|a| a == "--json");
    let args: Vec<_> = args
        .iter()
        .filter(|a| a.as_str() != "--json")
        .map(String::as_str)
        .collect();
    let (method, mut params) = parse(&args)?;
    let cwd = env::current_dir()
        .map_err(|e| Failure::new("no_cwd", e.to_string(), "run in the owner checkout"))?;
    let project = vega_herdr::project::resolve(&cwd, &st::post_host())?
        .id
        .to_string();
    let settings = vega_herdr::steering::settings(&project).map_err(|e| {
        Failure::new(
            "steering_unavailable",
            e.to_string(),
            "inspect vega/steering.toml",
        )
    })?;
    if settings.owner != st::post_host() {
        return Err(Failure::new(
            "steering_unavailable",
            "run dispatch on its configured owner host",
            "inspect Work's owner and steering.toml",
        ));
    }
    params["project"] = json!(project);
    if method != "steering.dispatch" {
        params["caller"] = guard::caller()?;
    }
    let value = guard::call(&settings.owner, method, params)?;
    if json_output {
        println!("{value}");
        return Ok(());
    }
    if method == "steering.ack" {
        println!(
            "ack: {}\nreplay: {}",
            cell(value["ack"]["action"].as_str().unwrap_or("unknown")),
            value["replay"]
        );
        if let Some(id) = value["ack"]["dispatch"].as_str() {
            println!("dispatch: {}", cell(id));
            println!("help: claim the bead as UAC, then vega mux spawn --dispatch {id} --bead ID with the reserved tier and your lane/worktree/brief");
        } else {
            println!(
                "reason: {}",
                cell(value["ack"]["reason"].as_str().unwrap_or("unknown"))
            );
        }
    } else {
        print_view(&value);
    }
    Ok(())
}
fn parse(args: &[&str]) -> Result<(&'static str, Value), Failure> {
    let parsed = match args {
        [] => ("steering.dispatch", json!({})),
        ["stop", reason] | ["reset", reason] if !reason.trim().is_empty() => {
            let method = if args[0] == "stop" {
                "steering.stop"
            } else {
                "steering.reset"
            };
            (method, json!({"reason":reason}))
        }
        ["ack", sequence, revision, rest @ ..] => {
            let sequence = sequence
                .parse::<i64>()
                .ok()
                .filter(|s| *s > 0)
                .ok_or_else(usage)?;
            if revision.is_empty() || rest.len() % 2 != 0 {
                return Err(usage());
            }
            let mut action = None;
            let mut bead = None;
            let mut tier = None;
            let mut reason = None;
            for pair in rest.chunks_exact(2) {
                let slot = match pair[0] {
                    "--action" => &mut action,
                    "--bead" => &mut bead,
                    "--tier" => &mut tier,
                    "--reason" => &mut reason,
                    _ => return Err(usage()),
                };
                if slot.replace(pair[1]).is_some() || pair[1].trim().is_empty() {
                    return Err(usage());
                }
            }
            if !matches!(
                (action, bead, tier, reason),
                (
                    Some("start"),
                    Some(_),
                    Some("budget" | "balanced" | "flagship"),
                    None
                ) | (Some("refuse"), None, None, Some(_))
            ) {
                return Err(usage());
            }
            (
                "steering.ack",
                json!({"sequence":sequence,"revision":revision,"ack":{"action":action,"bead":bead,"tier":tier,"reason":reason,"dispatch":null}}),
            )
        }
        _ => return Err(usage()),
    };
    Ok(parsed)
}
pub fn status(project: &str) -> Option<Value> {
    let settings = vega_herdr::steering::settings(project).ok()?;
    if settings.owner != st::post_host() {
        return None;
    }
    Some(
        match guard::call(
            &settings.owner,
            "steering.dispatch",
            json!({"project":project}),
        ) {
            Ok(value) => value,
            Err(e) => json!({"error":e.message}),
        },
    )
}
pub fn print_view(value: &Value) {
    if let Some(reason) = value["stopped"].as_str() {
        println!("automation: stopped ({})", cell(reason));
    }
    if let Some(request) = value.get("request").filter(|r| !r.is_null()) {
        println!("dispatch: sequence {} revision {}\ncandidates: {}\nreview: {}\ndelivery: {}\nmissing_ack: {}",
            request["sequence"],cell(request["revision"].as_str().unwrap_or("unknown")),
            request["candidates"].as_array().into_iter().flatten().filter_map(Value::as_str).collect::<Vec<_>>().join(", "),
            request["reasons"].as_array().into_iter().flatten().filter_map(Value::as_str).collect::<Vec<_>>().join("; "),
            request["delivery"],request["missing_ack"]);
        println!("help: reread the authoritative ticket, then vega uac dispatch ack <sequence> <revision> --action start --bead ID --tier T, or --action refuse --reason TEXT");
    } else {
        println!("dispatch: no pending review request");
    }
    println!("automatic_starts_today: {}", value["starts_today"]);
    if let Some(dispatches) = value["dispatches"].as_array() {
        for d in dispatches
            .iter()
            .filter(|d| !matches!(d["phase"].as_str(), Some("landed" | "not_started")))
        {
            println!(
                "reservation: {} {} {} pane={} branch={}",
                cell(d["id"].as_str().unwrap_or("unknown")),
                cell(d["bead"].as_str().unwrap_or("unknown")),
                cell(d["phase"].as_str().unwrap_or("unknown")),
                cell(d["pane"].as_str().unwrap_or("unknown")),
                cell(d["branch"].as_str().unwrap_or("unknown"))
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dispatch_arguments_reject_ambiguous_or_incomplete_acknowledgments() {
        assert_eq!(parse(&[]).unwrap().0, "steering.dispatch");
        assert!(parse(&[
            "ack", "1", "r", "--action", "start", "--bead", "a", "--tier", "balanced"
        ])
        .is_ok());
        assert!(parse(&["ack", "1", "r", "--action", "refuse", "--reason", "reviewed"]).is_ok());
        for args in [
            vec!["ack"],
            vec!["ack", "0", "r", "--action", "refuse", "--reason", "why"],
            vec!["ack", "1", "r", "--action", "start", "--bead", "a"],
            vec!["ack", "1", "r", "--action", "refuse", "--reason", ""],
            vec![
                "ack", "1", "r", "--action", "start", "--bead", "a", "--tier", "balanced",
                "--reason", "why",
            ],
            vec![
                "ack", "1", "r", "--action", "start", "--bead", "a", "--tier", "balanced",
                "--tier", "budget",
            ],
            vec!["reset"],
            vec!["stop", ""],
        ] {
            assert!(parse(&args).is_err(), "{args:?}");
        }
    }
}
