//! Terminal addresses in a selection or argument (`t7`, `hc:t7`, `io/t7`,
//! `hc:io/t7`) and the machine they name. Shared terminal addressing.

/// Characters that wrap a path in prose, markdown or compiler output.
const WRAPPERS: &[(char, char)] = &[
    ('`', '`'),
    ('\'', '\''),
    ('"', '"'),
    ('(', ')'),
    ('[', ']'),
    ('<', '>'),
];

/// Peel wrappers and trailing punctuation repeatedly: "(`src/a.rs:3`)." ->
/// "src/a.rs:3".
pub fn peel(s: &str) -> &str {
    let mut s = s.trim();
    loop {
        let before = s;
        s = s.trim_end_matches(['.', ',', ';', '!', '?']);
        for (open, close) in WRAPPERS {
            if let Some(inner) = s.strip_prefix(*open).and_then(|r| r.strip_suffix(*close)) {
                s = inner.trim();
            }
        }
        if s == before {
            return s;
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backend {
    Hc,
}

/// A terminal id as written on screen, not yet looked up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaneRef {
    pub pane: String,
    pub backend: Backend,
    pub machine: Option<String>,
}

/// A retired herdr TUI pane id (`w<id>:p<id>`, e.g. `w3V:p1`). Nothing is
/// addressed by it anymore; stored rows that carry one are stale.
pub fn is_legacy_pane_id(s: &str) -> bool {
    let Some((w, p)) = s.split_once(':') else {
        return false;
    };
    let w = w.strip_prefix('w').unwrap_or("");
    let p = p.strip_prefix('p').unwrap_or("");
    let id = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric());
    id(w) && id(p)
}

/// hc ids such as `t7` and `t1b`; arbitrary names need a registry lookup.
pub fn is_hc_id(s: &str) -> bool {
    s.strip_prefix('t').is_some_and(|n| {
        n.as_bytes().first().is_some_and(u8::is_ascii_digit)
            && n.bytes().all(|b| b.is_ascii_alphanumeric())
    })
}

/// Strict address grammar, independent of prose parsing or terminal lookup.
pub fn is_address(s: &str) -> bool {
    let p = s.strip_prefix("hc:").unwrap_or(s);
    if is_hc_id(p) {
        return true;
    }
    p.split_once('/')
        .is_some_and(|(m, t)| is_label(m) && m != "." && m != ".." && is_hc_id(t))
}

/// Lossless, one-component encoding for hc state/KV addresses; canonical and
/// bare hc forms share a key.
pub fn hc_storage_token(s: &str) -> Option<String> {
    let p = s.strip_prefix("hc:").unwrap_or(s);
    is_address(s).then(|| format!("hc-{}", crate::project::encode_component(p)))
}

/// A machine name as `hc machine ls` saves it.
fn is_label(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}

/// The first terminal address in `text`, bare or machine-qualified.
pub fn parse(text: &str) -> Option<PaneRef> {
    text.split_whitespace().map(peel).find_map(|w| {
        if !is_address(w) {
            return None;
        }
        let hc = w.strip_prefix("hc:").unwrap_or(w);
        let (machine, pane) = match hc.split_once('/') {
            Some((m, p)) => (Some(m.to_string()), p),
            None => (None, hc),
        };
        Some(PaneRef {
            pane: pane.into(),
            machine,
            backend: Backend::Hc,
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hc_addresses_parse_and_legacy_tui_ids_do_not() {
        for address in ["hc:t7", "t7", "hc:io/t7", "io/t7"] {
            assert!(is_address(address));
            let p = parse(address).unwrap();
            assert_eq!(p.backend, Backend::Hc);
            assert_eq!(p.pane, "t7");
        }
        assert!(is_address("hc:io/t1b"));
        assert_eq!(parse("t1b").unwrap().pane, "t1b");
        assert_eq!(
            parse("ask `io/t7`.").unwrap().machine.as_deref(),
            Some("io")
        );
        for bad in [
            "hc:w1:p2",
            "herdr:t7",
            "herdr:w1:p2",
            "w1:p2",
            "io:w1:p2",
            "hc:t",
            "hc:../t7",
            "hc:io/x/t7",
            "codex:123",
            "hc:io/t7/x",
            "src/main.rs:12",
        ] {
            assert!(!is_address(bad), "{bad}");
            assert!(parse(bad).is_none(), "{bad}");
        }
        assert_eq!(hc_storage_token("hc:io/t7"), hc_storage_token("io/t7"));
        let a = hc_storage_token("io.a/t7").unwrap();
        assert!(!a.contains('/'));
        assert_ne!(a, hc_storage_token("io_a/t7").unwrap());
        assert!(hc_storage_token("w1:p2").is_none());
    }

    #[test]
    fn recognizes_legacy_pane_ids() {
        for ok in ["w1:p2", "w3V:p1", "wA2:p10", "w1C:pB"] {
            assert!(is_legacy_pane_id(ok), "{ok}");
        }
        for bad in ["w:p1", "w1:p", "w1:t1", "x1:p2", "w1:p-2", "src/a.rs:12"] {
            assert!(!is_legacy_pane_id(bad), "{bad}");
        }
    }
}
