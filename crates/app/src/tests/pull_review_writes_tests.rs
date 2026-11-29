//! Port of tests/app_pull_review_writes_tests.c: Mark handled and Reopen, and a finding's verdict overruled.

use super::pull_reviews_tests::{contains, draw, find, with};
use crate::doc::Doc;
use crate::screens::pulls::internal::*;
use crate::screens::pulls::pull_reviews::reviews_load;
use crate::screens::{Screen, ScreenRef};
use crate::store::with_store;
use crate::testing::{self, ScreenFixture};
use briareus_core::code_reviews::{code_review_find, code_review_finding, code_review_handling};
use briareus_core::models::{Project, Route};
use briareus_core::strutil::utf8_to_wide;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{IsWindowVisible, SetWindowTextW};
use windows::core::PCWSTR;

/// A stopped review (20) with one dismissed finding, and a running one (21); both track handling.
const HANDLED_REVIEWS: &str = "{\"codeReviews\":[\
    {\"id\":21,\"status\":\"running\",\"handlingStatus\":\"pending\",\"findings\":[{\"id\":101,\"severity\":\"high\",\"title\":\"Still verifying\"}]},\
    {\"id\":20,\"status\":\"completed\",\"handlingStatus\":\"pending\",\"findings\":[{\"id\":99,\"severity\":\"low\",\"title\":\"Historical duplicate\",\
    \"shouldFix\":\"dismiss\",\"verification\":\"plausible\",\"comments\":\"Dismissed by verification.\"}]}]}";

const EN_CHANGE: i32 = 0x0300;

fn routes(count: usize) -> Vec<Route> {
    let r = |m: &str, p: &str, a: &str| Route { method: m.into(), path: p.into(), access: a.into() };
    let all = vec![
        r("GET", "/pulls/{number}/code-reviews", "read"),
        r("PATCH", "/pulls/{number}/code-reviews/{reviewId}", "manage"),
        r("PATCH", "/pulls/{number}/code-reviews/{reviewId}/findings/{findingId}", "manage"),
    ];
    all.into_iter().take(count).collect()
}

fn setup(permission: &str, route_count: usize, reviews: &str) -> (ScreenFixture, ScreenRef) {
    let mut f = ScreenFixture::new(routes(route_count));
    f.set_permission(permission);
    with_store(|st| st.device.id = "device".into());
    let project = Project { repo: "o/r".into(), ..Default::default() };
    let s = crate::screens::pulls::pull_detail_new(&project, 12, None, None);
    f.mount(&s);
    with(&s, |p, _| {
        p.tab = PR_TAB_CODE_REVIEWS;
        p.shown = true;
        p.reviews.visible = true;
    });
    f.state().read_response = Some(reviews.to_string());
    with(&s, |p, cx| reviews_load(p, cx, false));
    f.pump(1);
    (f, s)
}

fn cleanup(f: ScreenFixture, s: ScreenRef) {
    s.destroy();
    drop(f);
}

fn act(s: &ScreenRef, action: i32, arg: isize) {
    testing::action(s, action, arg);
}
fn draw_1200(s: &ScreenRef, d: &mut Doc) {
    draw(s, d, 1200);
}
fn has_text(d: &Doc, text: &str) -> bool {
    d.items.iter().any(|i| i.text.as_deref() == Some(text))
}
fn handling(s: &ScreenRef, id: i64) -> Option<String> {
    with(s, |p, _| p.reviews.items.as_ref().and_then(|i| code_review_find(i, id)).and_then(code_review_handling).map(str::to_string))
}
fn place(f: &ScreenFixture, s: &ScreenRef) {
    let content = f.pane.as_ref().unwrap().content_rect();
    with(s, |p, cx| p.place(cx, &content, 0));
}

/// Types into the editor's reason box as a person would, after the pane placed it.
fn type_reason(f: &ScreenFixture, s: &ScreenRef, d: &mut Doc, text: &str) {
    draw_1200(s, d);
    place(f, s);
    let reason: HWND = with(s, |p, _| p.reviews.reason).expect("the reason box");
    let wide = utf8_to_wide(text);
    // SAFETY: the fixture's own child Edit; `wide` outlives the call.
    let _ = unsafe { SetWindowTextW(reason, PCWSTR(wide.as_ptr())) };
    with(s, |p, cx| p.command(cx, 0, EN_CHANGE, reason));
}

#[test]
fn a_stopped_review_is_marked_handled_and_reopened() {
    let (f, s) = setup("manage", 3, HANDLED_REVIEWS);
    let mut d = Doc::new();
    // A running review offers neither handling nor verdict changes.
    act(&s, ACT_REVIEW_ROW, 21);
    draw_1200(&s, &mut d);
    assert_eq!(find(&d, ACT_REVIEW_HANDLING, 21), None);
    assert_eq!(find(&d, ACT_REVIEW_EDIT, 101), None);
    assert!(!has_text(&d, "Handling: Pending"));
    act(&s, ACT_REVIEW_BACK, 0);
    act(&s, ACT_REVIEW_ROW, 20);
    draw_1200(&s, &mut d);
    assert!(has_text(&d, "Handling: Pending"));
    assert!(find(&d, ACT_REVIEW_HANDLING, 20).is_some());
    assert!(has_text(&d, "Mark handled"));
    f.state().write_response = Some(
        "{\"review\":{\"id\":20,\"status\":\"completed\",\"handlingStatus\":\"handled\",\"findings\":[{\"id\":99,\"severity\":\"low\",\"title\":\"Historical duplicate\"}]}}"
            .into(),
    );
    with(&s, |p, _| p.reviews.approvals.error = Some("Earlier approval refusal".into()));
    f.state().block_write = true;
    act(&s, ACT_REVIEW_HANDLING, 20);
    assert!(with(&s, |p, _| p.reviews.approvals.error.is_none()));
    assert!(f.entered().wait(5000));
    // While it is saved, a second click and a poll both wait for it.
    draw_1200(&s, &mut d);
    assert!(has_text(&d, "Saving\u{2026}"));
    assert_eq!(find(&d, ACT_REVIEW_HANDLING, 20), None);
    act(&s, ACT_REVIEW_HANDLING, 20);
    with(&s, |p, cx| reviews_load(p, cx, true));
    f.resume().set();
    f.pump(1);
    assert_eq!((f.writes(), f.reads()), (1, 1));
    {
        let st = f.state();
        assert_eq!(st.method.as_deref(), Some("PATCH"));
        assert_eq!(st.url.as_deref(), Some("https://example.com/api/v1/pulls/12/code-reviews/20"));
        let body = st.body.as_ref().unwrap();
        assert_eq!(body.count(), 2);
        assert_eq!(body.get("repo").str(), Some("o/r"));
        assert_eq!(body.get("handlingStatus").str(), Some("handled"));
    }
    // The answer is folded in: the review reads handled and offers Reopen, without another read.
    assert_eq!(handling(&s, 20).as_deref(), Some("handled"));
    draw_1200(&s, &mut d);
    assert!(has_text(&d, "Handling: Handled") && has_text(&d, "Reopen"));
    act(&s, ACT_REVIEW_BACK, 0);
    draw_1200(&s, &mut d);
    assert!(has_text(&d, "completed\nHandled"));
    // A refusal is said as it is; an unknown outcome may still have been saved.
    f.resume().reset();
    {
        let mut st = f.state();
        st.block_write = false;
        st.write_status = 409;
        st.write_response = Some("{\"error\":\"Review changed\"}".into());
    }
    act(&s, ACT_REVIEW_HANDLING, 20);
    f.pump(1);
    assert_eq!(f.state().body.as_ref().unwrap().get("handlingStatus").str(), Some("pending"));
    assert!(with(&s, |p, _| p.reviews.save_error.as_ref().is_some_and(|e| e.contains("Review changed"))));
    assert_eq!(handling(&s, 20).as_deref(), Some("handled"));
    draw_1200(&s, &mut d);
    assert!(contains(&d, "Review changed"));
    {
        let mut st = f.state();
        st.write_status = 503;
        st.write_response = Some("{\"error\":\"no GitHub token for o/r\"}".into());
    }
    act(&s, ACT_REVIEW_HANDLING, 20);
    f.pump(1);
    draw_1200(&s, &mut d);
    assert!(contains(&d, "no GitHub token for o/r"));
    assert_eq!(f.writes(), 3);
    f.state().fail_write = true;
    act(&s, ACT_REVIEW_HANDLING, 20);
    f.pump(1);
    assert!(with(&s, |p, _| p.reviews.save_error.as_ref().is_some_and(|e| e.contains("may still have been saved"))));
    assert_eq!((f.writes(), f.reads()), (4, 1));
    // A fresh read clears the stale error.
    with(&s, |p, cx| reviews_load(p, cx, true));
    f.pump(1);
    assert!(with(&s, |p, _| p.reviews.save_error.is_none()));
    cleanup(f, s);
}

#[test]
fn write_controls_follow_permission_routes_and_fields() {
    let without_field = "{\"codeReviews\":[{\"id\":20,\"status\":\"completed\",\"findings\":[{\"id\":99,\"severity\":\"low\",\"title\":\"T\"}]}]}";
    struct Case {
        permission: &'static str,
        routes: usize,
        reviews: &'static str,
        tracked: bool,
        handle: bool,
        edit: bool,
    }
    let cases = [
        Case { permission: "manage", routes: 3, reviews: HANDLED_REVIEWS, tracked: true, handle: true, edit: true },
        // A read token may not write.
        Case { permission: "read", routes: 3, reviews: HANDLED_REVIEWS, tracked: true, handle: false, edit: false },
        // An older server without the routes.
        Case { permission: "manage", routes: 1, reviews: HANDLED_REVIEWS, tracked: true, handle: false, edit: false },
        // A server that does not track handling.
        Case { permission: "manage", routes: 3, reviews: without_field, tracked: false, handle: false, edit: true },
    ];
    for (i, c) in cases.iter().enumerate() {
        let (f, s) = setup(c.permission, c.routes, c.reviews);
        f.state().write_response =
            Some("{\"review\":{\"id\":20,\"status\":\"completed\",\"handlingStatus\":\"handled\",\"findings\":[]}}".into());
        let mut d = Doc::new();
        act(&s, ACT_REVIEW_ROW, 20);
        draw_1200(&s, &mut d);
        assert_eq!(find(&d, ACT_REVIEW_HANDLING, 20).is_some(), c.handle, "case {i}");
        assert_eq!(find(&d, ACT_REVIEW_EDIT, 99).is_some(), c.edit, "case {i}");
        assert_eq!(has_text(&d, "Handling: Pending"), c.tracked, "case {i}");
        // An action the screen does not offer sends nothing.
        act(&s, ACT_REVIEW_HANDLING, 20);
        act(&s, ACT_REVIEW_EDIT, 99);
        act(&s, ACT_REVIEW_SAVE, 0);
        if c.handle {
            f.pump(1);
        }
        assert_eq!(f.writes(), usize::from(c.handle), "case {i}");
        // A handling write under way holds the editor back.
        assert_eq!(with(&s, |p, _| p.reviews.editing.is_some()), c.edit && !c.handle, "case {i}");
        cleanup(f, s);
    }
}

#[test]
fn a_verdict_is_overruled_with_its_evidence_and_reason() {
    let (f, s) = setup("manage", 3, HANDLED_REVIEWS);
    let mut d = Doc::new();
    act(&s, ACT_REVIEW_ROW, 20);
    act(&s, ACT_REVIEW_EDIT, 99);
    assert!(with(&s, |p, _| p.reviews.editing.is_some()));
    draw_1200(&s, &mut d);
    assert!(has_text(&d, "Save"));
    assert_eq!(find(&d, ACT_REVIEW_SAVE, 0), None);
    assert!(find(&d, ACT_REVIEW_CANCEL, 0).is_some());
    // A stored dismissal that is only plausible may be reworded as it stands.
    type_reason(&f, &s, &mut d, "Refuted by the guard\r\non line 4.");
    assert_eq!(with(&s, |p, _| p.reviews.editing.as_ref().unwrap().reason.clone()), "Refuted by the guard\non line 4.");
    draw_1200(&s, &mut d);
    assert!(find(&d, ACT_REVIEW_SAVE, 0).is_some());
    // Optional with the same old reason is held back until it has one of its own.
    act(&s, ACT_REVIEW_VERDICT, 1);
    type_reason(&f, &s, &mut d, "Dismissed by verification.");
    draw_1200(&s, &mut d);
    assert_eq!(find(&d, ACT_REVIEW_SAVE, 0), None);
    act(&s, ACT_REVIEW_SAVE, 0);
    assert_eq!(f.writes(), 0);
    type_reason(&f, &s, &mut d, "Not worth fixing here.");
    // Dismissed needs Confirmed evidence.
    act(&s, ACT_REVIEW_VERDICT, 2);
    act(&s, ACT_REVIEW_EVIDENCE, 0);
    draw_1200(&s, &mut d);
    assert!(find(&d, ACT_REVIEW_SAVE, 0).is_some());
    act(&s, ACT_REVIEW_VERDICT, 1);
    draw_1200(&s, &mut d);
    assert!(find(&d, ACT_REVIEW_SAVE, 0).is_some());
    // A refusal keeps the editor open with the reason; nothing is retried.
    {
        let mut st = f.state();
        st.write_status = 400;
        st.write_response = Some("{\"error\":\"Unknown verdict\"}".into());
    }
    act(&s, ACT_REVIEW_SAVE, 0);
    f.pump(1);
    assert_eq!(f.writes(), 1);
    assert!(with(&s, |p, _| p.reviews.editing.is_some()
        && p.reviews.edit_error.as_ref().is_some_and(|e| e.contains("Unknown verdict"))));
    {
        let st = f.state();
        assert_eq!(st.url.as_deref(), Some("https://example.com/api/v1/pulls/12/code-reviews/20/findings/99"));
        let body = st.body.as_ref().unwrap();
        assert_eq!(body.count(), 4);
        assert_eq!(body.get("shouldFix").str(), Some("optional"));
        assert_eq!(body.get("verification").str(), Some("confirmed"));
        assert_eq!(body.get("comments").str(), Some("Not worth fixing here."));
    }
    draw_1200(&s, &mut d);
    assert!(contains(&d, "Unknown verdict"));
    {
        let mut st = f.state();
        st.write_status = 200;
        st.write_response = Some(
            "{\"finding\":{\"id\":99,\"severity\":\"low\",\"title\":\"Historical duplicate\",\"shouldFix\":\"optional\",\"verification\":\"confirmed\",\"comments\":\"Not worth fixing here.\"}}"
                .into(),
        );
    }
    act(&s, ACT_REVIEW_SAVE, 0);
    f.pump(1);
    assert_eq!((f.writes(), f.reads()), (2, 1));
    assert!(with(&s, |p, _| p.reviews.editing.is_none() && p.reviews.edit_error.is_none()));
    with(&s, |p, _| {
        let saved = p.reviews.items.as_ref().and_then(|i| code_review_find(i, 20)).and_then(|r| code_review_finding(r, 99)).unwrap();
        assert_eq!(saved.get("shouldFix").str(), Some("optional"));
        assert_eq!(saved.get("verification").str(), Some("confirmed"));
    });
    draw_1200(&s, &mut d);
    assert_eq!(find(&d, ACT_REVIEW_SAVE, 0), None);
    assert!(!has_text(&d, "Cancel"));
    place(&f, &s);
    let reason = with(&s, |p, _| p.reviews.reason).expect("the reason box");
    // SAFETY: the fixture's own child Edit.
    assert!(!unsafe { IsWindowVisible(reason) }.as_bool());
    cleanup(f, s);
}

#[test]
fn an_editor_waits_out_a_rerun_and_cancels() {
    let (f, s) = setup("manage", 3, HANDLED_REVIEWS);
    let mut d = Doc::new();
    act(&s, ACT_REVIEW_ROW, 20);
    act(&s, ACT_REVIEW_EDIT, 99);
    act(&s, ACT_REVIEW_EVIDENCE, 0);
    draw_1200(&s, &mut d);
    assert!(find(&d, ACT_REVIEW_SAVE, 0).is_some());
    // The review runs again: its findings are being rewritten, so Save waits and Change verdict goes.
    f.state().read_response = Some(
        "{\"codeReviews\":[{\"id\":20,\"status\":\"running\",\"handlingStatus\":\"pending\",\"findings\":[{\"id\":99,\"severity\":\"low\",\"title\":\"T\",\"shouldFix\":\"dismiss\"}]}]}"
            .into(),
    );
    with(&s, |p, cx| reviews_load(p, cx, true));
    f.pump(1);
    draw_1200(&s, &mut d);
    assert_eq!(find(&d, ACT_REVIEW_SAVE, 0), None);
    assert_eq!(find(&d, ACT_REVIEW_EDIT, 99), None);
    act(&s, ACT_REVIEW_SAVE, 0);
    assert_eq!(f.writes(), 0);
    act(&s, ACT_REVIEW_CANCEL, 0);
    assert!(with(&s, |p, _| p.reviews.editing.is_none()));
    draw_1200(&s, &mut d);
    assert!(!has_text(&d, "Cancel"));
    cleanup(f, s);
}

#[test]
fn a_held_write_is_cancelled_with_the_screen() {
    let (f, s) = setup("manage", 3, HANDLED_REVIEWS);
    act(&s, ACT_REVIEW_ROW, 20);
    f.state().block_write = true;
    act(&s, ACT_REVIEW_HANDLING, 20);
    assert!(f.entered().wait(5000));
    s.destroy();
    f.resume().set();
    f.pump(1);
    assert_eq!(f.writes(), 1);
    drop(f);
}
