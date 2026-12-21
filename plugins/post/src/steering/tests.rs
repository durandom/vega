use super::*;
use crate::steering::intent::{effective, labels, replace_labels, Action};
use serde_json::json;

struct Fake {
    rows: Vec<Value>,
    writes: usize,
    drop_write: bool,
    lose_read: bool,
    fail_read: bool,
    write_conflict: bool,
}
impl Fake {
    fn new() -> Self {
        Self {
            rows: vec![
                json!({"id":"epic","issue_type":"epic","status":"open","labels":["keep"]}),
                child("a"),
                child("b"),
            ],
            writes: 0,
            drop_write: false,
            lose_read: false,
            fail_read: false,
            write_conflict: false,
        }
    }
    fn row(&self, id: &str) -> &Value {
        self.rows.iter().find(|r| r["id"] == id).unwrap()
    }
    fn row_mut(&mut self, id: &str) -> &mut Value {
        self.rows.iter_mut().find(|r| r["id"] == id).unwrap()
    }
    fn intent(&self, store: &Store, id: &str) -> crate::steering::intent::Intent {
        effective(self.row(id), &self.rows, &store.events("p").unwrap())
    }
}
fn child(id: &str) -> Value {
    json!({"id":id,"issue_type":"task","status":"open","labels":["keep"],"dependencies":[{"type":"parent-child","depends_on_id":"epic"}]})
}
impl Beads for Fake {
    fn read(&mut self) -> Result<Vec<Value>, ApiError> {
        if self.fail_read {
            self.fail_read = false;
            return Err(error("read failed"));
        }
        Ok(self.rows.clone())
    }
    fn replace(&mut self, id: &str, _old: &[String], new: &[String]) -> Result<(), ApiError> {
        self.writes += 1;
        if self.drop_write {
            return Err(error("write failed"));
        }
        replace_labels(self.row_mut(id), new);
        if self.write_conflict {
            replace_labels(self.row_mut(id), &["steer:go".into(), "steer:hold".into()]);
        }
        if self.lose_read {
            self.lose_read = false;
            self.fail_read = true;
            return Err(error("reply lost"));
        }
        Ok(())
    }
}
fn confirm(store: &Store, bd: &mut Fake, id: &str, action: Action) -> Value {
    let p = preview(store, bd, "p", id, action).unwrap();
    let r = apply(store, bd, "p", p["id"].as_str().unwrap()).unwrap();
    assert_eq!(r["status"], "applied");
    r
}
#[test]
fn first_click_is_preview_second_confirms_and_replays_do_not_write() {
    let store = Store::memory();
    let mut bd = Fake::new();
    let p = preview(&store, &mut bd, "p", "a", Action::Go).unwrap();
    assert_eq!(bd.writes, 0);
    assert_eq!(bd.intent(&store, "a").value, "unknown");
    let id = p["id"].as_str().unwrap();
    assert_eq!(
        apply(&store, &mut bd, "p", id).unwrap()["status"],
        "applied"
    );
    assert_eq!(bd.writes, 1);
    assert!(bd.row("a")["labels"]
        .as_array()
        .unwrap()
        .iter()
        .any(|v| v == "keep"));
    assert_eq!(
        apply(&store, &mut bd, "p", id).unwrap()["status"],
        "applied"
    );
    assert_eq!(bd.writes, 1);
}
#[test]
fn changed_children_require_a_new_confirmation_and_later_children_stay_unapproved() {
    let store = Store::memory();
    let mut bd = Fake::new();
    bd.row_mut("b")["dependencies"]
        .as_array_mut()
        .unwrap()
        .push(json!({"type":"blocks","depends_on_id":"missing"}));
    bd.rows
        .push(json!({"id":"nested","issue_type":"epic","status":"open","parent":"epic"}));
    bd.rows.push(json!({"id":"decision","issue_type":"task","status":"open","parent":"epic","labels":["slayer-decision"]}));
    let p = preview(&store, &mut bd, "p", "epic", Action::Go).unwrap();
    assert_eq!(p["children"].as_array().unwrap().len(), 2);
    assert_eq!(p["exclusions"].as_array().unwrap().len(), 2);
    assert_eq!(p["blockers"][0]["id"], "b");
    bd.rows.push(child("late"));
    let changed = apply(&store, &mut bd, "p", p["id"].as_str().unwrap()).unwrap();
    assert_eq!(changed["status"], "changed");
    assert_eq!(bd.writes, 0);
    assert_eq!(changed["children"].as_array().unwrap().len(), 3);
    apply(&store, &mut bd, "p", changed["id"].as_str().unwrap()).unwrap();
    assert_eq!(bd.intent(&store, "b").value, "go"); // blocked work is still in the confirmed batch
    bd.rows.push(child("later"));
    assert_eq!(bd.intent(&store, "later").value, "unknown");
    assert!(
        labels(bd.row("a")).is_empty(),
        "epic Go never writes child labels"
    );
}
#[test]
fn hold_wins_for_later_descendants_and_clear_preserves_direct_go() {
    let store = Store::memory();
    let mut bd = Fake::new();
    confirm(&store, &mut bd, "a", Action::Go);
    bd.row_mut("a")["status"] = json!("in_progress");
    bd.row_mut("a")["assignee"] = json!("worker");
    confirm(&store, &mut bd, "epic", Action::Hold);
    bd.rows.push(child("late"));
    assert_eq!(bd.intent(&store, "late").value, "hold");
    assert!(bd.intent(&store, "a").checkpoint_pending);
    let p = preview(&store, &mut bd, "p", "epic", Action::Clear).unwrap();
    assert_eq!(p["reemerging_go"][0]["id"], "a");
    apply(&store, &mut bd, "p", p["id"].as_str().unwrap()).unwrap();
    assert_eq!(bd.intent(&store, "a").value, "go");
    assert_eq!(labels(bd.row("a")), vec!["steer:go"]);
}
#[test]
fn clearing_child_opts_out_only_of_existing_batch_and_hold_cannot_be_cleared_on_child() {
    let store = Store::memory();
    let mut bd = Fake::new();
    confirm(&store, &mut bd, "epic", Action::Go);
    confirm(&store, &mut bd, "a", Action::Clear);
    assert_eq!(bd.intent(&store, "a").value, "unknown");
    assert_eq!(bd.intent(&store, "b").value, "go");
    confirm(&store, &mut bd, "epic", Action::Go); // explicitly confirmed replacement batch
    assert_eq!(bd.intent(&store, "a").value, "go");
    confirm(&store, &mut bd, "epic", Action::Hold);
    confirm(&store, &mut bd, "a", Action::Clear);
    assert_eq!(bd.intent(&store, "a").value, "hold");
}
#[test]
fn external_labels_and_missing_expected_labels_conflict_and_retain_hold_until_repaired() {
    let store = Store::memory();
    let mut bd = Fake::new();
    replace_labels(bd.row_mut("a"), &["steer:go".into()]);
    assert_eq!(bd.intent(&store, "a").value, "conflict");
    confirm(&store, &mut bd, "a", Action::Hold);
    replace_labels(bd.row_mut("a"), &[]);
    assert_eq!(bd.intent(&store, "a").value, "hold");
    assert!(!bd.intent(&store, "a").conflicts.is_empty());
    confirm(&store, &mut bd, "a", Action::Clear);
    assert!(bd.intent(&store, "a").conflicts.is_empty());
    replace_labels(
        bd.row_mut("a"),
        &[
            "steer:go".into(),
            "steer:hold".into(),
            "steer:unknown".into(),
        ],
    );
    assert_eq!(bd.intent(&store, "a").value, "hold");
    assert!(!bd.intent(&store, "a").conflicts.is_empty());
}
#[test]
fn observed_close_retires_batch_grant_across_reopen_until_fresh_direct_go() {
    let store = Store::memory();
    let mut bd = Fake::new();
    confirm(&store, &mut bd, "epic", Action::Go);
    bd.row_mut("a")["status"] = json!("closed");
    bd.row_mut("a")["closed_at"] = json!("closed-once");
    reconcile(&store, &bd.rows, "p").unwrap();
    bd.row_mut("a")["status"] = json!("open");
    bd.row_mut("a")["closed_at"] = Value::Null;
    assert_eq!(bd.intent(&store, "a").value, "unknown");
    confirm(&store, &mut bd, "a", Action::Go);
    assert_eq!(bd.intent(&store, "a").value, "go");
    bd.row_mut("b")["closed_at"] = json!("closed-between-scans");
    reconcile(&store, &bd.rows, "p").unwrap();
    assert_eq!(bd.intent(&store, "b").value, "unknown");
}
#[test]
fn restart_reconciles_pending_by_id_without_a_duplicate_write() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("steering.sqlite");
    let mut bd = Fake::new();
    let id;
    {
        let store = Store::open(&file).unwrap();
        let p = preview(&store, &mut bd, "p", "a", Action::Hold).unwrap();
        id = p["id"].as_str().unwrap().to_string();
        bd.lose_read = true;
        assert_eq!(
            apply(&store, &mut bd, "p", &id).unwrap()["status"],
            "pending"
        );
        assert_eq!(
            store.events("p").unwrap().last().unwrap().outcome,
            "pending"
        );
        assert!(
            Store::open(&file).is_err(),
            "second owner operation must not race the writer"
        );
    }
    let store = Store::open(&file).unwrap();
    assert_eq!(
        apply(&store, &mut bd, "p", &id).unwrap()["status"],
        "applied"
    );
    assert_eq!(bd.writes, 1);
    assert_eq!(bd.intent(&store, "a").value, "hold");
}
#[test]
fn unfinished_go_never_loses_the_previous_hold_and_can_be_rechecked_after_restart() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("steering.sqlite");
    let mut bd = Fake::new();
    let id;
    {
        let store = Store::open(&file).unwrap();
        confirm(&store, &mut bd, "a", Action::Hold);
        let p = preview(&store, &mut bd, "p", "a", Action::Go).unwrap();
        id = p["id"].as_str().unwrap().to_string();
        bd.drop_write = true;
        assert_eq!(
            apply(&store, &mut bd, "p", &id).unwrap()["status"],
            "pending"
        );
    }
    let store = Store::open(&file).unwrap();
    reconcile(&store, &bd.rows, "p").unwrap();
    assert_eq!(bd.intent(&store, "a").value, "hold");
    bd.drop_write = false;
    assert_eq!(
        apply(&store, &mut bd, "p", &id).unwrap()["status"],
        "applied"
    );
    assert_eq!(bd.intent(&store, "a").value, "go");
}

#[test]
fn a_fresh_batch_can_replace_a_retired_direct_go_after_observed_reopen() {
    let store = Store::memory();
    let mut bd = Fake::new();
    confirm(&store, &mut bd, "a", Action::Go);
    bd.row_mut("a")["status"] = json!("closed");
    reconcile(&store, &bd.rows, "p").unwrap();
    bd.row_mut("a")["status"] = json!("open");
    assert_eq!(bd.intent(&store, "a").value, "unknown");
    confirm(&store, &mut bd, "epic", Action::Go);
    assert_eq!(bd.intent(&store, "a").value, "go");
}

#[test]
fn a_conflicting_write_keeps_hold_and_needs_an_explicit_new_confirmation() {
    let store = Store::memory();
    let mut bd = Fake::new();
    confirm(&store, &mut bd, "a", Action::Hold);
    let p = preview(&store, &mut bd, "p", "a", Action::Go).unwrap();
    bd.write_conflict = true;
    assert_eq!(
        apply(&store, &mut bd, "p", p["id"].as_str().unwrap()).unwrap()["status"],
        "conflict"
    );
    assert_eq!(bd.intent(&store, "a").value, "hold");
    assert!(apply(&store, &mut bd, "p", p["id"].as_str().unwrap()).is_err());
    bd.write_conflict = false;
    confirm(&store, &mut bd, "a", Action::Clear);
    assert!(bd.intent(&store, "a").conflicts.is_empty());
}

#[test]
fn clearing_an_epic_previews_members_that_moved_after_the_go_snapshot() {
    let store = Store::memory();
    let mut bd = Fake::new();
    confirm(&store, &mut bd, "epic", Action::Go);
    bd.row_mut("a")["dependencies"] = json!([]);
    assert_eq!(bd.intent(&store, "a").value, "go");
    let p = preview(&store, &mut bd, "p", "epic", Action::Clear).unwrap();
    assert!(p["children"]
        .as_array()
        .unwrap()
        .iter()
        .any(|c| c["id"] == "a"));
    apply(&store, &mut bd, "p", p["id"].as_str().unwrap()).unwrap();
    assert_eq!(bd.intent(&store, "a").value, "unknown");
}

#[test]
fn an_observed_unattributed_hold_survives_label_reversion_and_restart() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("steering.sqlite");
    let mut bd = Fake::new();
    {
        let store = Store::open(&file).unwrap();
        confirm(&store, &mut bd, "epic", Action::Go);
        replace_labels(bd.row_mut("a"), &["steer:hold".into()]);
        reconcile(&store, &bd.rows, "p").unwrap();
        replace_labels(bd.row_mut("a"), &[]);
        reconcile(&store, &bd.rows, "p").unwrap();
        assert_eq!(bd.intent(&store, "a").value, "hold");
    }
    let store = Store::open(&file).unwrap();
    assert_eq!(bd.intent(&store, "a").value, "hold");
    confirm(&store, &mut bd, "a", Action::Clear);
    assert!(bd.intent(&store, "a").conflicts.is_empty());
    assert_eq!(bd.intent(&store, "a").value, "unknown"); // Clear opts out of the old epic batch
    confirm(&store, &mut bd, "a", Action::Go);
    assert_eq!(bd.intent(&store, "a").value, "go");
}
