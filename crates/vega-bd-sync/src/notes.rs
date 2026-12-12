//! Conservative three-way resolution of appended issue notes. No LWW policy.
use serde_json::{Map, Value};

fn ident(s: &str) -> String {
    format!("`{}`", s.replace('`', "``"))
}

fn literal(v: &Value) -> Option<String> {
    match v {
        Value::Null => Some("NULL".into()),
        // Hex avoids SQL modes changing backslash or quote interpretation.
        Value::String(s) => Some(format!(
            "CONVERT(X'{}' USING utf8mb4)",
            s.as_bytes()
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>()
        )),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(u8::from(*b).to_string()),
        _ => None,
    }
}

fn appended(base: &Value, ours: &Value, theirs: &Value) -> Option<Value> {
    let (b, o, t) = (base.as_str()?, ours.as_str()?, theirs.as_str()?);
    let (our_tail, their_tail) = (o.strip_prefix(b)?, t.strip_prefix(b)?);
    Some(Value::String(if o == t {
        o.to_string()
    } else {
        format!("{b}{their_tail}{our_tail}")
    }))
}

/// One row's updates and guarded conflict removal, or decline the entire merge.
/// Every ordinary cell must have an unambiguous three-way result. Timestamps
/// use max, like bd's field merge; all other contested cells decline.
fn plan(row: &Map<String, Value>) -> Option<Vec<String>> {
    if row.get("our_diff_type")?.as_str()? != "modified"
        || row.get("their_diff_type")?.as_str()? != "modified"
        || row.get("base_id")?.is_null()
        || row.get("base_id")? != row.get("our_id")?
        || row.get("base_id")? != row.get("their_id")?
    {
        return None;
    }
    let mut assignments = Vec::new();
    let mut original = Vec::new();
    let mut resolved = Vec::new();
    let mut has_notes = false;
    for (key, b) in row {
        let Some(col) = key.strip_prefix("base_") else {
            continue;
        };
        let o = row.get(&format!("our_{col}"))?;
        let t = row.get(&format!("their_{col}"))?;
        let merged = if col == "notes" {
            has_notes = true;
            appended(b, o, t)?
        } else if o == t || t == b {
            o.clone()
        } else if o == b {
            t.clone()
        } else if col == "updated_at" {
            // Fixed-width SQL datetime strings sort chronologically.
            Value::String(std::cmp::max(o.as_str()?, t.as_str()?).into())
        } else {
            return None;
        };
        let name = ident(col);
        assignments.push(format!("i.{name} = {}", literal(&merged)?));
        original.push(format!("BINARY i.{name} <=> BINARY {}", literal(o)?));
        resolved.push(format!("BINARY i.{name} <=> BINARY {}", literal(&merged)?));
    }
    if !has_notes {
        return None;
    }
    let conflict = if let Some(id) = row.get("dolt_conflict_id") {
        format!("BINARY c.dolt_conflict_id = BINARY {}", literal(id)?)
    } else {
        // Older Dolt versions identify a conflict by source root and row key.
        format!(
            "BINARY c.from_root_ish = BINARY {} AND BINARY c.our_id = BINARY {}",
            literal(row.get("from_root_ish")?)?,
            literal(row.get("our_id")?)?
        )
    };
    Some(vec![
        format!("SET @@dolt_allow_commit_conflicts = 1; UPDATE issues i JOIN dolt_conflicts_issues c ON i.id = c.our_id SET {} WHERE {conflict} AND {}", assignments.join(", "), original.join(" AND ")),
        format!("SET @@dolt_allow_commit_conflicts = 1; DELETE c FROM dolt_conflicts_issues c JOIN issues i ON i.id = c.our_id WHERE {conflict} AND {}", resolved.join(" AND ")),
    ])
}

fn rows(out: &str) -> Result<Vec<Value>, String> {
    let v: Value = serde_json::from_str(out).map_err(|e| format!("conflict query: {e}"))?;
    if v.as_object().is_some_and(Map::is_empty) {
        return Ok(Vec::new());
    }
    // bd sql --json returns an array; dolt sql -r json wraps it in rows.
    v.as_array()
        .or_else(|| v.get("rows").and_then(Value::as_array))
        .cloned()
        .ok_or_else(|| "invalid conflict query result".into())
}

/// bd's MySQL driver serializes datetime values as RFC3339, whereas SQL casts
/// them to a space-separated string. Cast time columns on the server so byte
/// guards compare the exact same representation, including fractional seconds.
fn conflict_query(columns: &[Value]) -> Result<String, String> {
    let columns: Option<Vec<_>> = columns
        .iter()
        .map(|c| {
            let name = ident(c.get("Field")?.as_str()?);
            let ty = c.get("Type")?.as_str()?.to_ascii_lowercase();
            Some(
                if ["date", "time", "year"]
                    .iter()
                    .any(|prefix| ty.starts_with(prefix))
                {
                    format!("CAST({name} AS CHAR) AS {name}")
                } else {
                    name
                },
            )
        })
        .collect();
    let columns = columns
        .filter(|c| !c.is_empty())
        .ok_or("invalid conflict schema")?;
    Ok(format!(
        "SELECT {} FROM dolt_conflicts_issues",
        columns.join(", ")
    ))
}

/// bd aborts its unresolved merge. Re-open the already fetched remote merge
/// with conflicts persisted, then inspect *all* conflicts before changing rows.
/// Every failure aborts recovery's merge, restoring the pre-merge working set.
pub fn recover(mut sql: impl FnMut(&str) -> Result<String, String>) -> Result<(), String> {
    let result = recover_merge(&mut sql);
    if let Err(reason) = result {
        return match sql("CALL DOLT_MERGE('--abort')") {
            Ok(_) => Err(reason),
            Err(abort) => Err(format!("{reason}; merge abort failed: {abort}")),
        };
    }
    Ok(())
}

fn recover_merge(sql: &mut impl FnMut(&str) -> Result<String, String>) -> Result<(), String> {
    sql("SET @@dolt_allow_commit_conflicts = 1; CALL DOLT_MERGE('origin/main')")?;
    let tables = rows(&sql("SELECT * FROM dolt_conflicts")?)?;
    if tables
        .iter()
        .any(|r| r.get("table").and_then(Value::as_str) != Some("issues"))
    {
        return Err("conflicts outside issues; operator resolution required".into());
    }
    if !rows(&sql("SELECT * FROM dolt_schema_conflicts")?)?.is_empty() {
        return Err("schema conflicts; operator resolution required".into());
    }
    if tables.is_empty() {
        return Ok(());
    }
    let columns = rows(&sql("SHOW COLUMNS FROM dolt_conflicts_issues")?)?;
    let conflicts = rows(&sql(&conflict_query(&columns)?)?)?;
    if conflicts.is_empty() {
        return Err("no issue conflict rows found".into());
    }
    let plans: Option<Vec<_>> = conflicts.iter().map(|r| plan(r.as_object()?)).collect();
    let plans =
        plans.ok_or("non-append notes or other contested cells; operator resolution required")?;
    for statements in plans {
        for statement in statements {
            sql(&statement)?;
        }
    }
    if !rows(&sql("SELECT * FROM dolt_conflicts")?)?.is_empty() {
        return Err(
            "conflicts changed during notes resolution; operator resolution required".into(),
        );
    }
    sql("CALL DOLT_COMMIT('-am', 'vega: merge appended issue notes')")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn row() -> Map<String, Value> {
        json!({"base_id":"b", "our_id":"b", "their_id":"b", "dolt_conflict_id":"c", "our_diff_type":"modified", "their_diff_type":"modified", "base_notes":"base", "our_notes":"base\nours", "their_notes":"base\ntheirs", "base_title":"title", "our_title":"title", "their_title":"title", "base_updated_at":"2026-01-01", "our_updated_at":"2026-01-02", "their_updated_at":"2026-01-03"}).as_object().unwrap().clone()
    }

    #[test]
    fn time_columns_are_cast_before_bd_json_serialization() {
        let query = conflict_query(&[
            json!({"Field":"base_notes", "Type":"text"}),
            json!({"Field":"base_updated_at", "Type":"datetime(6)"}),
            json!({"Field":"our_closed_at", "Type":"timestamp"}),
        ])
        .unwrap();
        assert_eq!(query, "SELECT `base_notes`, CAST(`base_updated_at` AS CHAR) AS `base_updated_at`, CAST(`our_closed_at` AS CHAR) AS `our_closed_at` FROM dolt_conflicts_issues");
    }

    #[test]
    fn preserves_tails_and_declines_edits_and_other_contested_cells() {
        assert_eq!(
            appended(&json!("base"), &json!("base\nours"), &json!("base\ntheirs")),
            Some(json!("base\ntheirs\nours"))
        );
        assert_eq!(
            appended(&json!(""), &json!("one"), &json!("two")),
            Some(json!("twoone"))
        );
        assert_eq!(
            appended(&json!("x"), &json!("xy"), &json!("xy")),
            Some(json!("xy"))
        );
        assert!(plan(&row()).is_some());
        for (key, value) in [
            ("our_notes", json!("rewritten")),
            ("their_title", json!("other")),
            ("base_id", Value::Null),
            ("our_diff_type", json!("removed")),
        ] {
            let mut r = row();
            if key == "their_title" {
                r.insert("our_title".into(), json!("ours"));
            }
            r.insert(key.into(), value);
            assert!(plan(&r).is_none(), "{key}");
        }
    }

    #[test]
    fn resolves_real_dolt_notes_and_stops_on_other_cells() {
        let Some(dolt) = crate::bd::testsrv::dolt() else {
            return;
        };
        for failure in [
            "none",
            "title",
            "notes",
            "open_result",
            "query",
            "write",
            "delete",
            "changed",
            "commit",
        ] {
            let tmp = tempfile::tempdir().unwrap();
            let run = |args: &[&str]| {
                let mut c = std::process::Command::new(&dolt);
                c.current_dir(tmp.path()).args(args);
                let r = crate::bd::run(c, std::time::Duration::from_secs(30));
                assert!(r.ok, "{args:?}: {}", r.out);
                r.out
            };
            run(&["init", "--name", "test", "--email", "t@t"]);
            run(&["sql", "-q", "CREATE TABLE issues(id varchar(30) PRIMARY KEY, title text, notes text, updated_at datetime); INSERT INTO issues VALUES('b','title','base','2026-01-01')"]);
            run(&["commit", "-Am", "base"]);
            run(&["branch", "peer"]);
            run(&["sql", "-q", "UPDATE issues SET notes='base\nours', title='ours', updated_at='2026-01-02' WHERE id='b'"]);
            run(&["commit", "-Am", "ours"]);
            run(&["checkout", "peer"]);
            run(&[
                "sql",
                "-q",
                if failure == "title" {
                    "UPDATE issues SET notes='base\ntheirs', title='theirs', updated_at='2026-01-03' WHERE id='b'"
                } else if failure == "notes" {
                    "UPDATE issues SET notes='rewritten', updated_at='2026-01-03' WHERE id='b'"
                } else {
                    "UPDATE issues SET notes='base\ntheirs', updated_at='2026-01-03' WHERE id='b'"
                },
            ]);
            run(&["commit", "-Am", "theirs"]);
            run(&["branch", "origin/main"]);
            run(&["checkout", "main"]);
            let original =
                rows(&run(&["sql", "-r", "json", "-q", "SELECT * FROM issues"])).unwrap();
            let original_head = run(&["sql", "-r", "json", "-q", "SELECT HASHOF('HEAD') AS head"]);
            let mut conflict_reads = 0;
            let result = recover(|q| {
                if q == "SELECT * FROM dolt_conflicts" {
                    conflict_reads += 1;
                    if failure == "changed" && conflict_reads == 2 {
                        return Ok(r#"[{"table":"issues"}]"#.into());
                    }
                }
                if (failure == "query" && q == "SELECT * FROM dolt_schema_conflicts")
                    || (failure == "write" && q.contains("UPDATE issues"))
                    || (failure == "delete" && q.contains("DELETE c FROM"))
                    || (failure == "commit" && q.starts_with("CALL DOLT_COMMIT"))
                {
                    return Err(format!("injected {failure} failure"));
                }
                let mut c = std::process::Command::new(&dolt);
                c.current_dir(tmp.path())
                    .args(["sql", "-r", "json", "-q", q]);
                let r = crate::bd::run(c, std::time::Duration::from_secs(30));
                if r.ok && failure == "open_result" && q.contains("DOLT_MERGE('origin/main')") {
                    Err("injected lost merge response".into())
                } else if r.ok {
                    Ok(r.out)
                } else {
                    Err(r.out)
                }
            });
            if failure != "none" {
                assert!(result.is_err(), "{failure}");
                assert!(
                    rows(&run(&[
                        "sql",
                        "-r",
                        "json",
                        "-q",
                        "SELECT * FROM dolt_conflicts"
                    ]))
                    .unwrap()
                    .is_empty(),
                    "{failure}: conflicts must be cleared"
                );
                assert!(
                    rows(&run(&[
                        "sql",
                        "-r",
                        "json",
                        "-q",
                        "SELECT * FROM dolt_status"
                    ]))
                    .unwrap()
                    .is_empty(),
                    "{failure}: working set must be clean"
                );
                assert_eq!(
                    rows(&run(&["sql", "-r", "json", "-q", "SELECT * FROM issues"])).unwrap(),
                    original,
                    "{failure}: restore original issues"
                );
                assert_eq!(
                    run(&["sql", "-r", "json", "-q", "SELECT HASHOF('HEAD') AS head"]),
                    original_head,
                    "{failure}: HEAD must not change"
                );
            } else {
                assert!(result.is_ok(), "{result:?}");
                let actual =
                    rows(&run(&["sql", "-r", "json", "-q", "SELECT * FROM issues"])).unwrap();
                assert_eq!(actual[0]["notes"], "base\ntheirs\nours");
                assert_eq!(actual[0]["title"], "ours");
                assert_eq!(actual[0]["updated_at"], "2026-01-03 00:00:00");
                assert!(rows(&run(&[
                    "sql",
                    "-r",
                    "json",
                    "-q",
                    "SELECT * FROM dolt_conflicts"
                ]))
                .unwrap()
                .is_empty());
                assert_eq!(rows(&run(&["sql", "-r", "json", "-q", "SELECT COUNT(*) AS n FROM dolt_commit_ancestors WHERE commit_hash=HASHOF('HEAD')"])).unwrap()[0]["n"], 2);
            }
        }
    }

    #[test]
    fn other_tables_stop_before_any_resolution_write() {
        let mut calls = Vec::new();
        assert!(recover(|q| {
            calls.push(q.to_string());
            Ok(if q == "SELECT * FROM dolt_conflicts" {
                r#"[{"table":"dependencies"}]"#
            } else {
                "[]"
            }
            .into())
        })
        .is_err());
        assert_eq!(calls.len(), 3);
        assert_eq!(calls.last().unwrap(), "CALL DOLT_MERGE('--abort')");
    }

    #[test]
    fn abort_failure_keeps_the_original_reason() {
        let error = recover(|q| {
            if q == "CALL DOLT_MERGE('--abort')" {
                Err("cleanup unavailable".into())
            } else if q == "SELECT * FROM dolt_conflicts" {
                Ok(r#"[{"table":"dependencies"}]"#.into())
            } else {
                Ok("[]".into())
            }
        })
        .unwrap_err();
        assert!(error.contains("conflicts outside issues"));
        assert!(error.contains("merge abort failed: cleanup unavailable"));
    }
}
