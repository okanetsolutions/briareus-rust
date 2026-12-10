//! Port of tests/app_pull_review_approvals_tests.c: the approvals card on the Code reviews tab.

use super::pull_reviews_tests::{contains, draw, find, with};
use crate::doc::Doc;
use crate::review_approvals_card::{APPROVAL_ACT_APPROVE, APPROVAL_ACT_CANCEL, APPROVAL_ACT_RISK, APPROVAL_ACT_SEND, APPROVAL_ACT_WITHDRAW};
use crate::screens::pulls::internal::*;
use crate::screens::pulls::pull_reviews::reviews_load;
use crate::screens::{Screen, ScreenRef};
use crate::store::with_store;
use crate::testing::{self, ScreenFixture};
use briareus_core::api::TransportResponse;
use briareus_core::models::{Project, Route};
use briareus_core::strutil::utf8_to_wide;
use windows::Win32::UI::WindowsAndMessaging::{IsWindowVisible, SetWindowTextW};
use windows::core::PCWSTR;

/// A passed review whose high-risk change waits on one more person: user 7's earlier approval is of another head, user
/// 8's counts, and one read from GitHub does not.
fn approvals(result: &str, valid: &str, list: &str) -> String {
    format!(
        "{{\"enabled\":true,\"result\":\"{result}\",\"headSha\":\"abcdef1234567\",\"tier\":\"high\",\"required\":2,\
         \"valid\":{valid},\"reviewCurrent\":true,\"explanation\":\"High risk needs two people.\",\
         \"risk\":{{\"reasons\":[{{\"code\":\"sensitive_path\",\"tier\":\"high\",\"message\":\"migrations/** matched 2 files\"}}]}},\
         \"reasons\":[{{\"code\":\"approvals_missing\",\"effect\":\"pending\",\"message\":\"One more approval is missing.\"}}],\"approvals\":[{list}]}}"
    )
}
const MINE_OLD: &str = "{\"id\":2,\"source\":\"briareus\",\"by\":{\"userId\":7,\"name\":\"Ada\"},\"headSha\":\"0000000aaaa\",\"counted\":false,\"reason\":\"head_moved\",\"message\":\"Ada approved another head\"}";
const THEIRS: &str = "{\"id\":3,\"source\":\"briareus\",\"by\":{\"userId\":8,\"name\":\"Lin\"},\"headSha\":\"abcdef1234567\",\"counted\":true,\"note\":\"Read the migration\"}";
const GITHUB: &str = "{\"id\":4,\"source\":\"github\",\"by\":{\"githubLogin\":\"octo\"},\"headSha\":\"abcdef1234567\",\"counted\":false,\"reason\":\"github_not_accepted\"}";
const MINE_NOW: &str = "{\"id\":5,\"source\":\"briareus\",\"by\":{\"userId\":7,\"name\":\"Ada\"},\"headSha\":\"abcdef1234567\",\"counted\":true,\"note\":\"Looked\"}";

fn read() -> String {
    format!(
        "{{\"codeReviews\":[{{\"id\":20,\"status\":\"completed\",\"findings\":[]}}],\"reviewOutcome\":{{\"outcome\":\"passed\",\
         \"approvals\":{}}},\"reviewRounds\":{{\"used\":1,\"limit\":3}}}}",
        approvals("pending", "1", &format!("{MINE_OLD},{THEIRS},{GITHUB}"))
    )
}

fn routes(count: usize) -> Vec<Route> {
    let r = |m: &str, p: &str, a: &str| Route { method: m.into(), path: p.into(), access: a.into() };
    let all = vec![
        r("GET", "/pulls/{number}/code-reviews", "read"),
        r("POST", "/pulls/{number}/approvals", "manage"),
        r("POST", "/pulls/{number}/approvals/{approvalId}/withdraw", "manage"),
    ];
    all.into_iter().take(count).collect()
}

fn setup(permission: &str, route_count: usize, user: i64) -> (ScreenFixture, ScreenRef) {
    let mut f = ScreenFixture::new(routes(route_count));
    f.set_permission(permission);
    with_store(|st| {
        st.device.id = "device".into();
        st.device.user_id = user;
    });
    let project = Project { repo: "o/r".into(), ..Default::default() };
    let s = crate::screens::pulls::pull_detail_new(&project, 12, None, None);
    f.mount(&s);
    with(&s, |p, _| {
        p.tab = PR_TAB_CODE_REVIEWS;
        p.shown = true;
        p.reviews.visible = true;
    });
    f.state().read_response = Some(read());
    with(&s, |p, cx| reviews_load(p, cx, false));
    f.pump(1);
    (f, s)
}

fn cleanup(f: ScreenFixture, s: ScreenRef) {
    s.destroy();
    drop(f);
}

// The approvals card's actions on the Code reviews tab.
const APPROVE: i32 = ACT_REVIEW_APPROVALS + APPROVAL_ACT_APPROVE;
const WITHDRAW: i32 = ACT_REVIEW_APPROVALS + APPROVAL_ACT_WITHDRAW;
const SEND: i32 = ACT_REVIEW_APPROVALS + APPROVAL_ACT_SEND;
const CANCEL: i32 = ACT_REVIEW_APPROVALS + APPROVAL_ACT_CANCEL;
const RISK: i32 = ACT_REVIEW_APPROVALS + APPROVAL_ACT_RISK;

fn act(s: &ScreenRef, action: i32, arg: isize) {
    testing::action(s, action, arg);
}
fn draw_1200(s: &ScreenRef, d: &mut Doc) {
    draw(s, d, 1200);
}
fn open(s: &ScreenRef) -> i64 {
    with(s, |p, _| p.reviews.approvals.open)
}
fn error(s: &ScreenRef) -> Option<String> {
    with(s, |p, _| p.reviews.approvals.error.clone())
}

/// Types the note as a person would, after the pane placed its box.
fn type_note(f: &ScreenFixture, s: &ScreenRef, d: &mut Doc, text: &str) {
    draw_1200(s, d);
    let content = f.pane.as_ref().unwrap().content_rect();
    with(s, |p, cx| p.place(cx, &content, 0));
    let note_box = with(s, |p, _| p.reviews.approvals.note_box);
    let note_box = note_box.expect("the note box");
    let wide = utf8_to_wide(text);
    // SAFETY: the fixture's own child Edit; `wide` outlives the call.
    unsafe {
        assert!(IsWindowVisible(note_box).as_bool());
        let _ = SetWindowTextW(note_box, PCWSTR(wide.as_ptr()));
    }
}

#[test]
fn dedicated_approval_read_supplies_the_cards_risk_and_requirement() {
    let route = Route { method: "GET".into(), path: "/pulls/{number}/approvals".into(), access: "read".into() };
    let mut f = ScreenFixture::new(vec![route]);
    f.set_permission("read");
    f.wrap_transport(|_, req| {
        assert_eq!(req.method, "GET");
        assert_eq!(req.url, "https://example.com/api/v1/pulls/12/approvals?repo=o%2Fr");
        let body = format!(r#"{{"approvals":{},"reviewOutcome":{{"outcome":"passed"}}}}"#, approvals("pending", "1", THEIRS));
        Ok(TransportResponse { status: 200, content_type: Some("application/json".into()), body: body.into_bytes(), ..Default::default() })
    });
    let project = Project { repo: "o/r".into(), ..Default::default() };
    let s = crate::screens::pulls::pull_code_reviews_new(&project, 12);
    f.mount(&s);
    with(&s, |p, cx| p.window_visible(cx, true));
    f.pump(1);
    let mut d = Doc::new();
    draw_1200(&s, &mut d);
    assert!(contains(&d, "1 of 2 approvals") && contains(&d, "high risk"));
    assert!(contains(&d, "One more approval is missing"));
    act(&s, RISK, 0);
    draw_1200(&s, &mut d);
    assert!(contains(&d, "migrations/** matched 2 files"));
    with_store(|st| st.routes.clear());
    draw_1200(&s, &mut d);
    assert!(!contains(&d, "1 of 2 approvals"));
    assert!(!contains(&d, "migrations/** matched 2 files"));
    cleanup(f, s);
}

#[test]
fn a_person_approves_the_reviewed_head_with_a_note() {
    let (f, s) = setup("manage", 3, 7);
    let mut d = Doc::new();
    draw_1200(&s, &mut d);
    // The block says what is asked, why, every approval on record, and offers Approve; the risk is folded.
    assert!(contains(&d, "1 of 2 approvals \u{b7} high risk"));
    assert!(contains(&d, "High risk needs two people."));
    assert!(contains(&d, "One more approval is missing."));
    assert!(contains(&d, "Ada \u{b7} Ada approved another head"));
    assert!(contains(&d, "Lin \u{b7} Counts") && contains(&d, "Read the migration"));
    assert!(contains(&d, "@octo \u{b7} github not accepted"));
    assert!(contains(&d, "on GitHub \u{b7} abcdef1") && !contains(&d, "migrations/** matched"));
    act(&s, RISK, 0);
    draw_1200(&s, &mut d);
    assert!(contains(&d, "high \u{b7} migrations/** matched 2 files"));
    assert!(find(&d, APPROVE, 0).is_some());
    // Withdraw is offered on one's own approval recorded here only.
    assert!(find(&d, WITHDRAW, 2).is_some());
    assert_eq!(find(&d, WITHDRAW, 3), None);
    assert_eq!(find(&d, WITHDRAW, 4), None);
    act(&s, APPROVE, 0);
    draw_1200(&s, &mut d);
    assert!(contains(&d, "counts for abcdef1 only"));
    assert!(find(&d, SEND, 0).is_some());
    assert_eq!(find(&d, APPROVE, 0), None);
    type_note(&f, &s, &mut d, "  Checked the migration\r\nand rollback  ");
    f.state().write_response = Some(format!(
        "{{\"approval\":{{\"id\":5}},\"reviewOutcome\":{{\"outcome\":\"passed\",\"ready\":true,\"approvals\":{}}}}}",
        approvals("satisfied", "2", &format!("{MINE_OLD},{THEIRS},{GITHUB},{MINE_NOW}"))
    ));
    with(&s, |p, _| {
        p.reviews.save_error = Some("Earlier handling failure".into());
        p.reviews.edit_error = Some("Earlier verdict failure".into());
    });
    f.state().block_write = true;
    act(&s, SEND, 0);
    assert!(with(&s, |p, _| p.reviews.save_error.is_none() && p.reviews.edit_error.is_none()));
    assert!(f.entered().wait(5000));
    // While it is saved, a second send, a withdrawal and a poll all wait for it.
    draw_1200(&s, &mut d);
    assert!(contains(&d, "Saving\u{2026}"));
    act(&s, SEND, 0);
    act(&s, WITHDRAW, 2);
    with(&s, |p, cx| reviews_load(p, cx, true));
    f.resume().set();
    f.pump(1);
    assert_eq!((f.writes(), f.reads()), (1, 1));
    {
        let st = f.state();
        assert_eq!(st.method.as_deref(), Some("POST"));
        assert_eq!(st.url.as_deref(), Some("https://example.com/api/v1/pulls/12/approvals"));
        let body = st.body.as_ref().unwrap();
        assert_eq!(body.count(), 3);
        assert_eq!(body.get("repo").str(), Some("o/r"));
        assert_eq!(body.get("headSha").str(), Some("abcdef1234567"));
        assert_eq!(body.get("note").str(), Some("Checked the migration\nand rollback"));
    }
    // The answer's outcome replaces the kept one and keeps the rounds; the form closes and Approve is no longer offered.
    with(&s, |p, _| {
        let o = p.reviews.outcome.as_ref().expect("an outcome");
        assert!(o.ready);
        assert_eq!(o.rounds.used, 1);
    });
    assert_eq!(open(&s), 0);
    draw_1200(&s, &mut d);
    assert!(contains(&d, "2 of 2 approvals"));
    assert_eq!(find(&d, APPROVE, 0), None);
    assert_eq!(find(&d, SEND, 0), None);
    assert!(find(&d, WITHDRAW, 5).is_some());
    cleanup(f, s);
}

#[test]
fn a_person_withdraws_their_own_approval_and_refusals_say_why() {
    let (f, s) = setup("manage", 3, 7);
    let mut d = Doc::new();
    act(&s, WITHDRAW, 3); // another person's
    assert_eq!(open(&s), 0);
    act(&s, WITHDRAW, 2);
    draw_1200(&s, &mut d);
    assert!(contains(&d, "no longer counts"));
    assert!(find(&d, SEND, 0).is_some());
    // Without a note, only the repository is sent; a refusal is said in the block and nothing is retried.
    {
        let mut st = f.state();
        st.write_status = 403;
        st.write_response = Some("{\"error\":\"Only the approver withdraws it\",\"code\":\"not_yours\"}".into());
    }
    act(&s, SEND, 0);
    f.pump(1);
    {
        let st = f.state();
        assert_eq!(st.url.as_deref(), Some("https://example.com/api/v1/pulls/12/approvals/2/withdraw"));
        assert_eq!(st.body.as_ref().unwrap().count(), 1);
    }
    assert!(error(&s).is_some_and(|e| e.contains("Only the approver")));
    assert_eq!(open(&s), 2);
    assert_eq!((f.writes(), f.reads()), (1, 1));
    draw_1200(&s, &mut d);
    assert!(contains(&d, "Only the approver"));
    // A head that moved on reads the reviews again, so Approve follows the server's head.
    act(&s, CANCEL, 0);
    assert_eq!(open(&s), 0);
    assert!(error(&s).is_none());
    {
        let mut st = f.state();
        st.write_status = 409;
        st.write_response = Some("{\"error\":\"The pull request moved on\",\"code\":\"head_moved\",\"headSha\":\"fff\"}".into());
    }
    act(&s, APPROVE, 0);
    act(&s, SEND, 0);
    f.pump(2);
    assert_eq!((f.writes(), f.reads()), (2, 2));
    assert!(error(&s).is_some_and(|e| e.contains("moved on")));
    // An answer that never came may still have been saved.
    f.state().fail_write = true;
    act(&s, SEND, 0);
    f.pump(1);
    assert!(error(&s).is_some_and(|e| e.contains("may still have been saved")));
    assert_eq!(f.writes(), 3);
    cleanup(f, s);
}

#[test]
fn approvals_follow_the_token_and_the_routes() {
    // A read token sees the block without Approve or Withdraw.
    let (f, s) = setup("read", 3, 7);
    let mut d = Doc::new();
    draw_1200(&s, &mut d);
    assert!(contains(&d, "1 of 2 approvals"));
    assert_eq!(find(&d, APPROVE, 0), None);
    assert_eq!(find(&d, WITHDRAW, 2), None);
    act(&s, APPROVE, 0);
    assert_eq!(open(&s), 0);
    cleanup(f, s);
    // A server without the routes offers neither; one that does not say who the token is offers every Withdraw here.
    let (f, s) = setup("manage", 1, 0);
    draw_1200(&s, &mut d);
    assert_eq!(find(&d, APPROVE, 0), None);
    assert_eq!(find(&d, WITHDRAW, 2), None);
    cleanup(f, s);
    let (f, s) = setup("manage", 3, 0);
    draw_1200(&s, &mut d);
    assert!(find(&d, APPROVE, 0).is_some());
    assert!(find(&d, WITHDRAW, 2).is_some() && find(&d, WITHDRAW, 3).is_some());
    assert_eq!(find(&d, WITHDRAW, 4), None);
    cleanup(f, s);
}
