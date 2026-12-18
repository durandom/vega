//! Explicit host-local authorization, independent of inherited agent trust.
use super::*;
use serde::Deserialize;
use sha2::{Digest, Sha256};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Policy {
    roots: Vec<String>,
}

/// Canonical paths and component boundaries prevent sibling-prefix and symlink escapes.
/// Missing, malformed and relative roots grant nothing. Only `~` and `~/` expand.
pub(super) fn root(file: &Path, top: &str, home: Option<&Path>) -> Option<String> {
    let policy: Policy = toml_edit::de::from_str(&fs::read_to_string(file).ok()?).ok()?;
    let top = fs::canonicalize(top).ok()?;
    policy.roots.into_iter().find_map(|root| {
        let path = if root == "~" {
            home?.to_path_buf()
        } else if let Some(rest) = root.strip_prefix("~/") {
            home?.join(rest)
        } else {
            PathBuf::from(root)
        };
        if !path.is_absolute() {
            return None;
        }
        let path = fs::canonicalize(path).ok()?;
        top.starts_with(&path)
            .then(|| path.to_string_lossy().into_owned())
    })
}

/// Re-read under the existing lock, preserve explicit distrust and disabled hooks,
/// and replace atomically. Hook keys name the actual checkout, even when Codex's
/// project trust key names the common repository instead.
pub(super) fn codex(file: &Path, repo: &Repo) -> Result<String, String> {
    if let Some(parent) = file.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let _lock = Lock::take(&with_suffix(file, ".vega.lock")).map_err(|e| e.to_string())?;
    let original = match fs::read_to_string(file) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e.to_string()),
    };
    let mut doc: toml_edit::DocumentMut =
        original.parse().map_err(|e| format!("unreadable: {e}"))?;
    for path in [repo.codex_key(), &repo.dir, &repo.top] {
        if project(&doc, path).is_some_and(|p| {
            p.get("trust_level").and_then(toml_edit::Item::as_str) == Some("untrusted")
        }) {
            return Err("explicitly untrusted; kept".into());
        }
    }
    let key = project_key(&doc, repo.codex_key());
    for path in [vec!["projects", &key], vec!["hooks", "state"]] {
        let mut item = doc.as_item();
        for part in path {
            match item.get(part) {
                Some(next) if next.as_table_like().is_some() => item = next,
                Some(_) => return Err("unexpected config shape".into()),
                None => break,
            }
        }
    }
    ensure_tables(doc.as_item_mut(), &["projects", &key]);
    doc["projects"][&key]["trust_level"] = toml_edit::value("trusted");
    let hooks = current_hooks(Path::new(&repo.top))?;
    for (key, hash) in &hooks {
        if doc
            .get("hooks")
            .and_then(|h| h.get("state"))
            .and_then(|s| s.get(key))
            .is_some_and(|s| s.as_table_like().is_none())
        {
            return Err("unexpected hook state shape".into());
        }
        ensure_tables(doc.as_item_mut(), &["hooks", "state", key]);
        doc["hooks"]["state"][key]["trusted_hash"] = toml_edit::value(hash);
    }
    let text = doc.to_string();
    if text != original {
        let tmp = with_suffix(file, &format!(".tmp.vega.{}", std::process::id()));
        write_new(&tmp, text.as_bytes())
            .and_then(|()| crate::platform::replace(&tmp, file))
            .map_err(|e| {
                let _ = fs::remove_file(&tmp);
                e.to_string()
            })?;
    }
    Ok(format!(", {} current hook approvals", hooks.len()))
}

fn ensure_tables(item: &mut toml_edit::Item, path: &[&str]) {
    if let Some((head, tail)) = path.split_first() {
        if item.get(head).is_none() {
            let mut table = toml_edit::Table::new();
            table.set_implicit(!tail.is_empty());
            item[head] = toml_edit::Item::Table(table);
        }
        ensure_tables(&mut item[head], tail);
    }
}

fn project_key(doc: &toml_edit::DocumentMut, path: &str) -> String {
    doc.get("projects")
        .and_then(toml_edit::Item::as_table_like)
        .and_then(|projects| {
            projects.iter().find_map(|(key, _)| {
                #[cfg(windows)]
                let matches = real(key) == real(path);
                #[cfg(not(windows))]
                let matches = key == path;
                matches.then(|| key.to_owned())
            })
        })
        .unwrap_or_else(|| path.to_owned())
}

fn project<'a>(doc: &'a toml_edit::DocumentMut, path: &str) -> Option<&'a toml_edit::Item> {
    doc.get("projects")?.get(project_key(doc, path))
}

/// Codex 0.162–0.172 declaration fingerprint: normalized single handler + event
/// and effective matcher, encoded as sorted JSON after dropping absent TOML fields.
/// Upstream: codex-rs/hooks/src/engine/discovery.rs::hook_hash and
/// codex-rs/config/src/fingerprint.rs::version_for_toml (openai/codex).
/// This approves declarations, not the contents of scripts they invoke.
fn current_hooks(top: &Path) -> Result<Vec<(String, String)>, String> {
    // Separate components keep the key native on Windows, including verbatim paths.
    let path = top.join(".codex").join("hooks.json");
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e.to_string()),
    };
    let file: HooksFile =
        serde_json::from_str(&text).map_err(|e| format!("hooks unreadable: {e}"))?;
    let mut out = Vec::new();
    for (event, groups) in file.hooks {
        let Some(label) = event_label(&event) else {
            continue;
        };
        for (i, group) in groups.into_iter().enumerate() {
            for (j, handler) in group.hooks.into_iter().enumerate() {
                let Some(handler) = normalize(label, handler) else {
                    continue;
                };
                let mut identity = json!({"event_name": label, "hooks": [handler]});
                if !matches!(
                    label,
                    "stop"
                        | "user_prompt_submit"
                        | "interrupt"
                        | "pre_model_request"
                        | "post_model_request"
                ) {
                    if let Some(matcher) = &group.matcher {
                        identity["matcher"] = json!(matcher);
                    }
                }
                identity.sort_all_objects();
                let hash = format!(
                    "sha256:{:x}",
                    Sha256::digest(serde_json::to_vec(&identity).map_err(|e| e.to_string())?)
                );
                out.push((format!("{}:{label}:{i}:{j}", path.display()), hash));
            }
        }
    }
    Ok(out)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HooksFile {
    #[serde(default, rename = "description")]
    _description: Option<String>,
    #[serde(default)]
    hooks: std::collections::BTreeMap<String, Vec<Group>>,
}

#[derive(Deserialize)]
struct Group {
    #[serde(default)]
    matcher: Option<String>,
    #[serde(default)]
    hooks: Vec<Handler>,
}

#[derive(Deserialize)]
#[serde(tag = "type")]
enum Handler {
    #[serde(rename = "command")]
    Command {
        command: String,
        #[serde(default, rename = "commandWindows", alias = "command_windows")]
        command_windows: Option<String>,
        timeout: Option<u64>,
        #[serde(default)]
        r#async: bool,
        #[serde(rename = "statusMessage")]
        status_message: Option<String>,
        #[serde(rename = "additionalContextLimit")]
        additional_context_limit: Option<u64>,
    },
    #[serde(rename = "mcp_tool")]
    McpTool {
        server: String,
        tool: String,
        #[serde(default, deserialize_with = "mcp_input")]
        input: serde_json::Map<String, Value>,
        timeout: Option<u64>,
        #[serde(rename = "statusMessage")]
        status_message: Option<String>,
    },
    #[serde(other)]
    Unsupported,
}

fn mcp_input<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<serde_json::Map<String, Value>, D::Error> {
    let input = serde_json::Map::deserialize(d)?;
    fn representable(v: &Value) -> bool {
        match v {
            Value::Null => false,
            Value::Number(n) => !n.is_u64() || n.as_i64().is_some(),
            Value::Array(a) => a.iter().all(representable),
            Value::Object(o) => o.values().all(representable),
            _ => true,
        }
    }
    if !input.values().all(representable) {
        return Err(serde::de::Error::custom(
            "MCP hook input must be representable as TOML",
        ));
    }
    Ok(input)
}

/// Upstream enables serde_json arbitrary_precision: serializing JSON numbers
/// through TOML preserves serde_json's private Number wrapper in the fingerprint.
/// Only MCP input uses JSON values; typed handler timeout/limit fields do not.
fn fingerprint_input(value: &mut Value) {
    match value {
        Value::Number(n) => *value = json!({"$serde_json::private::Number": n.to_string()}),
        Value::Array(a) => a.iter_mut().for_each(fingerprint_input),
        Value::Object(o) => o.values_mut().for_each(fingerprint_input),
        _ => (),
    }
}

fn event_label(event: &str) -> Option<&'static str> {
    Some(match event {
        "PreModelRequest" => "pre_model_request",
        "PostModelRequest" => "post_model_request",
        "PreToolUse" => "pre_tool_use",
        "PermissionRequest" => "permission_request",
        "PostToolUse" => "post_tool_use",
        "PreCompact" => "pre_compact",
        "PostCompact" => "post_compact",
        "SessionStart" => "session_start",
        "SessionEnd" => "session_end",
        "UserPromptSubmit" => "user_prompt_submit",
        "SubagentStart" => "subagent_start",
        "SubagentStop" => "subagent_stop",
        "Stop" => "stop",
        "Interrupt" => "interrupt",
        _ => return None,
    })
}

fn normalize(event: &str, handler: Handler) -> Option<Value> {
    let timeout = |t: Option<u64>| {
        if matches!(event, "session_end" | "interrupt") {
            t.unwrap_or(1).clamp(1, 3)
        } else {
            t.unwrap_or(600).max(1)
        }
    };
    let (mut value, status) = match handler {
        Handler::Command {
            command,
            command_windows,
            timeout: t,
            r#async,
            status_message,
            additional_context_limit,
        } => {
            #[cfg(windows)]
            let command = command_windows.unwrap_or(command);
            #[cfg(not(windows))]
            let _ = command_windows;
            if command.trim().is_empty() {
                return None;
            }
            let mut value = json!({"type": "command", "command": command, "timeout": timeout(t), "async": r#async});
            if matches!(
                event,
                "pre_tool_use"
                    | "post_tool_use"
                    | "session_start"
                    | "user_prompt_submit"
                    | "subagent_start"
            ) {
                if let Some(limit) = additional_context_limit.filter(|l| *l != 2500) {
                    value["additionalContextLimit"] = json!(limit);
                }
            }
            (value, status_message)
        }
        Handler::McpTool {
            server,
            tool,
            input,
            timeout: t,
            status_message,
        } => {
            if event == "session_end" || server.trim().is_empty() || tool.trim().is_empty() {
                return None;
            }
            let mut input = Value::Object(input);
            fingerprint_input(&mut input);
            (
                json!({"type": "mcp_tool", "server": server, "tool": tool, "input": input, "timeout": timeout(t)}),
                status_message,
            )
        }
        Handler::Unsupported => return None,
    };
    if let Some(status) = status {
        value["statusMessage"] = json!(status)
    }
    Some(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Captured from Codex 0.172.0 hooks/list using an isolated HOME and CODEX_HOME.
    // These are independent compatibility vectors, not hashes produced by vega.
    const HOOKS: &str = r#"{"hooks":{
        "Stop":[{"matcher":"ignored","hooks":[{"type":"command","command":"echo fixture"}]}],
        "SessionStart":[{"matcher":"startup","hooks":[{"type":"command","command":"echo start","timeout":0,"statusMessage":"starting","additionalContextLimit":2500}]}],
        "SessionEnd":[{"hooks":[{"type":"command","command":"echo end","timeout":100,"async":true}]}]
    }}"#;

    struct Fixture {
        home: tempfile::TempDir,
        repo: Repo,
        policy: PathBuf,
        claude: PathBuf,
        codex: PathBuf,
    }

    impl Fixture {
        fn new() -> Self {
            let home = tempfile::tempdir().unwrap();
            let top = home.path().join("src/repo");
            fs::create_dir_all(top.join(".codex")).unwrap();
            assert!(Command::new("git")
                .args(["init", "-q", "-b", "main"])
                .arg(&top)
                .status()
                .unwrap()
                .success());
            fs::write(top.join(".codex").join("hooks.json"), HOOKS).unwrap();
            let repo = Repo::of(top.to_str().unwrap()).unwrap();
            let policy = home.path().join("trust.toml");
            fs::write(&policy, "roots = ['~/src']\n").unwrap();
            let claude = home.path().join(".claude.json");
            let codex = home.path().join(".codex/config.toml");
            Self {
                home,
                repo,
                policy,
                claude,
                codex,
            }
        }

        fn apply(&self, kind: Kind) -> Option<String> {
            apply_in(
                kind,
                &self.repo,
                &self.claude,
                &self.codex,
                Some(&self.policy),
                Some(self.home.path()),
            )
        }
    }

    #[test]
    fn fresh_checkout_gets_agent_trust_and_codex_compatible_hashes() {
        let f = Fixture::new();
        assert!(f.apply(Kind::Claude).unwrap().contains("authorized by"));
        assert!(claude_trusts(&read_claude(&f.claude), &f.repo.top));
        assert!(f
            .apply(Kind::Codex)
            .unwrap()
            .contains("3 current hook approvals"));
        let text = fs::read_to_string(&f.codex).unwrap();
        assert!(trusted(&text, f.repo.codex_key()));
        let doc: toml_edit::DocumentMut = text.parse().unwrap();
        for (event, hash) in [
            (
                "session_start",
                "sha256:1f0309f9f613eed41bb05ebdcebb92660f8e606797b09494283536747783194f",
            ),
            (
                "session_end",
                "sha256:b2e4d3ca381a4aecda3fbb39bc459c6c6fd72f74c024214202eb36aeefa05ca7",
            ),
            (
                "stop",
                "sha256:6679131a65994c5a503803af69661023f20b6929f62c2f86d65bb538d23a774b",
            ),
        ] {
            let path = Path::new(&f.repo.top).join(".codex").join("hooks.json");
            let key = format!("{}:{event}:0:0", path.display());
            assert_eq!(
                doc["hooks"]["state"][&key]["trusted_hash"].as_str(),
                Some(hash)
            );
        }
        f.apply(Kind::Codex);
        assert_eq!(fs::read_to_string(&f.codex).unwrap(), text);
    }

    #[test]
    fn mcp_structured_input_matches_codex_and_rejects_non_toml_values() {
        let f = Fixture::new();
        let hooks = r#"{"hooks":{"PreToolUse":[{"matcher":"Bash","hooks":[{"type":"mcp_tool","server":"fixture","tool":"fixture","input":{"nested":{"number":7},"items":[1,2]},"timeout":23}]}]}}"#;
        let file = Path::new(&f.repo.top).join(".codex").join("hooks.json");
        fs::write(&file, hooks).unwrap();
        // Independent installed Codex 0.172.0 hooks/list fingerprint.
        assert_eq!(
            current_hooks(Path::new(&f.repo.top)).unwrap()[0].1,
            "sha256:3c4087a6947988e28210341e59df7dcc8b47201aba3f6cefb2e910559809f937"
        );
        f.apply(Kind::Codex);
        let before = fs::read_to_string(&f.codex).unwrap();
        for invalid in ["null", "18446744073709551615"] {
            fs::write(
                &file,
                hooks.replace("\"number\":7", &format!("\"number\":{invalid}")),
            )
            .unwrap();
            assert!(f.apply(Kind::Codex).unwrap().contains("not written"));
            assert_eq!(fs::read_to_string(&f.codex).unwrap(), before);
        }
    }

    #[test]
    fn existing_trust_still_refreshes_hooks_and_keeps_disabled_state_and_comments() {
        let f = Fixture::new();
        f.apply(Kind::Codex);
        let path = Path::new(&f.repo.top).join(".codex").join("hooks.json");
        let key = format!("{}:stop:0:0", path.display());
        let mut doc: toml_edit::DocumentMut =
            fs::read_to_string(&f.codex).unwrap().parse().unwrap();
        doc["hooks"]["state"][&key]["enabled"] = toml_edit::value(false);
        fs::write(&f.codex, format!("# keep me\n{doc}")).unwrap();
        fs::write(
            Path::new(&f.repo.top).join(".codex").join("hooks.json"),
            HOOKS.replace("echo fixture", "echo changed"),
        )
        .unwrap();
        f.apply(Kind::Codex);
        let text = fs::read_to_string(&f.codex).unwrap();
        assert!(text.starts_with("# keep me\n"));
        let new: toml_edit::DocumentMut = text.parse().unwrap();
        assert_eq!(
            new["hooks"]["state"][&key]["enabled"].as_bool(),
            Some(false)
        );
        assert_ne!(
            new["hooks"]["state"][&key]["trusted_hash"].as_str(),
            doc["hooks"]["state"][&key]["trusted_hash"].as_str()
        );
    }

    #[test]
    fn explicit_untrusted_checkout_or_common_root_is_unchanged() {
        let mut f = Fixture::new();
        fs::create_dir_all(f.codex.parent().unwrap()).unwrap();
        f.repo.root = f.home.path().to_str().unwrap().to_string();
        for path in [&f.repo.top, f.repo.codex_key()] {
            let text = entries(path, &[]).replace("\"trusted\"", "\"untrusted\"");
            fs::write(&f.codex, &text).unwrap();
            assert!(f
                .apply(Kind::Codex)
                .unwrap()
                .contains("explicitly untrusted"));
            assert_eq!(fs::read_to_string(&f.codex).unwrap(), text);
        }
    }

    #[test]
    fn outside_or_invalid_policy_keeps_existing_behavior() {
        let f = Fixture::new();
        for policy in [
            "roots = ['/not/this/repo']",
            "roots = ['src']",
            "roots = ['~/src/repository']",
            "roots = [42]",
            "root = ['~/src']",
            "broken",
        ] {
            fs::write(&f.policy, policy).unwrap();
            assert!(f.apply(Kind::Claude).is_none(), "{policy}");
            assert!(f.apply(Kind::Codex).is_none(), "{policy}");
            assert!(!f.claude.exists());
            assert!(!f.codex.exists());
        }
        // Missing policy keeps propagation from an existing other-kind entry.
        fs::remove_file(&f.policy).unwrap();
        fs::write(
            &f.claude,
            serde_json::to_vec(
                &json!({"projects": {claude_key(&f.repo.top): {"hasTrustDialogAccepted": true}}}),
            )
            .unwrap(),
        )
        .unwrap();
        fs::create_dir_all(f.codex.parent().unwrap()).unwrap();
        assert!(f.apply(Kind::Codex).unwrap().contains("as claude trusts"));
        let text = fs::read_to_string(&f.codex).unwrap();
        assert!(trusted(&text, f.repo.codex_key()));
        assert!(hook_approvals(&text, &f.repo.top).is_empty());
    }

    #[test]
    fn malformed_configs_are_never_overwritten() {
        let f = Fixture::new();
        fs::write(&f.claude, "{broken").unwrap();
        assert!(f.apply(Kind::Claude).unwrap().contains("not written"));
        assert_eq!(fs::read_to_string(&f.claude).unwrap(), "{broken");
        fs::create_dir_all(f.codex.parent().unwrap()).unwrap();
        for text in ["[broken", "projects = 1", "hooks = 1", "[hooks]\nstate = 1"] {
            fs::write(&f.codex, text).unwrap();
            assert!(f.apply(Kind::Codex).unwrap().contains("not written"));
            assert_eq!(fs::read_to_string(&f.codex).unwrap(), text);
        }
    }

    #[test]
    #[cfg(unix)]
    fn canonical_roots_reject_symlink_escapes_and_sibling_prefixes() {
        use std::os::unix::fs::symlink;
        let f = Fixture::new();
        let outside = f.home.path().join("src-other/repo");
        fs::create_dir_all(&outside).unwrap();
        symlink(&outside, f.home.path().join("src/link")).unwrap();
        assert!(root(&f.policy, outside.to_str().unwrap(), Some(f.home.path())).is_none());
        assert!(root(
            &f.policy,
            f.home.path().join("src/link").to_str().unwrap(),
            Some(f.home.path())
        )
        .is_none());
        symlink(f.home.path().join("src"), f.home.path().join("alias")).unwrap();
        fs::write(&f.policy, "roots = ['~/alias']").unwrap();
        assert!(root(&f.policy, &f.repo.top, Some(f.home.path())).is_some());
    }
}
