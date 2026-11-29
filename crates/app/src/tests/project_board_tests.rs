//! The Board tab (app/project_board*.c): the board case of tests/app_repository_errors_tests.c, plus the columns and
//! cards, the header, the assignee filter, and moving a card (at once, on GitHub, put back on a refusal, kept where it
//! went by a read that lags behind).

use crate::doc::Doc;
use crate::project::board::BoardTab;
use crate::project::board::internal::{A_CARD, A_CLEAR_FILTER, SETTLING};
use crate::project::{ProjectTab, TabScreen};
use crate::screens::{Cx, DragPhase, HeaderInfo, ScreenRef};
use crate::store;
use crate::testing::{ScreenFixture, action, draw};
use briareus_core::models::{Project, Route};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::POINT;

const BASE: i32 = 1000;

fn route(method: &str, path: &str) -> Route {
    Route { method: method.into(), path: path.into(), access: "read".into() }
}

fn project() -> Project {
    Project { repo: "o/r".into(), label: None, has_local: false, has_board: true }
}

fn host(project: &Project) -> ScreenRef {
    let p = project.clone();
    TabScreen::new(Some("board:o/r"), "Board", move |host| BoardTab::new(&p, host, BASE))
}

fn tab<R>(s: &ScreenRef, f: impl FnOnce(&mut BoardTab, &Cx) -> R) -> R {
    s.with_as(|h: &mut TabScreen<BoardTab>, cx| f(&mut h.tab, cx)).expect("the host is not busy")
}

fn contains(doc: &Doc, text: &str) -> bool {
    doc.items.iter().any(|i| i.text.as_deref().is_some_and(|t| t.contains(text)))
}

fn column_of(s: &ScreenRef, id: &str) -> Option<usize> {
    tab(s, |p, _| p.board.columns.iter().position(|c| c.cards.iter().any(|k| k.id.as_deref() == Some(id))))
}

/// Drains every request completion that arrives within `ms`, cancelled ones included (the C's `settle`).
fn drain(ms: u64) {
    let end = Instant::now() + Duration::from_millis(ms);
    while Instant::now() < end {
        store::dispatch();
        std::thread::sleep(Duration::from_millis(1));
    }
}

const BOARD: &str = r#"{"project":{"title":"Roadmap","url":"https://github.com/orgs/o/projects/1"},
 "view":{"name":"Board","url":"https://github.com/orgs/o/projects/1/views/2","filter":"is:open"},
 "columns":[
  {"id":"todo","name":"Todo","color":"GRAY","sums":{"Story Points":5},"items":[
    {"id":"I1","type":"issue","repo":"o/r","number":12,"title":"Fix the login","state":"open","assignees":[{"login":"ada"}],"fields":[{"name":"Story Points","value":3},{"name":"Priority","value":"P1","color":"RED"}]},
    {"id":"I2","type":"issue","repo":"o/r","number":13,"title":"Write the docs","state":"open","assignees":[{"login":"grace"}],"fields":[{"name":"Story Points","value":2}]},
    {"id":"X1","type":"issue","repo":"o/other","number":7,"title":"Someone else's","state":"open"}]},
  {"id":"done","name":"Done","color":"GREEN","items":[
    {"id":"P1","type":"pull","repo":"o/r","number":14,"title":"Ship it","state":"merged"}]},
  {"id":null,"name":"No Status","items":[]}]}"#;

/// The board once GitHub has card I1 in Done.
const BOARD_MOVED: &str = r#"{"project":{"title":"Roadmap"},"view":{"name":"Board"},
 "columns":[
  {"id":"todo","name":"Todo","items":[
    {"id":"I2","type":"issue","repo":"o/r","number":13,"title":"Write the docs","state":"open"}]},
  {"id":"done","name":"Done","items":[
    {"id":"P1","type":"pull","repo":"o/r","number":14,"title":"Ship it","state":"merged"},
    {"id":"I1","type":"issue","repo":"o/r","number":12,"title":"Fix the login","state":"open"}]},
  {"id":null,"name":"No Status","items":[]}]}"#;

#[test]
fn board_errors_wait_for_explicit_refresh() {
    let errors = ["no GitHub token for o/r", "GitHub account registry is unavailable; initialize it before use"];
    for error in errors {
        let mut f = ScreenFixture::new(vec![route("GET", "/project-board")]);
        {
            let mut st = f.state();
            st.read_status = 503;
            st.read_response = Some(format!(r#"{{"error":"{error}"}}"#));
        }
        let s = host(&project());
        f.mount(&s);
        tab(&s, |p, cx| p.open(cx));
        f.pump(1);
        for _ in 0..20 {
            assert!(contains(&draw(&s), error));
        }
        assert!(tab(&s, |p, _| p.req.is_none()));
        drain(400);
        assert_eq!(f.reads(), 1);
        tab(&s, |p, cx| p.refresh(cx));
        f.pump(1);
        assert!(contains(&draw(&s), error));
        assert_eq!(f.reads(), 2);
        s.destroy();
    }
}

#[test]
fn columns_cards_header_and_this_projects_cards_only() {
    let mut f = ScreenFixture::new(vec![route("GET", "/project-board")]);
    let urls = Arc::new(Mutex::new(Vec::<String>::new()));
    let seen = urls.clone();
    f.wrap_transport(move |inner, r| {
        seen.lock().unwrap().push(r.url.to_string());
        inner.round_trip(r)
    });
    f.state().read_response = Some(BOARD.into());
    let s = host(&project());
    f.mount(&s);
    tab(&s, |p, cx| p.open(cx));
    f.pump(1);
    assert!(urls.lock().unwrap()[0].contains("/project-board?repo=o%2Fr"), "{:?}", urls.lock().unwrap());
    let doc = draw(&s);
    for text in ["Todo 2", "Done 1", "No Status 0", "Fix the login", "r #12", "Ship it", "Filtered by is:open", "No items"] {
        assert!(contains(&doc, text), "{text}");
    }
    // Only this project's cards, and the column's totals are theirs.
    assert!(!contains(&doc, "Someone else's"));
    assert!(contains(&doc, "Story Points: 5"));
    let mut info = HeaderInfo::default();
    tab(&s, |p, cx| p.header(cx, &mut info));
    assert_eq!(info.subtitle, "Roadmap \u{00B7} Board \u{00B7} 3 items");
    assert_eq!(info.buttons.len(), 2);
    assert_eq!(info.buttons[0].label, "All assignees \u{25BE}");
    // Opening it again reads nothing more; refreshing reads past the server's cache.
    tab(&s, |p, cx| p.open(cx));
    tab(&s, |p, cx| p.refresh(cx));
    f.pump(1);
    assert!(urls.lock().unwrap()[1].contains("fresh=1"));
    // Not offered: a project with no board reads nothing.
    let none = Project { has_board: false, ..project() };
    let other = host(&none);
    f.mount(&other);
    tab(&other, |p, cx| p.open(cx));
    drain(100);
    assert_eq!(f.reads(), 2);
    s.destroy();
    other.destroy();
}

#[test]
fn the_assignee_filter_narrows_cards_and_clears() {
    let mut f = ScreenFixture::new(vec![route("GET", "/project-board")]);
    f.state().read_response = Some(BOARD.into());
    let s = host(&project());
    f.mount(&s);
    tab(&s, |p, cx| p.open(cx));
    f.pump(1);
    tab(&s, |p, _| p.assignee = Some("ada".into()));
    let doc = draw(&s);
    assert!(contains(&doc, "Fix the login"));
    assert!(!contains(&doc, "Write the docs"));
    assert!(contains(&doc, "Showing 1 of 3"));
    assert!(contains(&doc, "Todo 1"));
    assert!(contains(&doc, "Story Points: 3"));
    let mut info = HeaderInfo::default();
    tab(&s, |p, cx| p.header(cx, &mut info));
    assert_eq!(info.subtitle, "Roadmap \u{00B7} Board \u{00B7} 1 item");
    assert_eq!(info.buttons[0].label, "ada \u{25BE}");
    action(&s, BASE + A_CLEAR_FILTER, 0);
    assert!(tab(&s, |p, _| p.assignee.is_none()));
    assert!(contains(&draw(&s), "Write the docs"));
    s.destroy();
}

/// Drags card I1 (Todo's first) over Done and drops it there.
fn drag_i1_to_done(s: &ScreenRef) {
    draw(s);
    let (top, step) = tab(s, |p, _| (p.columns_top, p.column_step));
    let over = POINT { x: step + 20, y: top + 60 };
    tab(s, |p, cx| {
        p.drag(cx, BASE + A_CARD, 0, over, DragPhase::Move);
        assert_eq!(p.drop_column.get(), 1);
        p.drag(cx, BASE + A_CARD, 0, over, DragPhase::Drop);
        assert_eq!(p.drop_column.get(), -1);
    });
}

#[test]
fn a_dropped_card_moves_at_once_and_settles_against_a_lagging_read() {
    SETTLING.with(|s| s.borrow_mut().clear());
    let mut f = ScreenFixture::new(vec![route("GET", "/project-board"), route("POST", "/project-board/move")]);
    f.state().read_response = Some(BOARD.into());
    let s = host(&project());
    f.mount(&s);
    tab(&s, |p, cx| p.open(cx));
    f.pump(1);
    // A card over its own column lands nowhere.
    draw(&s);
    let top = tab(&s, |p, _| p.columns_top);
    tab(&s, |p, cx| p.drag(cx, BASE + A_CARD, 0, POINT { x: 20, y: top + 60 }, DragPhase::Move));
    assert_eq!(tab(&s, |p, _| p.drop_column.get()), -1);
    drag_i1_to_done(&s);
    assert_eq!(column_of(&s, "I1"), Some(1));
    assert!(tab(&s, |p, _| p.move_req.is_some()));
    // The move, then the read after it, which still has the card in Todo.
    f.pump(2);
    {
        let st = f.state();
        assert_eq!(st.method.as_deref(), Some("POST"));
        assert!(st.url.as_deref().is_some_and(|u| u.ends_with("/project-board/move")));
        let body = st.body.as_ref().expect("a JSON body");
        assert_eq!(body.get("itemId").str(), Some("I1"));
        assert_eq!(body.get("columnId").str(), Some("done"));
        assert_eq!(body.get("repo").str(), Some("o/r"));
    }
    // It stays in Done while it settles.
    assert_eq!(f.writes(), 1);
    assert_eq!(column_of(&s, "I1"), Some(1));
    assert_eq!(SETTLING.with(|m| m.borrow().len()), 1);
    // Once a read has it where it went, the read is GitHub's own.
    f.state().read_response = Some(BOARD_MOVED.into());
    tab(&s, |p, cx| p.refresh(cx));
    f.pump(1);
    assert_eq!(column_of(&s, "I1"), Some(1));
    assert_eq!(SETTLING.with(|m| m.borrow().len()), 0);
    s.destroy();
}

#[test]
fn a_refused_move_says_why_and_shows_the_board_as_github_has_it() {
    SETTLING.with(|s| s.borrow_mut().clear());
    let mut f = ScreenFixture::new(vec![route("GET", "/project-board"), route("POST", "/project-board/move")]);
    f.state().read_response = Some(BOARD.into());
    let s = host(&project());
    f.mount(&s);
    tab(&s, |p, cx| p.open(cx));
    f.pump(1);
    {
        let mut st = f.state();
        st.write_status = 422;
        st.write_response = Some(r#"{"error":"The field is read-only"}"#.into());
    }
    drag_i1_to_done(&s);
    assert_eq!(column_of(&s, "I1"), Some(1));
    // The refusal, then the read after it, which puts the card back; nothing settles.
    f.pump(2);
    assert!(tab(&s, |p, _| p.move_error.is_some()));
    assert_eq!(column_of(&s, "I1"), Some(0));
    assert!(contains(&draw(&s), "The field is read-only"));
    assert_eq!(SETTLING.with(|m| m.borrow().len()), 0);
    // A failed read after a failed move puts the card back by hand.
    f.state().write_status = 422;
    drag_i1_to_done(&s);
    f.state().read_status = 503;
    f.pump(2);
    assert_eq!(column_of(&s, "I1"), Some(0));
    // Refresh clears the move's error.
    f.state().read_status = 200;
    tab(&s, |p, cx| p.refresh(cx));
    f.pump(1);
    assert!(tab(&s, |p, _| p.move_error.is_none()));
    s.destroy();
}

#[test]
fn destroy_cancels_the_read() {
    let mut f = ScreenFixture::new(vec![route("GET", "/project-board")]);
    f.state().block_read = true;
    f.state().read_response = Some(BOARD.into());
    let s = host(&project());
    f.mount(&s);
    tab(&s, |p, cx| p.open(cx));
    assert!(f.entered().wait(10000));
    s.destroy();
    f.resume().set();
    drain(200);
    assert!(s.with_as(|h: &mut TabScreen<BoardTab>, _| h.tab.board.columns.is_empty()).unwrap_or(true));
}
