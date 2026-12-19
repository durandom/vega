//! Transfer only the shared [symbols] tree. Deployment never takes
//! ownership of the rest of the target's theme file.
use std::fs;
use std::io::{self, Read, Write};
use std::path::Path;
use toml_edit::{value, DocumentMut, Item, Table};
use vega_herdr::theme;

fn read(path: &Path) -> Result<String, String> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(text),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

// Symbols are strings and nested tables. Rebuild them without the source
// comments, and keep each group readable as a regular TOML table.
fn copy_section(item: &Item) -> Result<Item, String> {
    if let Some(text) = item.as_str() {
        return Ok(value(text));
    }
    let mut table = Table::new();
    for (key, entry) in item.as_table_like().ok_or("invalid symbol value")?.iter() {
        table.insert(key, copy_section(entry)?);
    }
    Ok(Item::Table(table))
}

fn section(text: &str) -> Result<Option<Item>, String> {
    let parsed = theme::parse(text);
    if !parsed.errors.is_empty() {
        return Err(parsed.errors.join(", "));
    }
    let doc = text
        .parse::<DocumentMut>()
        .map_err(|_| "invalid theme.toml")?;
    doc.get("symbols").map(copy_section).transpose()
}

fn export(text: &str) -> Result<Option<String>, String> {
    let Some(symbols) = section(text)? else {
        return Ok(None);
    };
    let mut doc = DocumentMut::new();
    doc.insert("symbols", symbols);
    Ok(Some(doc.to_string()))
}

pub fn script() -> Result<String, String> {
    let Some(path) = theme::file() else {
        return Ok(String::new());
    };
    let Some(data) = export(&read(&path)?)? else {
        return Ok(String::new());
    };
    let encoded = super::overrides::base64(data.as_bytes());
    Ok(format!(
        "printf '%s' '{encoded}' | base64 -d | \"$HOME/.local/bin/vega\" deploy __symbols 2>&1"
    ))
}

pub fn receive() -> Result<(), String> {
    let path = theme::file().ok_or("no config directory")?;
    let mut body = String::new();
    io::stdin()
        .read_to_string(&mut body)
        .map_err(|e| e.to_string())?;
    merge(&path, &body)
}

fn merge(path: &Path, source: &str) -> Result<(), String> {
    let symbols = section(source)?.ok_or("missing [symbols] in deployment")?;
    let meta = match fs::symlink_metadata(path) {
        Ok(m) if m.is_file() => Some(m),
        Ok(_) => return Err(format!("{} is not a regular file", path.display())),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(e.to_string()),
    };
    let original = read(path)?;
    let mut target = original
        .parse::<DocumentMut>()
        .map_err(|_| "invalid target theme.toml")?;
    // Drop the old position too. Reusing an inline or dotted key's slot
    // can put the new tables between unrelated local settings.
    target.remove("symbols");
    target.insert("symbols", symbols);
    let merged = target.to_string();
    if merged == original {
        return Ok(());
    }
    let dir = path.parent().ok_or("missing theme folder")?;
    let write = || -> io::Result<()> {
        fs::create_dir_all(dir)?;
        let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
        tmp.write_all(merged.as_bytes())?;
        // A live theme CLI can update the target during preparation.
        // Check for an intervening edit before replacing the original.
        if let Some(m) = meta {
            tmp.as_file().set_permissions(m.permissions())?;
            if !fs::symlink_metadata(path)?.is_file() || fs::read_to_string(path)? != original {
                return Err(io::Error::other("theme changed during deploy, retry"));
            }
            tmp.persist(path)?;
        } else {
            tmp.persist_noclobber(path)?;
        }
        Ok(())
    };
    write().map_err(|e| format!("cannot update {}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_symbols_travel_and_missing_is_a_noop() {
        assert_eq!(export("headless = true\n").unwrap(), None);
        assert!(export("symbols = 2").is_err());
        assert!(export("[symbols.hosts]\nlane=4").is_err());
        let body =
            export("mode = 'auto'\n# unrelated\n[symbols.hosts]\nlane = 'L' # private note\n")
                .unwrap()
                .unwrap();
        assert!(
            !body.contains("mode") && !body.contains("unrelated") && !body.contains("private note")
        );
        let target = tempfile::tempdir().unwrap();
        let path = target.path().join("vega").join("theme.toml");
        merge(&path, &body).unwrap();
        let actual = read(&path).unwrap();
        assert_eq!(actual, body);
        merge(&path, &body).unwrap();
        assert_eq!(read(&path).unwrap(), actual);
    }

    #[test]
    fn inline_source_is_readable_and_an_explicit_empty_table_clears_old_symbols() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("theme.toml");
        let prefs = "mode = 'auto' # local\n[tools.codex]\nlight = 'solar'\n";
        fs::write(&path, format!("symbols.hosts.old = 'O'\n{prefs}")).unwrap();
        let source = r#"symbols = { uac_text = "u▲c", hosts = { "test.host" = "♅₁₅" } }"#;
        merge(&path, source).unwrap();
        let text = read(&path).unwrap();
        assert!(
            text.contains("[symbols.hosts]") && text.contains(prefs),
            "{text}"
        );
        let symbols = theme::parse(&text);
        assert_eq!(symbols.host_label("test.host"), "♅₁₅");
        assert_eq!(symbols.host_label("old"), "old");
        merge(&path, source).unwrap();
        assert_eq!(read(&path).unwrap(), text);
        merge(&path, "[symbols]\n").unwrap();
        let empty = read(&path).unwrap();
        assert!(
            empty.contains("[symbols]") && empty.contains(prefs),
            "{empty}"
        );
        assert_eq!(theme::parse(&empty).host_label("test.host"), "test.host");
    }

    #[test]
    fn invalid_source_or_target_preserves_local_settings() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("theme.toml");
        for (local, bad) in [
            ("[bad", "[symbols]\nset = 'nerd'"),
            ("mode='dark'\n", "[bad"),
            ("mode='dark'\n", "mode='auto'\n"),
        ] {
            fs::write(&path, local).unwrap();
            assert!(merge(&path, bad).is_err());
            assert_eq!(read(&path).unwrap(), local);
        }
        #[cfg(unix)]
        {
            let link = dir.path().join("linked.toml");
            std::os::unix::fs::symlink(&path, &link).unwrap();
            assert!(merge(&link, "[symbols.hosts]\nlane = 'L'").is_err());
            assert!(link.is_symlink());
        }
    }
}
