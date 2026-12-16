//! Every CLI talks only to the account's local server. No auto-start or inherited target.
use super::*;
use std::{
    io::{Seek, Write},
    process::{Command, Stdio},
    time::Instant,
};

#[derive(Clone, Copy)]
pub(super) struct Deadline(Instant);
impl Deadline {
    pub fn new(timeout: Duration) -> Self {
        Self(Instant::now() + timeout)
    }
    pub fn left(self) -> Result<Duration, Failure> {
        self.0
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
            .ok_or_else(timeout)
    }
}
pub(super) fn timeout() -> Failure {
    Failure::new(
        "rex_timeout",
        "Rex request deadline expired",
        "check the owner's mux availability and retry reads",
    )
}
pub(super) fn command(deadline: Deadline) -> Result<Command, Failure> {
    let mut cmd = Command::new("rex");
    cmd.args([
        "--autostart=false",
        "--color=never",
        "--timeout",
        &format!("{}ms", deadline.left()?.as_millis().max(1)),
    ]);
    cmd.env("REX_AUTOSTART", "0");
    for key in [
        "REX_SERVER",
        "REX_BLOCK",
        "REX_SESSION",
        "REX_CLIENT",
        "REX_WINDOW",
    ] {
        cmd.env_remove(key);
    }
    Ok(cmd)
}
pub(super) fn io_error(e: std::io::Error) -> Failure {
    Failure::new(
        if e.kind() == std::io::ErrorKind::NotFound {
            "rex_not_found"
        } else {
            "rex_unavailable"
        },
        format!("cannot reach the local Rex CLI: {e}"),
        "make Rex available to the owner's login service",
    )
}
fn run(mut cmd: Command, input: &[u8], deadline: Deadline) -> Result<Value, Failure> {
    let mut file = tempfile::tempfile().map_err(io_error)?;
    file.write_all(input).map_err(io_error)?;
    file.rewind().map_err(io_error)?;
    let out = crate::output_with_stdin_within(&mut cmd, deadline.left()?, Stdio::from(file))
        .map_err(io_error)?
        .ok_or_else(timeout)?;
    if !out.status.success() {
        // Rex CLI error statuses (child statuses are never run through this path).
        return Err(Failure::new(
            match out.status.code() {
                Some(3) => "rex_resource_not_found",
                Some(4) => "rex_unsupported",
                Some(5) => "rex_timeout",
                _ => "rex_unavailable",
            },
            "local Rex request failed",
            "check the owner's Rex connection; inspect the terminal before retrying input",
        ));
    }
    serde_json::from_slice(&out.stdout).map_err(|_| bad("Rex returned invalid JSON"))
}
pub(super) fn call(method: &str, params: Value, deadline: Deadline) -> Result<Value, Failure> {
    let mut cmd = command(deadline)?;
    cmd.args(["api", "call", method, "-"]);
    run(
        cmd,
        &serde_json::to_vec(&params).map_err(|_| bad("invalid request"))?,
        deadline,
    )
}
fn lua(v: &Value) -> String {
    match v {
        Value::String(s) => format!(
            "\"{}\"",
            s.bytes().map(|b| format!("\\{b:03}")).collect::<String>()
        ),
        Value::Object(m) => format!(
            "{{{}}}",
            m.iter()
                .map(|(k, v)| format!("[{}]={}", lua(&Value::String(k.clone())), lua(v)))
                .collect::<Vec<_>>()
                .join(",")
        ),
        Value::Array(a) => format!(
            "{{{}}}",
            a.iter()
                .enumerate()
                .map(|(i, v)| format!("[{}]={}", i + 1, lua(v)))
                .collect::<Vec<_>>()
                .join(",")
        ),
        Value::Null => "nil".into(),
        _ => v.to_string(),
    }
}
fn proof(identity: &Identity) -> String {
    format!("local owner = rex.call(\"server.status\", {{}})\nassert(owner.instance_id == {} and owner.host_id == {})\n", lua(&json!(identity.instance)), lua(&json!(identity.host)))
}
fn script(script: String, deadline: Deadline) -> Result<Value, Failure> {
    let mut cmd = command(deadline)?;
    cmd.args(["do", "-", "--json"]);
    run(cmd, script.as_bytes(), deadline)
}
/// A mutation must use the exact server incarnation whose terminal was inspected.
pub(super) fn mutation(
    method: &str,
    params: Value,
    identity: &Identity,
    deadline: Deadline,
) -> Result<Value, Failure> {
    let mut code = proof(identity);
    code.push_str(&format!(
        "return rex.call(\"{method}\", {})\n",
        lua(&params)
    ));
    script(code, deadline)
}
/// Use one connection for ordered input, with no replay on an uncertain reply.
pub(super) fn input(
    events: &[Value],
    identity: &Identity,
    deadline: Deadline,
) -> Result<(), Failure> {
    let mut code = proof(identity);
    for event in events {
        code.push_str(&format!("rex.call(\"block.event\", {})\n", lua(event)));
    }
    code.push_str("return {}\n");
    script(code, deadline).map(|_| ())
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Identity {
    pub host: String,
    pub instance: String,
}
impl Identity {
    pub fn read(deadline: Deadline) -> Result<Self, Failure> {
        let v = call("server.version", json!({}), deadline)?;
        let max = v["api_revision"].as_u64().unwrap_or(0);
        let min = v["api_min_revision"].as_u64().unwrap_or(0);
        if min > 31 || max < 31 {
            return Err(Failure::new(
                "rex_unsupported",
                "Rex API revision 31 is required",
                "use a compatible Rex server on the owner",
            ));
        }
        let v = call("server.status", json!({}), deadline)?;
        Ok(Self {
            host: string(&v, "host_id")?.into(),
            instance: string(&v, "instance_id")?.into(),
        })
    }
}

#[cfg(all(test, unix))]
#[path = "../../../tests/fixtures/rex/cli.rs"]
mod fixture;

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn rex_calls_enforce_their_deadlines() {
        const CHILD: &str = "VEGA_REX_DEADLINE_METHOD";
        if let Ok(method) = std::env::var(CHILD) {
            let params = match method.as_str() {
                "server.version" => json!({}),
                "session.describe_block" => {
                    json!({"session_id":"session:32345678-1234-1234-1234-123456789abc","block_id":fixture::BLOCK.trim_start_matches("rex:")})
                }
                _ => {
                    json!({"session_id":"session:32345678-1234-1234-1234-123456789abc","block_id":fixture::BLOCK.trim_start_matches("rex:"),"args":{}})
                }
            };
            // Call the slow method directly. A get() deadline could expire
            // in preceding identity/resolve calls without ever reaching it.
            let start = Instant::now();
            assert!(
                call(&method, params, Deadline::new(Duration::from_millis(150)))
                    .unwrap_err()
                    .is_timeout()
            );
            assert!(start.elapsed() < Duration::from_secs(1));
            return;
        }
        for method in [
            "server.version",
            "session.describe_block",
            "com.superlogical.terminal.process",
        ] {
            let f = fixture::Fixture::new();
            f.control(json!({"slow_method":method}));
            let out = f
                .command(std::env::current_exe().unwrap().to_str().unwrap())
                .args([
                    "--exact",
                    "mux::rex::transport::tests::rex_calls_enforce_their_deadlines",
                    "--nocapture",
                ])
                .env(CHILD, method)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{method}: {}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
        }
    }
}
