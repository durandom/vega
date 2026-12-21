//! Explicit fleet network diagnostic; onboarding/component probes stay local.
use std::time::Duration;
use vega_herdr::mux::{self, Exec, Machine};
use vega_herdr::{cell, Failure};
use vega_registry::View;

pub fn mismatches(machines: &[Machine], view: &View) -> Result<Vec<(String, String)>, Failure> {
    let mut out = Vec::new();
    for machine in machines {
        let name = &machine.name;
        if name.is_empty() {
            return Err(Failure::new(
                "hc_bad_output",
                "hc machine entry has no name",
                "check hc --version",
            ));
        }
        if let Err(f) = view.check_hc_machine(name) {
            out.push((name.clone(), f.hint));
        }
    }
    Ok(out)
}

pub fn check() -> Result<bool, Failure> {
    let machines = mux::current()?.machines()?;
    if machines.is_empty() {
        println!("fleet: 0 hc machines configured");
        return Ok(true);
    }
    let mut ssh_ok = true;
    for machine in &machines {
        let name = &machine.name;
        // hc machine.exec creates no terminal and uses the remote user's HOME/config.
        match remote_auth(name) {
            Ok(rows) => ssh_ok &= crate::ssh_auth::print(name, &rows),
            Err(_) => {
                ssh_ok = false;
                println!("ssh_auth_{}[1]{{machine,host,state,next}}:\n  {},unknown,fail: remote probe unavailable,{}", vega_registry::token(name), cell(name), cell("check hc connectivity and python3/ssh on the target; rerun vega config infra --fleet"));
            }
        }
    }
    let view = vega_registry::read_blocking_cli(Duration::from_secs(3)).map_err(|why| {
        let hint = if why == vega_registry::INBOX_ONLY_OFF {
            "run it on an owner host (proteus, ganymede, io): an inbox-only host cannot read the registry"
        } else {
            "restore registry access and rerun vega config infra --fleet"
        };
        Failure::new(
            "registry_unavailable",
            format!("cannot check hc machine names: {why}"),
            hint,
        )
    })?;
    let gaps = mismatches(&machines, &view)?;
    println!(
        "fleet: {} hc machines, {} registry host mismatches",
        machines.len(),
        gaps.len()
    );
    if !gaps.is_empty() {
        println!("machine_hosts[{}]{{machine,next}}:", gaps.len());
        for (name, hint) in &gaps {
            println!("  {},{}", cell(name), cell(hint));
        }
    }
    Ok(gaps.is_empty() && ssh_ok)
}

fn remote_auth(name: &str) -> Result<Vec<crate::ssh_auth::Row>, Failure> {
    let output = mux::current()?.exec(
        Some(name),
        &Exec {
            argv: vec![
                "python3".into(),
                "-c".into(),
                crate::ssh_auth::SCRIPT.into(),
            ],
            timeout: Duration::from_secs(140),
            ..Default::default()
        },
    )?;
    remote_rows(&output)
}

fn remote_rows(output: &mux::ExecOutput) -> Result<Vec<crate::ssh_auth::Row>, Failure> {
    if output.code != Some(0) {
        return Err(Failure::new(
            "ssh_probe_unavailable",
            "remote SSH diagnostic unavailable",
            "check hc connectivity and python3/ssh on the target",
        ));
    }
    crate::ssh_auth::parse(&output.stdout)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn machine(name: &str) -> Machine {
        Machine {
            default_core_id: None,
            name: name.into(),
            target: String::new(),
            host: String::new(),
            via: false,
            state: String::new(),
        }
    }
    #[test]
    fn remote_auth_accepts_only_successful_exec_output() {
        let mut output = mux::ExecOutput {
            code: Some(0),
            signal: None,
            stdout: br#"[{"host":"github.com","state":"ok","ok":true}]"#.to_vec(),
            stderr: vec![],
            elapsed: Duration::ZERO,
            truncated: false,
            timed_out: false,
        };
        let rows = remote_rows(&output).unwrap();
        assert_eq!(rows[0].host, "github.com");
        assert!(rows[0].ok);
        output.code = Some(1);
        assert!(remote_rows(&output).is_err());
        output.code = Some(0);
        output.stdout = b"bad".to_vec();
        assert!(remote_rows(&output).is_err());
    }

    #[test]
    fn every_name_needs_its_own_registry_host_not_an_ssh_target() {
        let mut view = View::default();
        view.entries
            .insert(vega_registry::beat_key("io"), json!({"at":1}));
        view.entries
            .insert(vega_registry::beat_key("io_local"), json!({"at":1}));
        let machines = vec![
            Machine {
                target: "io-wsl".into(),
                ..machine("io")
            },
            Machine {
                host: "io".into(),
                target: "io".into(),
                ..machine("alias")
            },
            machine("io.local"),
        ];
        let gaps = mismatches(&machines, &view).unwrap();
        assert_eq!(gaps.len(), 2);
        assert_eq!(gaps[0].0, "alias");
        assert!(gaps[0].1.contains("hc machine rename alias <host>"));
        assert_eq!(gaps[1].0, "io.local");
        assert!(mismatches(&[machine("")], &view).is_err());
        assert!(mismatches(&[], &view).unwrap().is_empty());
    }

    #[test]
    fn inbox_only_machine_without_a_beat_is_not_a_mismatch() {
        let machines = vec![machine("puck"), machine("ghost")];
        let gaps = mismatches(&machines, &View::default()).unwrap();
        if std::env::var_os("VEGA_POST_INBOX_ONLY").is_none() {
            assert_eq!(gaps.len(), 1);
            assert_eq!(gaps[0].0, "ghost");
        }
    }
}
