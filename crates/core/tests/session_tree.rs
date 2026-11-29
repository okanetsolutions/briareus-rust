//! Port of tests/core_session_tree_tests.c.

use briareus_core::Json;
use briareus_core::models::{Session, sessions_parse};
use briareus_core::session_tree::*;

fn list(text: &str) -> Vec<Session> {
    sessions_parse(&Json::parse_str(text).unwrap()).unwrap()
}

/// "id:depth:workers" for each row, comma separated.
fn shape(rows: &[SessionNode], sessions: &[Session]) -> String {
    rows.iter()
        .map(|r| format!("{}:{}:{}", sessions[r.index].id(), r.depth, r.workers))
        .collect::<Vec<_>>()
        .join(",")
}

#[test]
fn session_tree_places_workers_after_their_orchestrator_in_list_order() {
    let items = list(concat!(
        r#"[{"status":"idle","id":"w2","parentId":"o1"},{"status":"idle","id":"a"},{"status":"idle","id":"o1","orchestrator":true},"#,
        r#"{"status":"idle","id":"w1","parentId":"o1"},{"status":"idle","id":"b","parentId":""},{"status":"idle","id":"w3","parentId":"o2"}]"#
    ));
    let rows = sessions_nested(&items);
    // A worker whose orchestrator is not on the list, and an empty parent, stay at the top level.
    assert_eq!(shape(&rows, &items), "a:0:0,o1:0:2,w2:1:0,w1:1:0,b:0:0,w3:0:0");
    assert!(sessions_nested(&[]).is_empty());
}

#[test]
fn session_tree_nests_orchestrators_at_any_depth_and_breaks_cycles_at_their_first_row_each_row_once() {
    let items = list(concat!(
        r#"[{"status":"idle","id":"o1"},{"status":"idle","id":"o2","parentId":"o1"},{"status":"idle","id":"w","parentId":"o2"},"#,
        r#"{"status":"idle","id":"x","parentId":"y"},{"status":"idle","id":"y","parentId":"x"},{"status":"idle","id":"self","parentId":"self"}]"#
    ));
    let rows = sessions_nested(&items);
    assert_eq!(rows.len(), 6);
    assert_eq!(shape(&rows, &items), "o1:0:1,o2:1:1,w:2:0,self:0:0,x:0:1,y:1:0");
}

const FOLDING: &str = concat!(
    r#"[{"status":"idle","id":"o1"},{"status":"idle","id":"o2","parentId":"o1"},{"status":"idle","id":"w","parentId":"o2"},{"status":"idle","id":"a"},"#,
    r#"{"status":"idle","id":"o3"},{"status":"idle","id":"v","parentId":"o3"},{"status":"idle","id":"u","parentId":"o3"}]"#
);

fn folded(items: &[Session], ids: &[&str], keep: Option<usize>) -> String {
    let mut folds = SessionFolds::default();
    for id in ids {
        folds.toggle(id);
    }
    let mut rows = sessions_nested(items);
    let n = sessions_folded(&mut rows, items, &folds, keep);
    assert_eq!(n, rows.len());
    shape(&rows, items)
}

#[test]
fn session_tree_folding_hides_everything_under_a_folded_orchestrator() {
    let items = list(FOLDING);
    assert_eq!(folded(&items, &[], None), "o1:0:1,o2:1:1,w:2:0,a:0:0,o3:0:2,v:1:0,u:1:0");
    assert_eq!(folded(&items, &["o1"], None), "o1:0:1,a:0:0,o3:0:2,v:1:0,u:1:0");
    assert_eq!(folded(&items, &["o2", "o3"], None), "o1:0:1,o2:1:1,a:0:0,o3:0:2");
    // Folding a conversation with no workers hides nothing.
    assert_eq!(folded(&items, &["a"], None), "o1:0:1,o2:1:1,w:2:0,a:0:0,o3:0:2,v:1:0,u:1:0");
}

#[test]
fn session_tree_folding_keeps_the_open_conversation_and_the_orchestrators_above_it() {
    let items = list(FOLDING);
    // The open worker stays under its folded orchestrator; its sibling stays hidden.
    assert_eq!(folded(&items, &["o3"], Some(6)), "o1:0:1,o2:1:1,w:2:0,a:0:0,o3:0:2,u:1:0");
    // Two levels down, the orchestrator between them stays too.
    assert_eq!(folded(&items, &["o1"], Some(2)), "o1:0:1,o2:1:1,w:2:0,a:0:0,o3:0:2,v:1:0,u:1:0");
    assert_eq!(folded(&items, &["o1", "o3"], Some(1)), "o1:0:1,o2:1:1,a:0:0,o3:0:2");
    // An open conversation already on show changes nothing.
    assert_eq!(folded(&items, &["o1"], Some(3)), "o1:0:1,a:0:0,o3:0:2,v:1:0,u:1:0");
}

#[test]
fn session_tree_folds_toggle_by_conversation_id() {
    let mut folds = SessionFolds::default();
    folds.toggle("o1");
    folds.toggle("o2");
    assert!(folds.contains("o1"));
    assert!(folds.contains("o2"));
    assert!(!folds.contains("o3"));
    folds.toggle("o1");
    assert!(!folds.contains("o1"));
    assert!(folds.contains("o2"));
    assert_eq!(folds.count(), 1);
    // session_folds_free has no counterpart: dropping releases the ids.
}
