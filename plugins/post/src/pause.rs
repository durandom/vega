//! Durable, local pane pauses. Registry agent fields advertise them to remote senders;
//! delivery always reads the local record, independently of broker/daemon lifetime.
use serde_json::{json, Value};
use std::{collections::BTreeMap, fs, path::PathBuf, time::Duration};
use vega_herdr::Failure;

pub const MAX: Duration = Duration::from_secs(2 * 60 * 60);

fn failure(e: impl std::fmt::Display) -> Failure {
    Failure::new(
        "pause_io",
        e.to_string(),
        "check the vega state directory permissions",
    )
}
fn file(pane: &str) -> Result<PathBuf, Failure> {
    vega_herdr::state::state_file_on(
        "post-pauses",
        Some(&crate::host()),
        crate::terminals::bare(pane),
    )
    .ok_or_else(|| failure("no state home"))
}
pub fn until(pane: &str) -> Option<u64> {
    let value: Value = serde_json::from_slice(&fs::read(file(pane).ok()?).ok()?).ok()?;
    active_until(&value)
}
pub fn active_until(value: &Value) -> Option<u64> {
    value["pause_until_ms"]
        .as_u64()
        .filter(|t| u128::from(*t) > crate::now_ms())
}
pub fn label(until: u64) -> String {
    // RFC3339 includes the date and timezone, unlike the usual short mail timestamp.
    time::OffsetDateTime::from_unix_timestamp_nanos(i128::from(until) * 1_000_000)
        .ok()
        .and_then(|t| {
            t.format(&time::format_description::well_known::Rfc3339)
                .ok()
        })
        .unwrap_or_else(|| until.to_string())
}
pub fn duration(s: &str) -> Result<Duration, Failure> {
    let bad = || {
        Failure::new(
            "usage",
            format!("invalid pause duration: {s}"),
            "use 1s through 2h, e.g. `vega post pause 30m`; longer pauses are refused",
        )
    };
    let unit = s.as_bytes().last().copied().ok_or_else(bad)?;
    let multiplier = match unit {
        b's' => 1,
        b'm' => 60,
        b'h' => 3600,
        _ => return Err(bad()),
    };
    let seconds = s[..s.len() - 1]
        .parse::<u64>()
        .ok()
        .and_then(|n| n.checked_mul(multiplier))
        .ok_or_else(bad)?;
    if seconds == 0 || seconds > MAX.as_secs() {
        return Err(bad());
    }
    Ok(Duration::from_secs(seconds))
}
pub fn annotate(entries: &mut BTreeMap<String, Value>) {
    for (key, value) in entries.iter_mut() {
        if key.split('.').nth(1) != Some("agent") {
            continue;
        }
        if let Some(pane) = value["pane"].as_str() {
            let deadline = until(pane);
            if let Some(deadline) = deadline {
                value["pause_until_ms"] = json!(deadline);
            }
        }
    }
}

/// Urgency is explicit or the standalone stop command (case insensitive).
pub fn urgent(now: bool, text: &str) -> bool {
    now || text.trim().eq_ignore_ascii_case("stop")
}

pub fn run(duration: Option<&str>, pane: Option<&str>) -> Result<(), Failure> {
    // Validate before resolving the caller or touching state.
    let duration = duration.map(self::duration).transpose()?;
    if crate::st::is_inbox_only(&crate::host()) {
        return Err(Failure::new(
            "unsupported_role",
            "inbox-only hosts deliver full local prompts without a stored pointer queue",
            "pause is supported on normal broker-backed hosts; use `vega post status` to check the host",
        ));
    }
    let pane = match pane {
        Some(p)
            if vega_herdr::pane::is_address(p) && crate::terminals::machine_host(p).is_none() =>
        {
            crate::terminals::bare(p).to_string()
        }
        Some(_) => {
            return Err(Failure::new(
                "usage",
                "--pane requires a local pane ID",
                "use --pane t7 or --pane w1:p2 on the pane's host",
            ))
        }
        None => crate::me()?.pane,
    };
    let deadline = duration.map(|d| (crate::now_ms() + d.as_millis()) as u64);
    let path = file(&pane)?;
    fs::create_dir_all(path.parent().expect("pause parent")).map_err(failure)?;
    let value = json!({"pane":pane,"pause_until_ms":deadline});
    let tmp = path.with_extension(format!("{}.tmp", nuid::next()));
    fs::write(&tmp, value.to_string()).map_err(failure)?;
    vega_herdr::platform::replace(&tmp, &path).map_err(failure)?;
    match deadline {
        Some(t) => println!("pause: {pane} paused until {}", label(t)),
        None => println!("pause: {pane} resumed (pending mail uses one pointer)"),
    }
    // Immediately advertise on an existing agent entry. Vegad refreshes this
    // projection from disk on reconciliation; local delivery never depends on it.
    let published = crate::runtime()?.block_on(async {
        let client = crate::connect("pause", None).await?;
        let key = vega_registry::agent_key(&crate::host(), &pane);
        let mut agent = vega_registry::get_one(&client, &key)
            .await
            .map_err(failure)?;
        if let Some(agent) = agent.as_mut() {
            agent["pause_until_ms"] = json!(deadline);
            vega_registry::bucket(&client)
                .await
                .map_err(failure)?
                .put(key, agent.to_string().into())
                .await
                .map_err(failure)?;
        }
        Ok::<_, Failure>(())
    });
    if let Err(e) = published {
        println!(
            "warning: pause saved locally; sender visibility awaits registry recovery ({})",
            e.code
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn duration_is_bounded_and_never_overflows() {
        for valid in ["1s", "30m", "120m", "2h", "7200s"] {
            assert!(duration(valid).is_ok(), "{valid}");
        }
        for bad in [
            "0s",
            "121m",
            "3h",
            "1d",
            "2",
            "",
            "é",
            "18446744073709551615h",
        ] {
            assert!(duration(bad).is_err(), "{bad}");
        }
    }
    #[test]
    fn expired_projection_is_inactive_and_stop_is_urgent() {
        assert_eq!(active_until(&json!({"pause_until_ms":1})), None);
        assert!(urgent(false, " STOP \n"));
        assert!(urgent(true, "anything"));
        assert!(!urgent(false, "please stop by later"));
    }
}
