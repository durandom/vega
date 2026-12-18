//! Built-in `vega statusline`: low-overhead Variant C single-line statusline
//! for Claude Code and Antigravity CLI (`agy`), plus an AXI TOON home view.
//!
//! Spawns zero child processes and opens zero sockets per refresh.

use crate::resolver::Builtin;
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    env,
    ffi::OsString,
    fs,
    io::{self, IsTerminal, Read},
    path::{Path, PathBuf},
    process::ExitCode,
};
use vega_herdr::{
    cell,
    mux::statusline::{
        lookup_in_state_dir, normalize_parent, normalize_terminal_key, TerminalFacts,
    },
    print_failure,
    theme::Rgb,
    Failure,
};

const GUIDE: &str = include_str!("../../plugins/statusline/SKILL.md");
const HELP: &str = include_str!("../../plugins/statusline/help/statusline.md");
const DEFAULT_PI_EXT: &str = include_str!("../../config/pi/extensions/vega-statusline.ts");
const DEFAULT_CODEX_TOML: &str = include_str!("../../config/codex/statusline.toml");

pub const BUILTIN: Builtin = Builtin {
    name: "statusline",
    program: "vega-statusline",
    guide: || GUIDE,
    run: |_, args, _| run(args),
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Harness {
    Claude,
    Agy,
}

impl Harness {
    fn chrome_cols(self) -> usize {
        match self {
            Self::Agy => 4,
            Self::Claude => 6,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Theme {
    pub claude: Rgb,
    pub agy: Rgb,
    pub uac_label: String,
    pub uac: Rgb,
    pub notes: Rgb,
    pub decisions: Rgb,
    pub waiting: Rgb,
    pub project_colors: BTreeMap<String, Rgb>,
}

impl Default for Theme {
    fn default() -> Self {
        Self {
            claude: Rgb(0xc9, 0x64, 0x42),
            agy: Rgb(0x89, 0xb4, 0xfa),
            uac_label: "u\u{25b2}c".into(),
            uac: Rgb(0xe5, 0x48, 0x4d),
            notes: Rgb(0xe0, 0xa0, 0x20),
            decisions: Rgb(0x9d, 0x6b, 0xf0),
            waiting: Rgb(0xf0, 0x78, 0x30),
            project_colors: BTreeMap::new(),
        }
    }
}

pub fn run(args: Vec<OsString>) -> ExitCode {
    match args.as_slice() {
        [] => {
            if io::stdin().is_terminal() {
                home_view()
            } else {
                pipe_mode()
            }
        }
        [a] if a == "status" => home_view(),
        [a] if a == "-h" || a == "--help" => {
            print!("{HELP}");
            ExitCode::SUCCESS
        }
        [a] if a == "-v" || a == "-V" || a == "--version" => {
            println!("vega-statusline {}", env!("VEGA_VERSION"));
            ExitCode::SUCCESS
        }
        [a] if a == "--skill" => {
            print!("{GUIDE}");
            ExitCode::SUCCESS
        }
        [bad, ..] => {
            print_failure(&Failure::new(
                "usage",
                format!("unknown argument {}", bad.to_string_lossy()),
                "valid flags: --help, --version, --skill, or `vega statusline status`; pipe Claude/AGY JSON on stdin",
            ));
            ExitCode::from(2)
        }
    }
}

fn pipe_mode() -> ExitCode {
    let mut buf = Vec::with_capacity(4096);
    if io::stdin()
        .lock()
        .take(1_048_576)
        .read_to_end(&mut buf)
        .is_err()
    {
        println!();
        return ExitCode::SUCCESS;
    }
    if buf.iter().all(u8::is_ascii_whitespace) {
        println!();
        return ExitCode::SUCCESS;
    }
    let payload: Option<Value> = serde_json::from_slice(&buf).ok().filter(Value::is_object);
    let theme = load_theme();
    let facts = resolve_terminal_key().and_then(|key| {
        state_vega_dir().and_then(|dir| lookup_in_state_dir(&dir, &key).map(|(f, _)| f))
    });
    let harness = detect_harness(payload.as_ref());
    let cols = effective_cols(harness);
    let fallback_cwd = env::current_dir().ok();
    let line = render_pipe_line(
        payload.as_ref(),
        facts.as_ref(),
        &theme,
        cols,
        fallback_cwd.as_deref(),
        color_enabled(),
    );
    println!("{line}");
    ExitCode::SUCCESS
}

fn color_enabled() -> bool {
    env::var_os("NO_COLOR").is_none_or(|v| v.is_empty())
}

fn fg(text: &str, rgb: Rgb, bold: bool, color: bool) -> String {
    if text.is_empty() || !color {
        return text.to_owned();
    }
    if bold {
        format!("\x1b[1;38;2;{};{};{}m{text}\x1b[0m", rgb.0, rgb.1, rgb.2)
    } else {
        format!("\x1b[38;2;{};{};{}m{text}\x1b[0m", rgb.0, rgb.1, rgb.2)
    }
}

fn dim(text: &str, color: bool) -> String {
    if text.is_empty() || !color {
        return text.to_owned();
    }
    format!("\x1b[2m{text}\x1b[0m")
}

pub fn detect_harness(payload: Option<&Value>) -> Harness {
    let Some(v) = payload else {
        return Harness::Claude;
    };
    if v.get("conversation_id")
        .and_then(Value::as_str)
        .is_some_and(|s| !s.is_empty())
    {
        return Harness::Agy;
    }
    let display = v
        .pointer("/model/display_name")
        .and_then(Value::as_str)
        .unwrap_or("");
    let id = v.pointer("/model/id").and_then(Value::as_str).unwrap_or("");
    if display
        .trim_start()
        .to_ascii_lowercase()
        .starts_with("gemini")
        || id.trim_start().to_ascii_lowercase().starts_with("gemini")
    {
        return Harness::Agy;
    }
    Harness::Claude
}

pub fn load_theme() -> Theme {
    let Some(config_home) = crate::resolver::absolute_env("XDG_CONFIG_HOME")
        .or_else(|| crate::resolver::absolute_env("HOME").map(|h| h.join(".config")))
    else {
        return Theme::default();
    };
    let Ok(text) = fs::read_to_string(config_home.join("vega/theme.toml")) else {
        return Theme::default();
    };
    parse_theme(&text)
}

pub fn parse_theme(text: &str) -> Theme {
    let mut theme = Theme::default();
    let Ok(doc) = text.parse::<toml_edit::DocumentMut>() else {
        return theme;
    };
    let Some(symbols) = doc.get("symbols").and_then(|s| s.as_table_like()) else {
        return theme;
    };
    let set = symbols
        .get("set")
        .and_then(|v| v.as_str())
        .filter(|s| matches!(*s, "nerd" | "emoji"))
        .unwrap_or("nerd");
    let uac_text = symbols.get("uac_text").and_then(|v| v.as_str());
    let uac_icon = symbols
        .get("icons")
        .and_then(|i| i.as_table_like())
        .and_then(|t| t.get("uac"))
        .and_then(|v| v.as_str());
    if uac_text.is_some() || uac_icon.is_some() {
        let word = uac_text.unwrap_or("UAC");
        let icon = match uac_icon {
            Some(g) => g,
            None if !word.is_ascii() => "",
            None if set == "emoji" => "\u{2622}\u{fe0f}",
            None => "\u{f0768}",
        };
        theme.uac_label = if icon.is_empty() {
            word.to_owned()
        } else {
            format!("{icon} {word}")
        };
    }
    if let Some(colors) = symbols.get("colors").and_then(|c| c.as_table_like()) {
        let get = |k: &str| colors.get(k).and_then(|v| v.as_str()).and_then(Rgb::parse);
        if let Some(c) = get("claude") {
            theme.claude = c;
        }
        if let Some(c) = get("uac") {
            theme.uac = c;
        }
        if let Some(c) = get("notes") {
            theme.notes = c;
        }
        if let Some(c) = get("decisions") {
            theme.decisions = c;
        }
        if let Some(c) = get("waiting") {
            theme.waiting = c;
        }
    }
    if let Some(projects) = symbols
        .get("project_colors")
        .and_then(|p| p.as_table_like())
    {
        for (k, v) in projects.iter() {
            if let Some(rgb) = v.as_str().and_then(Rgb::parse) {
                theme.project_colors.insert(k.to_ascii_lowercase(), rgb);
            }
        }
    }
    theme
}

fn state_vega_dir() -> Option<PathBuf> {
    crate::resolver::absolute_env("XDG_STATE_HOME")
        .or_else(|| crate::resolver::absolute_env("HOME").map(|h| h.join(".local/state")))
        .map(|p| p.join("vega"))
}

fn config_root() -> Option<PathBuf> {
    crate::resolver::absolute_env("XDG_CONFIG_HOME")
        .or_else(|| crate::resolver::absolute_env("HOME").map(|h| h.join(".config")))
}

fn resolve_terminal_key() -> Option<String> {
    let hc = env::var("HC_TERMINAL_ID")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    let rex = env::var("REX_BLOCK")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    let raw = match (&hc, &rex) {
        (Some(h), Some(r)) => {
            let is_rex = config_root()
                .and_then(|c| fs::read_to_string(c.join("vega/mux.toml")).ok())
                .and_then(|t| t.parse::<toml_edit::DocumentMut>().ok())
                .and_then(|d| d.get("backend")?.as_str().map(|s| s == "rex"))
                .unwrap_or(false);
            if is_rex {
                r.clone()
            } else {
                h.clone()
            }
        }
        (Some(h), None) => h.clone(),
        (None, Some(r)) => r.clone(),
        (None, None) => return None,
    };
    let norm = normalize_terminal_key(&raw);
    (!norm.is_empty()).then_some(norm)
}

fn effective_cols(harness: Harness) -> Option<usize> {
    let raw = env::var("COLUMNS")
        .ok()
        .and_then(|s| s.trim().parse::<usize>().ok())
        .filter(|&n| n > 0)
        .or_else(tty_cols)?;
    let usable = raw.saturating_sub(harness.chrome_cols());
    (usable > 0).then_some(usable)
}

#[cfg(unix)]
fn tty_cols() -> Option<usize> {
    use std::os::unix::fs::OpenOptionsExt;
    use std::os::unix::io::AsRawFd;
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOCTTY | libc::O_NONBLOCK)
        .open("/dev/tty")
        .ok()?;
    let mut ws: libc::winsize = unsafe { std::mem::zeroed() };
    let rc = unsafe { libc::ioctl(file.as_raw_fd(), libc::TIOCGWINSZ, &mut ws) };
    if rc == 0 && ws.ws_col > 0 {
        Some(ws.ws_col as usize)
    } else {
        None
    }
}

#[cfg(not(unix))]
fn tty_cols() -> Option<usize> {
    None
}

/// Normalize model id / display_name to compact form (`opus-4.6`, `carbon`, `glm-5.3`).
pub fn normalize_model(id: Option<&str>, display_name: Option<&str>, harness: Harness) -> String {
    let id = id.map(str::trim).filter(|s| !s.is_empty());
    let display = display_name.map(str::trim).filter(|s| !s.is_empty());
    let chosen = match harness {
        Harness::Agy => display.or(id),
        Harness::Claude => {
            if display.is_some_and(|d| d.to_ascii_lowercase().starts_with("gemini")) {
                display
            } else {
                id.or(display)
            }
        }
    };
    let Some(raw) = chosen else {
        return String::new();
    };
    let mut s = match raw.rsplit_once('/') {
        Some((_, tail)) if !tail.is_empty() => tail.to_owned(),
        _ => raw.to_owned(),
    };
    if let Some((head, _)) = s.rsplit_once('[') {
        if s.ends_with(']') && !head.trim().is_empty() {
            s = head.trim().to_owned();
        }
    }
    if let Some((head, tail)) = s.rsplit_once('(') {
        if let Some(inner) = tail.strip_suffix(')') {
            let tag = inner.trim().to_ascii_lowercase();
            if parse_effort_token(&tag).is_some() || tag.ends_with("context") {
                s = head.trim().to_owned();
            }
        }
    }
    let mut lower = s.trim().to_ascii_lowercase();
    for prefix in [
        "claude ",
        "claude-",
        "gemini 4 ",
        "gemini-4-",
        "gemini ",
        "gemini-",
    ] {
        if let Some(stripped) = lower.strip_prefix(prefix) {
            lower = stripped.trim().to_owned();
            break;
        }
    }
    let mut slug = String::with_capacity(lower.len());
    let mut prev_dash = false;
    for ch in lower.chars() {
        if ch.is_whitespace() {
            if !prev_dash && !slug.is_empty() {
                slug.push('-');
                prev_dash = true;
            }
        } else {
            prev_dash = ch == '-';
            slug.push(ch);
        }
    }
    if slug.len() > 9 {
        let split = slug.len() - 9;
        let bytes = slug.as_bytes();
        if matches!(bytes[split], b'-' | b'@') && bytes[split + 1..].iter().all(u8::is_ascii_digit)
        {
            slug.truncate(split);
        }
    }
    collapse_trailing_major_minor(&slug)
}

fn collapse_trailing_major_minor(slug: &str) -> String {
    let parts: Vec<&str> = slug.split('-').collect();
    if parts.len() >= 3 {
        let minor = parts[parts.len() - 1];
        let major = parts[parts.len() - 2];
        let is_short_num =
            |s: &str| matches!(s.len(), 1 | 2) && s.bytes().all(|b| b.is_ascii_digit());
        if is_short_num(major) && is_short_num(minor) {
            let prefix = parts[..parts.len() - 2].join("-");
            if prefix
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphabetic())
            {
                return format!("{prefix}-{major}.{minor}");
            }
        }
    }
    slug.to_owned()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EffortStyle {
    Dim,
    Color { rgb: Rgb, bold: bool },
}

fn parse_effort_token(raw: &str) -> Option<(&'static str, EffortStyle)> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "minimal" | "min" => Some(("min", EffortStyle::Dim)),
        "low" => Some(("low", EffortStyle::Dim)),
        "medium" | "med" => Some((
            "med",
            EffortStyle::Color {
                rgb: Rgb(0x56, 0xb6, 0xc2),
                bold: false,
            },
        )),
        "high" => Some((
            "high",
            EffortStyle::Color {
                rgb: Rgb(0xe0, 0xa0, 0x20),
                bold: false,
            },
        )),
        "extra" | "xhigh" | "very_high" => Some((
            "xhigh",
            EffortStyle::Color {
                rgb: Rgb(0x9d, 0x6b, 0xf0),
                bold: true,
            },
        )),
        "max" => Some((
            "max",
            EffortStyle::Color {
                rgb: Rgb(0x9d, 0x6b, 0xf0),
                bold: true,
            },
        )),
        _ => None,
    }
}

fn extract_trailing_paren_effort(display_name: &str) -> Option<&str> {
    let (_, tail) = display_name.trim().rsplit_once('(')?;
    let inner = tail.strip_suffix(')')?.trim();
    parse_effort_token(inner)?;
    Some(inner)
}

/// Resolve thinking effort without ever reading `transcript_path`.
pub fn resolve_effort(
    payload: Option<&Value>,
    facts: Option<&TerminalFacts>,
) -> Option<(String, EffortStyle)> {
    let candidates = [
        payload
            .and_then(|v| v.pointer("/model/effort"))
            .and_then(Value::as_str),
        payload
            .and_then(|v| v.pointer("/effort/level"))
            .and_then(Value::as_str),
        payload
            .and_then(|v| v.get("effort"))
            .and_then(Value::as_str),
        payload
            .and_then(|v| v.pointer("/model/display_name"))
            .and_then(Value::as_str)
            .and_then(extract_trailing_paren_effort),
        facts.map(|f| f.effort.as_str()),
    ];
    for raw in candidates.into_iter().flatten() {
        let trimmed = raw.trim();
        if trimmed.is_empty() || matches!(trimmed.to_ascii_lowercase().as_str(), "off" | "none") {
            continue;
        }
        if let Some((label, style)) = parse_effort_token(trimmed) {
            return Some((label.to_owned(), style));
        }
        return Some((trimmed.to_ascii_lowercase(), EffortStyle::Dim));
    }
    None
}

pub fn format_window_size(tokens: u64) -> String {
    if tokens == 0 {
        return String::new();
    }
    if tokens >= 1_000_000 {
        let m10 = ((tokens as f64 / 1_000_000.0) * 10.0).round() as u64;
        if m10.is_multiple_of(10) {
            format!("{}M", m10 / 10)
        } else {
            format!("{}.{}M", m10 / 10, m10 % 10)
        }
    } else if tokens >= 1_000 {
        format!("{}k", (tokens as f64 / 1_000.0).round() as u64)
    } else {
        tokens.to_string()
    }
}

pub fn render_context_segment(pct: f64, window_tokens: Option<u64>, color: bool) -> String {
    let clamped = pct.clamp(0.0, 100.0);
    let pct_int = clamped.round() as u64;
    let steps = ((clamped / 100.0) * 16.0).round().clamp(0.0, 16.0) as usize;
    let full = steps / 2;
    let half = steps % 2;
    let empty = 8 - full - half;
    let mut fill = "\u{2501}".repeat(full);
    if half == 1 {
        fill.push('\u{2578}');
    }
    let track = "\u{2500}".repeat(empty);
    let (rgb, bold) = if pct_int >= 80 {
        (Rgb(0xe5, 0x48, 0x4d), true)
    } else if pct_int >= 60 {
        (Rgb(0xe0, 0xa0, 0x20), false)
    } else {
        (Rgb(0x73, 0xda, 0xca), false)
    };
    let bar = format!("{}{}", fg(&fill, rgb, bold, color), dim(&track, color));
    let pct_str = fg(&format!("{pct_int}%"), rgb, bold, color);
    let win = window_tokens.map(format_window_size).unwrap_or_default();
    if win.is_empty() {
        format!("{bar} {pct_str}")
    } else {
        format!("{bar} {pct_str}{}", dim(&format!("/{win}"), color))
    }
}

fn extract_context(payload: &Value) -> Option<(f64, Option<u64>)> {
    let cw = payload.get("context_window")?;
    let size = cw
        .get("context_window_size")
        .and_then(Value::as_u64)
        .filter(|&n| n > 0);
    let pct = cw
        .get("used_percentage")
        .and_then(Value::as_f64)
        .or_else(|| {
            cw.get("remaining_percentage")
                .and_then(Value::as_f64)
                .map(|r| 100.0 - r)
        })
        .or_else(|| {
            let win = size? as f64;
            let usage = cw.get("current_usage")?;
            let used = usage
                .get("input_tokens")
                .and_then(Value::as_u64)
                .unwrap_or(0)
                + usage
                    .get("cache_creation_input_tokens")
                    .and_then(Value::as_u64)
                    .unwrap_or(0)
                + usage
                    .get("cache_read_input_tokens")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
            Some((used as f64 / win) * 100.0)
        })?;
    pct.is_finite().then_some((pct, size))
}

/// Zero-subprocess `.git/HEAD` resolution (supports worktree `.git` gitdir files).
pub fn resolve_git_branch(start: &Path) -> Option<String> {
    let mut cur = Some(start);
    while let Some(dir) = cur {
        let dot_git = dir.join(".git");
        if let Ok(meta) = fs::metadata(&dot_git) {
            let head_path = if meta.is_dir() {
                Some(dot_git.join("HEAD"))
            } else if meta.is_file() {
                fs::read_to_string(&dot_git).ok().and_then(|text| {
                    let raw = text
                        .lines()
                        .find_map(|l| l.trim().strip_prefix("gitdir:"))?
                        .trim();
                    let gitdir = Path::new(raw);
                    let resolved = if gitdir.is_absolute() {
                        gitdir.to_path_buf()
                    } else {
                        dir.join(gitdir)
                    };
                    Some(resolved.join("HEAD"))
                })
            } else {
                None
            };
            if let Some(head_file) = head_path {
                if let Ok(head) = fs::read_to_string(head_file) {
                    return parse_git_head(&head);
                }
            }
            return None;
        }
        cur = dir.parent();
    }
    None
}

fn parse_git_head(head: &str) -> Option<String> {
    let trimmed = head.lines().next()?.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(branch) = trimmed.strip_prefix("ref: refs/heads/") {
        return (!branch.is_empty()).then(|| branch.to_owned());
    }
    if let Some(other_ref) = trimmed.strip_prefix("ref: ") {
        return (!other_ref.is_empty()).then(|| other_ref.to_owned());
    }
    let len = trimmed.len().min(7);
    Some(trimmed[..len].to_owned())
}

pub fn visible_width(s: &str) -> usize {
    let mut chars = Vec::new();
    let mut bytes = s.chars().peekable();
    while let Some(ch) = bytes.next() {
        if ch == '\x1b' && bytes.peek() == Some(&'[') {
            bytes.next();
            for c in bytes.by_ref() {
                if c == 'm' {
                    break;
                }
            }
            continue;
        }
        chars.push(ch);
    }
    let mut total = 0;
    for (i, &ch) in chars.iter().enumerate() {
        let next = chars.get(i + 1).copied();
        total += char_width(ch, next);
    }
    total
}

fn char_width(ch: char, next: Option<char>) -> usize {
    let cp = ch as u32;
    if matches!(cp, 0x200d | 0xfe0e | 0xfe0f | 0x0300..=0x036f)
        || cp < 0x20
        || (0x7f..0xa0).contains(&cp)
    {
        return 0;
    }
    if vega_herdr::theme::is_private_use(ch) {
        return 1;
    }
    if next == Some('\u{fe0f}') && (0x2600..=0x27bf).contains(&cp) {
        return 2;
    }
    if matches!(
        cp,
        0x2705
            | 0x270b
            | 0x26aa
            | 0x26d4
            | 0x1f300..=0x1faff
            | 0x1100..=0x115f
            | 0x2e80..=0x303e
            | 0x3040..=0x33bf
            | 0x3400..=0x4dbf
            | 0x4e00..=0xa4cf
            | 0xac00..=0xd7a3
            | 0xf900..=0xfaff
            | 0xff01..=0xff60
    ) {
        return 2;
    }
    1
}

pub fn render_pipe_line(
    payload: Option<&Value>,
    facts: Option<&TerminalFacts>,
    theme: &Theme,
    cols: Option<usize>,
    fallback_cwd: Option<&Path>,
    color: bool,
) -> String {
    let harness = detect_harness(payload);
    let sep = dim(" \u{00b7} ", color);
    let mut left_parts = Vec::new();

    if let Some(v) = payload {
        let model = normalize_model(
            v.pointer("/model/id").and_then(Value::as_str),
            v.pointer("/model/display_name").and_then(Value::as_str),
            harness,
        );
        if !model.is_empty() {
            let accent = match harness {
                Harness::Claude => theme.claude,
                Harness::Agy => theme.agy,
            };
            let mut seg = fg(&model, accent, true, color);
            if let Some((effort, style)) = resolve_effort(payload, facts) {
                let styled_effort = match style {
                    EffortStyle::Dim => dim(&effort, color),
                    EffortStyle::Color { rgb, bold } => fg(&effort, rgb, bold, color),
                };
                seg.push(' ');
                seg.push_str(&styled_effort);
            }
            left_parts.push(seg);
        }
        if let Some((pct, size)) = extract_context(v) {
            left_parts.push(render_context_segment(pct, size, color));
        }
    }

    let git_start = payload
        .and_then(|v| {
            v.pointer("/workspace/current_dir")
                .and_then(Value::as_str)
                .or_else(|| v.get("cwd").and_then(Value::as_str))
                .or_else(|| v.pointer("/workspace/project_dir").and_then(Value::as_str))
        })
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| fallback_cwd.map(Path::to_path_buf));

    if let Some(branch) = git_start.as_deref().and_then(resolve_git_branch) {
        let mut git_seg = fg(
            &format!("\u{e0a0} {branch}"),
            Rgb(0xbb, 0x9a, 0xf7),
            false,
            color,
        );
        if let Some(glyph) = facts.map(|f| f.git.trim()).filter(|g| !g.is_empty()) {
            let glyph_rgb = if glyph == "\u{2713}" {
                Rgb(0x45, 0x92, 0x2a)
            } else {
                Rgb(0xf0, 0x78, 0x30)
            };
            git_seg.push(' ');
            git_seg.push_str(&fg(glyph, glyph_rgb, false, color));
        }
        left_parts.push(git_seg);
    }

    let mut right_parts = Vec::new();
    if let Some(f) = facts {
        if f.role == "uac" {
            let uac_word = if !f.uac.trim().is_empty() {
                f.uac.trim()
            } else {
                theme.uac_label.as_str()
            };
            right_parts.push(fg(uac_word, theme.uac, true, color));
            if !f.notes.trim().is_empty() {
                right_parts.push(fg(f.notes.trim(), theme.notes, false, color));
            }
            if !f.decisions.trim().is_empty() {
                right_parts.push(fg(f.decisions.trim(), theme.decisions, false, color));
            }
            if !f.waiting.trim().is_empty() {
                right_parts.push(fg(f.waiting.trim(), theme.waiting, false, color));
            }
            if !f.mail.trim().is_empty() {
                right_parts.push(fg(f.mail.trim(), Rgb(0xe0, 0xa0, 0x20), true, color));
            }
        } else if f.role == "uber" {
            right_parts.push(fg("uber", theme.uac, true, color));
            if !f.mail.trim().is_empty() {
                right_parts.push(fg(f.mail.trim(), Rgb(0xe0, 0xa0, 0x20), true, color));
            }
        } else {
            if !f.bead.trim().is_empty() {
                let bead_rgb = theme
                    .project_colors
                    .get(&f.project.trim().to_ascii_lowercase())
                    .copied()
                    .unwrap_or(Rgb(0x2a, 0xc3, 0xde));
                right_parts.push(fg(f.bead.trim(), bead_rgb, false, color));
            }
            let parent = normalize_parent(&f.parent);
            if !parent.is_empty() {
                right_parts.push(dim(&format!("\u{2191}{parent}"), color));
            }
            if !f.mail.trim().is_empty() {
                right_parts.push(fg(f.mail.trim(), Rgb(0xe0, 0xa0, 0x20), true, color));
            }
        }
    }

    let left = left_parts.join(&sep);
    let right = right_parts.join(&sep);
    if right.is_empty() {
        return left;
    }
    if left.is_empty() {
        return right;
    }
    let lw = visible_width(&left);
    let rw = visible_width(&right);
    if let Some(width) = cols {
        if lw + 3 + rw <= width {
            return format!("{left}{}{right}", " ".repeat(width - lw - rw));
        }
    }
    format!("{left}{sep}{right}")
}

fn home_view() -> ExitCode {
    let bin = crate::collapse_home(env::current_exe().ok());
    println!("bin: {bin}");
    println!("description: Low-overhead agent statusline for Claude Code and Antigravity CLI, and live statusline facts");
    let branch = env::current_dir()
        .ok()
        .and_then(|cwd| resolve_git_branch(&cwd))
        .unwrap_or_default();
    match resolve_terminal_key() {
        None => {
            println!("terminal: none (outside a vega terminal; set by hc or Rex)");
            if !branch.is_empty() {
                println!("branch: {}", cell(&branch));
            }
        }
        Some(key) => {
            let found = state_vega_dir().and_then(|dir| lookup_in_state_dir(&dir, &key));
            match found {
                Some((f, source)) => {
                    println!(
                        "terminal{{id,source,role,project,bead,parent,mail,git,branch}}:\n  {},{},{},{},{},{},{},{},{}",
                        cell(&key),
                        cell(source),
                        cell(&f.role),
                        cell(&f.project),
                        cell(&f.bead),
                        cell(&f.parent),
                        cell(&f.mail),
                        cell(&f.git),
                        cell(&branch),
                    );
                }
                None => {
                    println!(
                        "terminal: {} (no entry in vegad statusline projection)",
                        cell(&key)
                    );
                    if !branch.is_empty() {
                        println!("branch: {}", cell(&branch));
                    }
                }
            }
        }
    }
    let units = inspect_units();
    println!("units[{}]{{unit,target,state}}:", units.len());
    for (name, target, state) in units {
        println!("  {name},{},{}", cell(target), cell(&state));
    }
    println!("help[2]:");
    println!("  Run `vega config diff statusline` to preview statusline config changes");
    println!("  Run `vega statusline --help` for pipe JSON contract and options");
    ExitCode::SUCCESS
}

fn statusline_command(home: &Path) -> String {
    let vega_path = home.join(".local/bin/vega").display().to_string();
    format!("'{}' statusline", vega_path.replace('\'', "'\\''"))
}

fn inspect_units() -> [(&'static str, &'static str, String); 4] {
    let Some(home) = crate::resolver::absolute_env("HOME") else {
        return [
            (
                "claude.statusline",
                "~/.claude/settings.json",
                "skipped: no HOME".into(),
            ),
            (
                "agy.statusline",
                "~/.gemini/antigravity-cli/settings.json",
                "skipped: no HOME".into(),
            ),
            (
                "pi.statusline",
                "~/.pi/agent/extensions/vega-statusline.ts",
                "skipped: no HOME".into(),
            ),
            (
                "codex.statusline",
                "~/.codex/config.toml",
                "skipped: no HOME".into(),
            ),
        ];
    };
    let cmd = statusline_command(&home);
    let claude_state = if !home.join(".claude").is_dir() {
        "skipped: no ~/.claude".into()
    } else {
        check_json_statusline(
            &home.join(".claude/settings.json"),
            &json!({"type": "command", "command": cmd, "padding": 0}),
        )
    };
    let agy_state = if !home.join(".gemini/antigravity-cli").is_dir() {
        "skipped: no ~/.gemini/antigravity-cli".into()
    } else {
        check_json_statusline(
            &home.join(".gemini/antigravity-cli/settings.json"),
            &json!({
                "type": "command",
                "command": cmd,
                "enabled": true,
                "padding": 0,
                "stack_with_default": false
            }),
        )
    };
    let pi_state = if !home.join(".pi/agent").is_dir() {
        "skipped: no ~/.pi/agent".into()
    } else {
        let target = home.join(".pi/agent/extensions/vega-statusline.ts");
        let expected = config_root()
            .and_then(|c| {
                fs::read_to_string(c.join("vega/config/pi/extensions/vega-statusline.ts")).ok()
            })
            .unwrap_or_else(|| DEFAULT_PI_EXT.to_owned());
        match fs::read_to_string(&target) {
            Ok(live) if !target.is_symlink() && live == expected => "ok".into(),
            Ok(_) => "differs".into(),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                if target.is_symlink() {
                    "differs".into()
                } else {
                    "missing".into()
                }
            }
            Err(_) => "error".into(),
        }
    };
    let codex_target = home.join(".codex/config.toml");
    let codex_state = match fs::read_to_string(&codex_target) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => "skipped: no ~/.codex/config.toml".into(),
        Err(_) => "error".into(),
        Ok(live) => {
            let src = config_root()
                .and_then(|c| fs::read_to_string(c.join("vega/config/codex/statusline.toml")).ok())
                .unwrap_or_else(|| DEFAULT_CODEX_TOML.to_owned());
            match (
                live.parse::<toml_edit::DocumentMut>(),
                src.parse::<toml_edit::DocumentMut>(),
            ) {
                (Ok(live_doc), Ok(src_doc)) if codex_tui_matches(&live_doc, &src_doc) => {
                    "ok".into()
                }
                (Ok(_), Ok(_)) => "differs".into(),
                _ => "error".into(),
            }
        }
    };
    [
        ("claude.statusline", "~/.claude/settings.json", claude_state),
        (
            "agy.statusline",
            "~/.gemini/antigravity-cli/settings.json",
            agy_state,
        ),
        (
            "pi.statusline",
            "~/.pi/agent/extensions/vega-statusline.ts",
            pi_state,
        ),
        ("codex.statusline", "~/.codex/config.toml", codex_state),
    ]
}

fn check_json_statusline(path: &Path, expected: &Value) -> String {
    match fs::read_to_string(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => "missing".into(),
        Err(_) => "error".into(),
        Ok(text) => match serde_json::from_str::<Value>(&text) {
            Ok(v) if v.get("statusLine") == Some(expected) => "ok".into(),
            Ok(_) => "differs".into(),
            Err(_) => "error".into(),
        },
    }
}

fn codex_tui_matches(live: &toml_edit::DocumentMut, src: &toml_edit::DocumentMut) -> bool {
    let want_items: Option<Vec<&str>> = src
        .get("tui")
        .and_then(|t| t.get("status_line"))
        .and_then(|v| v.as_array())
        .and_then(|a| a.iter().map(|i| i.as_str()).collect());
    let want_colors = src
        .get("tui")
        .and_then(|t| t.get("status_line_use_colors"))
        .and_then(|v| v.as_bool());
    let got_items: Option<Vec<&str>> = live
        .get("tui")
        .and_then(|t| t.get("status_line"))
        .and_then(|v| v.as_array())
        .and_then(|a| a.iter().map(|i| i.as_str()).collect());
    let got_colors = live
        .get("tui")
        .and_then(|t| t.get("status_line_use_colors"))
        .and_then(|v| v.as_bool());
    want_items.is_some() && want_items == got_items && want_colors == got_colors
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guide_passes_vega_plugin_contract() {
        vega_plugin::assert_guide(GUIDE, "statusline");
    }

    #[test]
    fn normalizes_models_across_claude_agy_and_proxies() {
        assert_eq!(
            normalize_model(
                Some("claude-sonnet-4-6"),
                Some("Sonnet 4.6"),
                Harness::Claude
            ),
            "sonnet-4.6"
        );
        assert_eq!(
            normalize_model(
                Some("claude-opus-4-6-20260301"),
                Some("Claude Opus 4.6 (1M context)"),
                Harness::Claude
            ),
            "opus-4.6"
        );
        assert_eq!(
            normalize_model(Some("fable-5.2"), None, Harness::Claude),
            "fable-5.2"
        );
        assert_eq!(
            normalize_model(Some("glm-5.3"), None, Harness::Claude),
            "glm-5.3"
        );
        assert_eq!(
            normalize_model(
                Some("MODEL_PLACEHOLDER_M26"),
                Some("Gemini 4 Carbon (Medium)"),
                Harness::Agy
            ),
            "carbon"
        );
        assert_eq!(
            normalize_model(None, Some("Gemini 4 Neon (High)"), Harness::Agy),
            "neon"
        );
    }

    #[test]
    fn effort_resolves_in_priority_order_without_transcript_scan() {
        let agy = json!({
            "conversation_id": "conv-1",
            "model": {"display_name": "Gemini 4 Carbon (Medium)", "effort": "high"}
        });
        assert_eq!(resolve_effort(Some(&agy), None).unwrap().0, "high");

        let display_fallback = json!({
            "conversation_id": "conv-1",
            "model": {"display_name": "Gemini 4 Carbon (Medium)"}
        });
        assert_eq!(
            resolve_effort(Some(&display_fallback), None).unwrap().0,
            "med"
        );

        let claude_extra = json!({"effort": {"level": "extra"}});
        assert_eq!(
            resolve_effort(Some(&claude_extra), None).unwrap().0,
            "xhigh"
        );

        let vegad_fallback = TerminalFacts {
            effort: "medium".into(),
            ..Default::default()
        };
        assert_eq!(
            resolve_effort(Some(&json!({})), Some(&vegad_fallback))
                .unwrap()
                .0,
            "med"
        );
        assert!(resolve_effort(Some(&json!({})), None).is_none());
    }

    #[test]
    fn resolves_git_head_for_regular_repo_worktree_and_detached_sha() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        fs::create_dir_all(repo.join(".git")).unwrap();
        fs::write(
            repo.join(".git/HEAD"),
            "ref: refs/heads/vega-m7q6m-statusline\n",
        )
        .unwrap();
        let nested = repo.join("src/deep");
        fs::create_dir_all(&nested).unwrap();
        assert_eq!(
            resolve_git_branch(&nested).as_deref(),
            Some("vega-m7q6m-statusline")
        );

        // Worktree with relative gitdir pointer.
        let common_wt = dir.path().join("repo/.git/worktrees/wt1");
        fs::create_dir_all(&common_wt).unwrap();
        fs::write(common_wt.join("HEAD"), "ref: refs/heads/feat/wt\n").unwrap();
        let wt = dir.path().join("wt1");
        fs::create_dir_all(&wt).unwrap();
        fs::write(wt.join(".git"), "gitdir: ../repo/.git/worktrees/wt1\n").unwrap();
        assert_eq!(resolve_git_branch(&wt).as_deref(), Some("feat/wt"));

        // Detached HEAD -> 7-char SHA.
        fs::write(
            common_wt.join("HEAD"),
            "827b9c0b1234567890abcdef1234567890abcdef\n",
        )
        .unwrap();
        assert_eq!(resolve_git_branch(&wt).as_deref(), Some("827b9c0"));
    }

    #[test]
    fn renders_variant_c_sentinel_uac_and_narrow_fallback_layouts() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join(".git")).unwrap();
        fs::write(dir.path().join(".git/HEAD"), "ref: refs/heads/feat-api\n").unwrap();

        let payload = json!({
            "model": {"id": "claude-opus-4-6", "display_name": "Opus 4.6"},
            "effort": {"level": "high"},
            "workspace": {"current_dir": dir.path()},
            "context_window": {"used_percentage": 71.0, "context_window_size": 1_000_000}
        });
        let sentinel = TerminalFacts {
            role: "sentinel".into(),
            project: "vega".into(),
            bead: "vega-105f.1".into(),
            parent: "↑ t6p".into(),
            mail: "✉ 2".into(),
            git: "●".into(),
            ..Default::default()
        };
        let theme = Theme::default();

        // Wide pane: right-aligned to exact width.
        let wide = render_pipe_line(
            Some(&payload),
            Some(&sentinel),
            &theme,
            Some(80),
            None,
            false,
        );
        assert_eq!(visible_width(&wide), 80);
        assert!(
            wide.starts_with("opus-4.6 high · ━━━━━╸── 71%/1M · \u{e0a0} feat-api ●   "),
            "{wide}"
        );
        assert!(wide.ends_with("vega-105f.1 · ↑t6p · ✉ 2"), "{wide}");

        // Narrow pane: falls back to ` · ` separator instead of padding.
        let narrow = render_pipe_line(
            Some(&payload),
            Some(&sentinel),
            &theme,
            Some(40),
            None,
            false,
        );
        assert_eq!(
            narrow,
            "opus-4.6 high · ━━━━━╸── 71%/1M · \u{e0a0} feat-api ● · vega-105f.1 · ↑t6p · ✉ 2"
        );

        // UAC pane with theme overrides.
        let custom_theme = parse_theme(
            r##"
[symbols]
uac_text = "u▲c"
[symbols.icons]
uac = ""
[symbols.colors]
uac = "#e5484d"
notes = "#2f7fd8"
"##,
        );
        let uac = TerminalFacts {
            role: "uac".into(),
            notes: "\u{f01ee} 1".into(),
            decisions: "\u{f05d1} 1".into(),
            waiting: "\u{f256} 2".into(),
            ..Default::default()
        };
        let uac_line = render_pipe_line(
            Some(&payload),
            Some(&uac),
            &custom_theme,
            Some(90),
            None,
            true,
        );
        assert_eq!(visible_width(&uac_line), 90);
        assert!(uac_line.contains("\x1b[1;38;2;201;100;66mopus-4.6\x1b[0m"));
        assert!(uac_line.contains("\x1b[38;2;47;127;216m\u{f01ee} 1\x1b[0m"));
    }
}
