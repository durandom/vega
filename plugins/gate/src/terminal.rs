//! Gate terminal identity; stale context is an error, not absence.
use vega_herdr::mux::{self, Terminal, TerminalId};
use vega_herdr::pane::Backend;

/// Reviewer authorization still requires an explicit terminal ID.
pub fn own() -> Result<Option<(Backend, String)>, String> {
    identity(false)
}

pub fn author() -> Result<Option<(Backend, String)>, String> {
    identity(true)
}

fn identity(discover: bool) -> Result<Option<(Backend, String)>, String> {
    require_native_lineage().map_err(|f| format!("{}: {}; {}", f.code, f.message, f.hint))?;
    let explicit = std::env::var_os("HC_TERMINAL_ID").is_some_and(|id| !id.is_empty());
    if !explicit && !discover {
        return Ok(None);
    }
    let id = mux::current()
        .and_then(|mux| mux.agent_caller())
        .map_err(|e| e.message)?;
    match id {
        Some(id) => Ok(Some((Backend::Hc, id.address()))),
        None if explicit => Err("no terminal hosts this process".into()),
        None => Ok(None),
    }
}

pub fn get(pane: &str) -> Result<Terminal, String> {
    mux::current()
        .and_then(|mux| mux.resolve(pane, None))
        .map_err(|e| e.message)
}

pub fn id(pane: &str) -> Option<TerminalId> {
    TerminalId::parse(pane)
}

/// Gate's persisted reviewer identity still requires native terminal lineage.
fn require_native_lineage() -> Result<(), vega_herdr::Failure> {
    let mux = mux::current()?;
    if !mux.caps().native_parent {
        return Err(vega_herdr::Failure::new(
            "mux_unsupported",
            "gate reviewer identity requires native terminal lineage",
            "run the gate on an hc host; use direct vega mux spawn for a Rex task",
        ));
    }
    Ok(())
}

#[cfg(test)]
#[path = "../../../crates/vega-herdr/tests/fixtures/rex/cli.rs"]
mod fixture;

#[cfg(test)]
mod rex_test {
    #[test]
    fn rex_gate_refuses_before_launch_or_automatic_input() {
        const CHILD: &str = "VEGA_REX_GATE_TEST";
        if std::env::var_os(CHILD).is_some() {
            assert_eq!(
                super::require_native_lineage().unwrap_err().code,
                "mux_unsupported"
            );
            assert!(super::own()
                .unwrap_err()
                .contains("use direct vega mux spawn"));
            return;
        }
        let f = super::fixture::Fixture::new();
        let o = f
            .command(std::env::current_exe().unwrap().to_str().unwrap())
            .args([
                "--exact",
                "terminal::rex_test::rex_gate_refuses_before_launch_or_automatic_input",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .output()
            .unwrap();
        assert!(
            o.status.success(),
            "{}{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        );
        f.assert_no_input();
        assert!(f.requests().is_empty());
    }
}
