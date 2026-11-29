//! The session panel (screens/panel). The C has no suite of its own for it; these cover what screen_panel*.c decides:
//! when the panel is wanted, the pull request it reads, and the usage rows it draws.

use crate::screens::panel::{self, PanelScreen};
use crate::testing::{self, ScreenFixture};
use briareus_core::json::Json;
use briareus_core::models::{Route, Session};

fn routes() -> Vec<Route> {
    let r = |m: &str, p: &str, a: &str| Route { method: m.into(), path: p.into(), access: a.into() };
    vec![r("GET", "/pulls/{pr}", "read"), r("POST", "/sessions/{sessionId}/compact", "manage")]
}

fn session(json: &str) -> Session {
    Session::parse(&Json::parse_str(json).unwrap()).unwrap()
}

#[test]
fn panel_is_wanted_for_a_pull_request_or_usage() {
    let f = ScreenFixture::new(routes());
    assert!(!panel::wanted(&session(r#"{"id":"s1","status":"idle","repo":"o/r"}"#)));
    assert!(panel::wanted(&session(r#"{"id":"s1","status":"idle","repo":"o/r","prStatus":{"number":7}}"#)));
    assert!(panel::wanted(&session(r#"{"id":"s1","status":"idle","contextUsage":{"tokens":1200}}"#)));
    assert!(panel::wanted(&session(r#"{"id":"s1","status":"idle","usage":{"costUsd":1.5}}"#)));
    assert!(panel::wanted(&session(r#"{"id":"s1","status":"idle","canCompact":true}"#)));
    // A pull request needs the `pull` route; Compact needs a Manage token.
    drop(f);
    let f = ScreenFixture::new(Vec::new());
    assert!(!panel::wanted(&session(r#"{"id":"s1","status":"idle","repo":"o/r","prStatus":{"number":7}}"#)));
    drop(f);
    let f = ScreenFixture::new(routes());
    f.set_permission("read");
    assert!(!panel::wanted(&session(r#"{"id":"s1","status":"idle","canCompact":true}"#)));
}

#[test]
fn panel_reads_its_pull_request_and_draws_usage() {
    let mut f = ScreenFixture::new(routes());
    f.state().read_response = Some(
        r#"{"pr":{"title":"Fix the thing","url":"https://github.com/o/r/pull/7","state":"open","additions":12,"deletions":3,"changedFiles":2,"commits":1,"commitList":[{"sha":"abcdef0123","message":"First","url":"https://github.com/o/r/commit/abcdef0"}],"reviews":[{"state":"changes_requested"}]}}"#
            .into(),
    );
    let s = panel::new(&session(
        r#"{"id":"s1","status":"idle","repo":"o/r","prStatus":{"number":7},"contextUsage":{"tokens":50000,"window":200000},"usage":{"inputTokens":1000,"costUsd":0.5,"unpricedTurns":1},"canCompact":true}"#,
    ));
    assert_eq!(s.id(), Some("panel:s1"));
    let _pane = f.mount(&s);
    assert!(testing::find(&testing::draw(&s), "Loading\u{2026}").is_some());
    s.with(|s, cx| s.refresh(cx));
    f.pump(1);
    assert_eq!(f.reads(), 1);
    let doc = testing::draw(&s);
    for text in ["Fix the thing", "#7", "View PR", "\u{25B8} Commits (1)", "\u{2717} changes requested", "Context usage", "Compact", "$0.50+"] {
        assert!(testing::find(&doc, text).is_some(), "{text:?} is drawn");
    }
    assert!(testing::find(&doc, "50.0k / 200.0k (25%)").is_some());
    // The commits fold open.
    assert!(testing::find(&doc, "abcdef0").is_none());
    testing::click(&s, "\u{25B8} Commits (1)");
    let doc = testing::draw(&s);
    assert!(testing::find(&doc, "abcdef0").is_some());
    assert!(s.with_as(|p: &mut PanelScreen, _| p.commits_open).unwrap());
    s.destroy();
}
