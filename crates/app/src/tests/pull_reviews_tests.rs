//! Port of tests/app_pull_reviews_tests.c: the Code reviews tab's reads, polling, selection, keys and back.

#[path = "../../../core/tests/c_header/mod.rs"]
mod c_header;

use crate::doc::Doc;
use crate::screens::pulls::internal::*;
use crate::screens::pulls::pull_review_usage::review_amount;
use crate::screens::pulls::list_loading::board_start;
use crate::screens::pulls::pull_reviews::{reviews_load, reviews_poll};
use crate::screens::pulls::pull_writes::start_action;
use crate::screens::{Cx, Screen, ScreenRef};
use crate::store::with_store;
use crate::testing::{self, ScreenFixture};
use crate::theme::{px, theme_set_dpi};
use briareus_core::code_reviews::{
    CodeReviewAmount, code_review_find, code_review_finding, code_review_head, code_reviews_counts, code_reviews_running,
};
use briareus_core::board::BoardAction;
use briareus_core::json::Json;
use briareus_core::models::{Project, Route};
use std::cell::Cell;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use windows::Win32::Foundation::{LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::UpdateWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{VK_BACK, VK_DOWN, VK_END, VK_ESCAPE, VK_HOME, VK_NEXT, VK_PRIOR, VK_RETURN, VK_UP};
use windows::Win32::UI::WindowsAndMessaging::{SendMessageW, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP};

pub(super) fn reviews_fixture() -> String {
    c_header::macro_text(c_header::CODE_REVIEWS_H, "CODE_REVIEWS_FIXTURE")
}
fn final_null_fixture() -> String {
    c_header::macro_text(c_header::CODE_REVIEWS_H, "CODE_REVIEWS_FINAL_NULL_FIXTURE")
}

/// tests/fixtures/pull_review_polish.h: entirely synthetic, seven findings in the newest review, a terminal one and a
/// free one.
fn polish_fixture() -> Json {
    let mut response = Json::parse_str(&reviews_fixture()).expect("the fixture parses");
    let terminal = Json::parse_str(&final_null_fixture()).expect("the fixture parses");
    let reviews = response.get_mut("codeReviews").expect("reviews");
    {
        let findings = reviews.at_mut(0).and_then(|r| r.get_mut("findings")).expect("findings");
        let titles = [
            "Keep line ranges together when the source path is long",
            "Preserve keyboard selection when results arrive out of order",
            "Keep a dismissed historical finding scoped to its commit",
            "Retain zero cost when the provider reports free usage",
            "Keep the inspector readable while scanning a long review",
        ];
        for (i, title) in titles.iter().enumerate() {
            let mut f = findings.at(i % 2).clone();
            f.set_num("id", 103.0 + i as f64);
            f.set("title", *title);
            f.set("severity", if i == 0 { "critical" } else if i == 1 { "high" } else { "low" });
            f.set("filePath", "app/screens/repository/inspection/background_refresh/selected_record_controller.c");
            f.set_num("startLine", 1240.0);
            f.set_num("endLine", 1258.0);
            f.set("shouldFix", if i == 2 { "dismiss" } else { "optional" });
            findings.push(f);
        }
        findings.at_mut(0).expect("first").set(
            "body",
            "### Why this matters\nThe selected finding must stay readable during a **background refresh**. \
             Keep the inspected record attached to its stable ID.\n\n\
             - Preserve the current row\n- Reject obsolete responses\n\n\
             [Implementation notes](https://example.com/synthetic/review/very/long/reference/selected_record_controller)\n\n\
             ```c\nconst char *selected_record = lookup_stable_record(snapshot, selected_review_id, selected_finding_id);\n```\n\n\
             Additional evidence remains scrollable without moving the overview table.",
        );
    }
    reviews.push(terminal.get("codeReviews").at(0).clone());
    let mut zero = reviews.at(1).clone();
    zero.set_num("id", 19.0);
    zero.set_num("inputTokens", 0.0);
    zero.set_num("outputTokens", 0.0);
    zero.set_num("costUsd", 0.0);
    zero.set_num("unpricedTurns", 0.0);
    zero.set_bool("costEstimated", false);
    zero.set("findings", Json::array());
    zero.remove("headSha");
    reviews.push(zero);
    response
}

thread_local! {
    static CLOCK: Cell<i64> = const { Cell::new(0) };
}
fn fake_clock() -> i64 {
    CLOCK.with(Cell::get)
}
fn advance(seconds: i64) {
    CLOCK.with(|c| c.set(c.get() + seconds));
}

struct Setup {
    f: ScreenFixture,
    s: ScreenRef,
    /// The Retry-After every read answers with (C `retry_header`).
    retry: Arc<Mutex<Option<String>>>,
}

fn routes() -> Vec<Route> {
    vec![Route { method: "GET".into(), path: "/pulls/{number}/code-reviews".into(), access: "read".into() }]
}

fn setup() -> Setup {
    let mut f = ScreenFixture::new(routes());
    let retry = Arc::new(Mutex::new(None::<String>));
    let header = retry.clone();
    f.wrap_transport(move |t, r| {
        let mut answer = t.round_trip(r)?;
        if let Some(h) = header.lock().unwrap_or_else(|e| e.into_inner()).clone() {
            answer.retry_after = Some(h);
        }
        Ok(answer)
    });
    f.set_permission("read");
    with_store(|st| st.device.id = "reader".into());
    let project = Project { repo: "o/r".into(), ..Default::default() };
    let s = crate::screens::pulls::pull_detail_new(&project, 12, None, None);
    f.mount(&s);
    f.state().read_response = Some(reviews_fixture());
    CLOCK.with(|c| c.set(1000));
    with(&s, |p, _| {
        p.pr = Json::parse_str("{\"title\":\"Synthetic PR\",\"state\":\"open\",\"headSha\":\"aaaaaaaaaa1111\"}").unwrap();
        p.tab = PR_TAB_CODE_REVIEWS;
        p.shown = true;
        p.reviews.visible = true;
        p.reviews.clock = Some(fake_clock);
    });
    Setup { f, s, retry }
}

fn cleanup(t: Setup) {
    t.s.destroy();
    drop(t.f);
}

pub(super) fn with<R>(s: &ScreenRef, f: impl FnOnce(&mut PullScreen, &Cx) -> R) -> R {
    s.with_as::<PullScreen, R>(f).expect("the pull request screen is not busy")
}
fn load(s: &ScreenRef, refresh: bool) {
    with(s, |p, cx| reviews_load(p, cx, refresh));
}
fn poll(s: &ScreenRef) {
    with(s, reviews_poll);
}
fn act(s: &ScreenRef, action: i32, arg: isize) {
    testing::action(s, action, arg);
}
fn key(s: &ScreenRef, vk: u16, ctrl: bool) -> bool {
    with(s, |p, cx| p.key(cx, vk as u32, ctrl, false))
}
fn back(s: &ScreenRef) -> bool {
    with(s, |p, cx| p.back(cx))
}
fn window_visible(s: &ScreenRef, shown: bool) {
    with(s, |p, cx| p.window_visible(cx, shown));
}
pub(super) fn draw(s: &ScreenRef, d: &mut Doc, width: i32) {
    d.begin(width);
    s.with(|s, cx| s.layout(cx, d)).expect("the screen is not busy");
    d.end();
}
pub(super) fn find(d: &Doc, action: i32, arg: isize) -> Option<usize> {
    d.items.iter().position(|i| i.action == action && i.arg == arg)
}
fn count(d: &Doc, action: i32) -> usize {
    d.items.iter().filter(|i| i.action == action).count()
}
pub(super) fn contains(d: &Doc, text: &str) -> bool {
    d.items.iter().any(|i| i.text.as_deref().is_some_and(|t| t.contains(text)))
}
/// Clicks an item where the pane would hit-test it, when the click reaches the item at all.
fn click(s: &ScreenRef, d: &Doc, action: i32, arg: isize) -> bool {
    let Some(i) = find(d, action, arg) else { return false };
    let rc = d.items[i].rc;
    let Some(hit) = d.hit(rc.right - px(3), (rc.top + rc.bottom) / 2) else { return false };
    act(s, d.items[hit].action, d.items[hit].arg);
    d.items[hit].action == action && d.items[hit].arg == arg
}
fn review_id(s: &ScreenRef) -> i64 {
    with(s, |p, _| p.reviews.review_id)
}
fn finding_id(s: &ScreenRef) -> i64 {
    with(s, |p, _| p.reviews.finding_id)
}
fn is_open(s: &ScreenRef) -> bool {
    with(s, |p, _| p.reviews.open)
}

const DECISIONS: &str = r#"{"decisions":[
    {"id":7,"findingRef":"claim","threadId":"thread","title":"Missing guard","filePath":"src/app.rs","line":90,"verdict":"fix"},
    {"id":8,"findingRef":"earlier","title":"Reopened claim","threadId":"earlier-thread","supersededBy":"later-thread","verdict":"optional"}
]}"#;

fn decision_setup(permission: &str, read_decisions: bool, write_decisions: Option<&str>) -> (ScreenFixture, ScreenRef) {
    let route = |m: &str, p: &str, a: &str| Route { method: m.into(), path: p.into(), access: a.into() };
    let mut routes = vec![route("GET", "/pulls/{number}/code-reviews", "read")];
    if read_decisions {
        routes.push(route("GET", "/pulls/{number}/code-review-decisions", "read"));
    }
    if let Some(access) = write_decisions {
        routes.push(route("PATCH", "/pulls/{number}/code-review-decisions/{decisionId}", access));
    }
    let mut f = ScreenFixture::new(routes);
    f.set_permission(permission);
    f.wrap_transport(|transport, req| {
        if req.method == "PATCH" {
            return transport.round_trip(req);
        }
        assert_eq!(req.method, "GET");
        let body = match req.url {
            "https://example.com/api/v1/pulls/12/code-review-decisions?repo=o%2Fr" => DECISIONS,
            "https://example.com/api/v1/pulls/12/code-reviews?repo=o%2Fr" => r#"{
                "codeReviews":[
                    {"id":21,"status":"completed","findings":[{"id":100,"title":"Newer review","severity":"low","findingRef":"claim"}]},
                    {"id":20,"status":"completed","findings":[{"id":99,"title":"Governing review","severity":"low","findingRef":"claim"}]}
                ],
                "reviewOutcome":{"outcome":"changes_required","reviewId":20}
            }"#,
            _ => panic!("unexpected request {}", req.url),
        };
        Ok(briareus_core::api::TransportResponse {
            status: 200,
            content_type: Some("application/json".into()),
            body: body.as_bytes().to_vec(),
            ..Default::default()
        })
    });
    let project = Project { repo: "o/r".into(), ..Default::default() };
    let s = crate::screens::pulls::pull_code_reviews_new(&project, 12);
    f.mount(&s);
    window_visible(&s, true);
    f.pump(1 + usize::from(read_decisions));
    (f, s)
}

#[test]
fn a_claim_verdict_is_saved_with_the_governing_finding_and_new_evidence() {
    use crate::dialogs::ids::IDC_TITLE;
    use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, IDOK, SetDlgItemTextW};
    use windows::core::{PCWSTR, w};

    let (f, s) = decision_setup("manage", true, Some("manage"));
    let mut d = Doc::new();
    draw(&s, &mut d, 1000);
    assert!(contains(&d, "Missing guard") && contains(&d, "Fix"));
    assert!(contains(&d, "src/app.rs:90"));
    assert!(find(&d, ACT_REVIEW_DECISION_EDIT, 7).is_some());
    assert!(find(&d, ACT_REVIEW_DECISION_EDIT, 8).is_none());
    act(&s, ACT_REVIEW_DECISION_EDIT, 7);
    act(&s, ACT_REVIEW_DECISION_VERDICT, 2);
    act(&s, ACT_REVIEW_DECISION_VERIFICATION, 1);
    draw(&s, &mut d, 1000);
    assert!(find(&d, ACT_REVIEW_DECISION_SAVE, 7).is_none());
    act(&s, ACT_REVIEW_DECISION_VERIFICATION, 0);
    draw(&s, &mut d, 1000);
    assert!(find(&d, ACT_REVIEW_DECISION_SAVE, 7).is_some());
    f.state().write_response = Some(r#"{
        "decision":{"id":7,"findingRef":"claim","threadId":"thread","title":"Missing guard","verdict":"dismiss",
                    "verification":"confirmed","rationale":"The guard handles it"},
        "reviewOutcome":{"outcome":"passed","reviewId":20}
    }"#.into());
    crate::testing::modal_answer(&s, ACT_REVIEW_DECISION_SAVE, 7, IDOK.0, Some(Box::new(|| {
        // SAFETY: the test's own dialog and text control.
        unsafe {
            let dialog = FindWindowW(PCWSTR::null(), w!("Change verdict")).expect("the verdict dialog");
            SetDlgItemTextW(dialog, IDC_TITLE, w!("The guard handles it")).expect("the reason is set");
        }
    })));
    f.pump(1);
    {
        let st = f.state();
        assert_eq!(st.writes, 1);
        assert_eq!(st.method.as_deref(), Some("PATCH"));
        assert_eq!(st.url.as_deref(), Some("https://example.com/api/v1/pulls/12/code-review-decisions/7"));
        assert_eq!(st.body.as_ref(), Json::parse_str(r#"{
            "repo":"o/r","findingId":99,"verdict":"dismiss","verification":"confirmed","rationale":"The guard handles it"
        }"#).as_ref());
    }
    draw(&s, &mut d, 1000);
    assert!(contains(&d, "Dismissed") && contains(&d, "Confirmed") && contains(&d, "The guard handles it"));
    assert!(find(&d, ACT_REVIEW_DECISION_SAVE, 7).is_none());
    s.destroy();
}

#[test]
fn review_decisions_follow_read_and_write_route_permissions() {
    for (permission, read_decisions, write_decisions) in [
        ("manage", false, Some("manage")),
        ("manage", true, None),
        ("read", true, Some("read")),
    ] {
        let (f, s) = decision_setup(permission, read_decisions, write_decisions);
        let mut d = Doc::new();
        draw(&s, &mut d, 1000);
        assert_eq!(contains(&d, "Review decisions"), read_decisions);
        assert_eq!(contains(&d, "Missing guard"), read_decisions);
        assert!(find(&d, ACT_REVIEW_DECISION_EDIT, 7).is_none());
        act(&s, ACT_REVIEW_DECISION_EDIT, 7);
        draw(&s, &mut d, 1000);
        assert!(find(&d, ACT_REVIEW_DECISION_VERDICT, 0).is_none());
        assert_eq!(f.writes(), 0);
        s.destroy();
    }
}

#[test]
fn table_opens_review_findings() {
    let t = setup();
    let s = &t.s;
    load(s, false);
    t.f.pump(1);
    assert_eq!((t.f.reads(), t.f.writes()), (1, 0));
    assert!(with(s, |p, _| p.reviews.error.is_none()));
    assert_eq!(review_id(s), 21);
    assert!(!is_open(s));
    let mut d = Doc::new();
    draw(s, &mut d, 1200);
    assert_eq!(count(&d, ACT_REVIEW_ROW), 2);
    assert_eq!(count(&d, ACT_REVIEW_FINDING), 0);
    assert!(contains(&d, "current head") && contains(&d, "older head") && contains(&d, "1 pending"));
    // The retired Findings tab ID falls back to PR Body.
    act(s, ACT_PR_TAB, 6);
    assert_eq!(with(s, |p, _| p.tab), PR_TAB_BODY);
    act(s, ACT_PR_TAB, PR_TAB_CODE_REVIEWS as isize);
    assert_eq!(with(s, |p, _| p.tab), PR_TAB_CODE_REVIEWS);
    draw(s, &mut d, 1200);
    assert!(click(s, &d, ACT_REVIEW_ROW, 20));
    assert!(is_open(s));
    assert_eq!((review_id(s), finding_id(s)), (20, 99));
    for width in [1200, 390] {
        draw(s, &mut d, width);
        assert_eq!(count(&d, ACT_REVIEW_ROW), 0);
        assert_eq!(count(&d, ACT_REVIEW_FINDING), 1);
        assert!(find(&d, ACT_REVIEW_BACK, 0).is_some());
        assert!(click(s, &d, ACT_REVIEW_FINDING, 99));
        assert!(contains(&d, "Historical duplicate") && contains(&d, "Dismissed by verification"));
        assert!(!contains(&d, "Reject a response from an obsolete connection"));
    }
    act(s, ACT_REVIEW_BACK, 0);
    assert!(!is_open(s));
    assert_eq!(review_id(s), 20);
    draw(s, &mut d, 1200);
    assert_eq!(count(&d, ACT_REVIEW_ROW), 2);
    assert_eq!(count(&d, ACT_REVIEW_FINDING), 0);
    assert!(click(s, &d, ACT_REVIEW_ROW, 21));
    assert_eq!(finding_id(s), 101);
    draw(s, &mut d, 1200);
    assert_eq!(count(&d, ACT_REVIEW_FINDING), 2);
    assert!(click(s, &d, ACT_REVIEW_FINDING, 102));
    assert_eq!(finding_id(s), 102);
    // Another review's finding is not selectable from this one.
    act(s, ACT_REVIEW_FINDING, 99);
    assert_eq!(finding_id(s), 102);
    draw(s, &mut d, 1200);
    assert!(contains(&d, "Verification rationale") && contains(&d, "Reproduced with a delayed response"));
    // Each review's stored summary and exact usage stay folded under its findings until asked for.
    assert!(!contains(&d, "Stored summary"));
    assert!(click(s, &d, ACT_REVIEW_SUMMARY, 0));
    assert_eq!(with(s, |p, _| p.reviews.summary_id), 21);
    draw(s, &mut d, 390);
    assert!(contains(&d, "Stored summary") && contains(&d, "unknown in / 0 out"));
    act(s, ACT_REVIEW_BACK, 0);
    act(s, ACT_REVIEW_ROW, 20);
    draw(s, &mut d, 390);
    assert!(!contains(&d, "Historical review summary"));
    assert!(click(s, &d, ACT_REVIEW_SUMMARY, 0));
    draw(s, &mut d, 390);
    assert!(contains(&d, "Historical review summary"));
    assert!(contains(&d, "$0.0123 estimated") && contains(&d, "partial cost"));
    assert!(click(s, &d, ACT_REVIEW_SUMMARY, 0));
    assert_eq!(with(s, |p, _| p.reviews.summary_id), 0);
    assert_eq!(with(s, |p, _| p.runs.len()), 0);
    assert_eq!((t.f.reads(), t.f.writes()), (1, 0));
    cleanup(t);
}

#[test]
fn keyboard_and_tab_lead_in_and_out() {
    let t = setup();
    let s = &t.s;
    load(s, false);
    t.f.pump(1);
    assert!(key(s, VK_END.0, false));
    assert_eq!(review_id(s), 20);
    assert!(key(s, VK_UP.0, false));
    assert_eq!(review_id(s), 21);
    assert!(key(s, VK_DOWN.0, false));
    assert_eq!(review_id(s), 20);
    assert!(key(s, VK_HOME.0, false));
    assert_eq!(review_id(s), 21);
    // In the table, going back still leaves the pull request.
    assert!(!back(s));
    assert!(!key(s, VK_BACK.0, false));
    assert!(key(s, VK_RETURN.0, false));
    assert!(is_open(s));
    assert_eq!(finding_id(s), 101);
    assert!(key(s, VK_END.0, false));
    assert_eq!(finding_id(s), 102);
    assert!(key(s, VK_UP.0, false));
    assert_eq!(finding_id(s), 101);
    assert!(key(s, VK_DOWN.0, false));
    assert_eq!(finding_id(s), 102);
    assert!(key(s, VK_DOWN.0, false));
    assert_eq!(finding_id(s), 102);
    assert!(!key(s, VK_DOWN.0, true));
    assert!(!key(s, VK_RETURN.0, false));
    assert!(back(s));
    assert!(!is_open(s));
    assert_eq!(review_id(s), 21);
    assert!(key(s, VK_DOWN.0, false));
    assert!(key(s, VK_RETURN.0, false));
    assert!(is_open(s));
    assert_eq!((review_id(s), finding_id(s)), (20, 99));
    // Other tabs keep the open review and leave going back to the pane; the open Code reviews tab leads back to the table.
    act(s, ACT_PR_TAB, PR_TAB_BODY as isize);
    assert!(!back(s));
    assert!(is_open(s));
    act(s, ACT_PR_TAB, PR_TAB_CODE_REVIEWS as isize);
    assert!(is_open(s));
    let mut d = Doc::new();
    draw(s, &mut d, 1200);
    assert!(find(&d, ACT_PR_TAB, PR_TAB_CODE_REVIEWS as isize).is_some());
    act(s, ACT_PR_TAB, PR_TAB_CODE_REVIEWS as isize);
    assert!(!is_open(s));
    draw(s, &mut d, 1200);
    assert_eq!(find(&d, ACT_PR_TAB, PR_TAB_CODE_REVIEWS as isize), None);
    assert_eq!((t.f.reads(), t.f.writes()), (1, 0));
    cleanup(t);
}

#[test]
fn review_without_findings_shows_its_summary() {
    let t = setup();
    let s = &t.s;
    t.f.state().read_response =
        Some("{\"codeReviews\":[{\"id\":30,\"status\":\"completed\",\"summary\":\"Nothing needs attention.\",\"findings\":[]}]}".into());
    load(s, false);
    t.f.pump(1);
    act(s, ACT_REVIEW_ROW, 30);
    assert!(is_open(s));
    assert_eq!(finding_id(s), 0);
    let mut d = Doc::new();
    draw(s, &mut d, 1200);
    assert!(contains(&d, "Nothing needs attention."));
    assert_eq!(count(&d, ACT_REVIEW_SUMMARY), 0);
    assert_eq!(count(&d, ACT_REVIEW_FINDING), 0);
    assert_eq!(d.regions.len(), 0);
    assert!(!key(s, VK_DOWN.0, false));
    // Its first finding arrives on a poll: the table appears under the summary, which stays unfolded.
    t.f.state().read_response = Some(
        "{\"codeReviews\":[{\"id\":30,\"status\":\"running\",\"summary\":\"Nothing needs attention.\",\"findings\":[{\"id\":31,\"severity\":\"low\",\"title\":\"Late finding\"}]}]}"
            .into(),
    );
    load(s, true);
    t.f.pump(1);
    draw(s, &mut d, 1200);
    assert!(is_open(s));
    assert_eq!(finding_id(s), 31);
    assert_eq!(count(&d, ACT_REVIEW_FINDING), 1);
    assert!(contains(&d, "Nothing needs attention."));
    assert_eq!(count(&d, ACT_REVIEW_SUMMARY), 1);
    assert!(back(s));
    assert!(!is_open(s));
    cleanup(t);
}

#[test]
fn empty_failure_unsupported() {
    let t = setup();
    let s = &t.s;
    let mut d = Doc::new();
    let saved = with_store(|st| std::mem::take(&mut st.routes));
    load(s, false);
    assert_eq!(t.f.reads(), 0);
    draw(s, &mut d, 900);
    assert!(contains(&d, "not supported") && !contains(&d, "0 findings"));
    with_store(|st| st.routes = saved);
    {
        let mut st = t.f.state();
        st.read_status = 503;
        st.read_response = Some("{\"error\":\"no GitHub token for o/r\"}".into());
    }
    load(s, false);
    t.f.pump(1);
    draw(s, &mut d, 900);
    assert!(contains(&d, "no GitHub token for o/r") && !contains(&d, "0 findings"));
    assert!(with(s, |p, _| p.reviews.items.is_none()));
    {
        let mut st = t.f.state();
        st.read_status = 200;
        st.read_response = Some("{}".into());
    }
    load(s, true);
    t.f.pump(1);
    assert!(with(s, |p, _| p.reviews.error.is_some() && p.reviews.items.is_none()));
    t.f.state().read_response = Some("{\"codeReviews\":[]}".into());
    load(s, true);
    t.f.pump(1);
    draw(s, &mut d, 900);
    assert!(with(s, |p, _| p.reviews.error.is_none()));
    assert!(contains(&d, "No stored code reviews"));
    assert_eq!(count(&d, ACT_REVIEW_ROW), 0);
    t.f.state().read_status = 503;
    load(s, true);
    t.f.pump(1);
    draw(s, &mut d, 900);
    assert!(contains(&d, "Previous snapshot"));
    assert_eq!(t.f.writes(), 0);
    cleanup(t);
}

#[test]
fn refresh_replacement_and_stale() {
    for change in 0..6 {
        let t = setup();
        let s = &t.s;
        load(s, false);
        t.f.pump(1);
        act(s, ACT_REVIEW_ROW, 21);
        act(s, ACT_REVIEW_FINDING, 102);
        t.f.state().block_read = true;
        load(s, true);
        assert!(t.f.entered().wait(5000));
        load(s, false);
        load(s, true);
        assert_eq!(t.f.reads(), 2, "one request shared by tabs, even while a poll is held");
        let original = with_store(|st| st.client.clone());
        match change {
            1 => with_store(|st| st.device.id = "other-device".into()),
            2 => with_store(|st| st.client = None),
            3 => with_store(|st| st.server = Some("https://another.example".into())),
            4 => with_store(|st| st.routes.clear()),
            5 => with(s, |p, _| p.project.repo = "other/repo".into()),
            _ => {}
        }
        t.f.resume().set();
        t.f.pump(1);
        if change != 0 {
            assert!(with(s, |p, _| p.reviews.items.is_none()), "change {change}");
            assert_eq!(review_id(s), 0);
            assert!(!is_open(s));
        } else {
            assert_eq!((review_id(s), finding_id(s)), (21, 102));
            assert!(is_open(s));
            t.f.resume().reset();
            {
                let mut st = t.f.state();
                st.block_read = false;
                st.read_response = Some(
                    "{\"codeReviews\":[{\"id\":21,\"status\":\"completed\",\"findings\":[{\"id\":103,\"severity\":\"low\",\"title\":\"Replacement\"}]}]}"
                        .into(),
                );
            }
            load(s, true);
            t.f.pump(1);
            assert_eq!((review_id(s), finding_id(s)), (21, 103));
            assert!(is_open(s));
            assert!(with(s, |p, _| {
                let items = p.reviews.items.as_ref().unwrap();
                code_review_find(items, 21).and_then(|r| code_review_finding(r, 102)).is_none()
            }));
            // A review no longer stored gives way to the table, which selects the newest one left, even when F5 on
            // another tab read the list.
            act(s, ACT_PR_TAB, PR_TAB_BODY as isize);
            t.f.state().read_response = Some(
                "{\"codeReviews\":[{\"id\":25,\"status\":\"running\",\"findings\":[]},{\"id\":20,\"status\":\"completed\",\"findings\":[]}]}"
                    .into(),
            );
            load(s, true);
            t.f.pump(1);
            assert!(!is_open(s));
            assert_eq!((review_id(s), finding_id(s)), (25, 0));
            assert_eq!(with(s, |p, _| p.tab), PR_TAB_BODY);
        }
        with(s, |p, _| p.project.repo = "o/r".into());
        with_store(|st| st.client = original);
        assert_eq!(t.f.writes(), 0);
        cleanup(t);
    }
}

#[test]
fn cancel_on_destroy() {
    let t = setup();
    t.f.state().block_read = true;
    load(&t.s, false);
    assert!(t.f.entered().wait(5000));
    t.s.destroy();
    t.f.resume().set();
    t.f.pump(1);
    assert_eq!(t.f.writes(), 0);
    drop(t.f);
}

#[test]
fn bounded_polling_retry_and_visibility() {
    let t = setup();
    let s = &t.s;
    load(s, false);
    t.f.pump(1);
    for _ in 0..5 {
        poll(s);
    }
    assert_eq!(t.f.reads(), 1);
    with(s, |p, _| p.reviews.next_poll = 0);
    poll(s);
    t.f.pump(1);
    assert_eq!(t.f.reads(), 2);
    {
        let mut st = t.f.state();
        st.read_status = 503;
        st.read_response = Some("{\"error\":\"Unavailable\"}".into());
    }
    *t.retry.lock().unwrap() = Some("60".into());
    with(s, |p, _| p.reviews.next_poll = 0);
    poll(s);
    t.f.pump(1);
    assert!(with(s, |p, _| p.reviews.items.is_some() && p.reviews.error.is_some()));
    assert!(with(s, |p, _| p.reviews.retry_at) >= fake_clock() + 59);
    for _ in 0..5 {
        poll(s);
    }
    assert_eq!(t.f.reads(), 3);
    with(s, |p, _| {
        p.reviews.retry_at = fake_clock() + 60;
        p.reviews.next_poll = 0;
    });
    load(s, true);
    poll(s);
    assert_eq!(t.f.reads(), 3);
    with(s, |p, _| p.reviews.retry_at = 0);
    *t.retry.lock().unwrap() = None;
    {
        let mut st = t.f.state();
        st.read_status = 200;
        st.read_response = Some("{\"codeReviews\":[{\"id\":21,\"status\":\"failed\",\"findings\":[]}]}".into());
    }
    load(s, true);
    t.f.pump(1);
    poll(s);
    assert_eq!(t.f.reads(), 4);
    t.f.state().block_read = true;
    load(s, true);
    assert!(t.f.entered().wait(5000));
    window_visible(s, false);
    assert!(with(s, |p, _| p.reviews.req.is_none()));
    t.f.resume().set();
    t.f.pump(1);
    assert_eq!(with(s, |p, _| p.reviews.items.as_ref().unwrap().at(0).get("status").str().map(str::to_string)).as_deref(), Some("failed"));
    let mut d = Doc::new();
    with(s, |p, _| p.tab = PR_TAB_CODE_REVIEWS);
    theme_set_dpi(192);
    draw(s, &mut d, 780);
    assert!(d.content_width > d.width);
    assert!(contains(&d, "Scroll horizontally"));
    theme_set_dpi(96);
    cleanup(t);
}

#[test]
fn terminal_labels_across_tables_and_details() {
    let t = setup();
    let s = &t.s;
    t.f.state().read_response = Some(final_null_fixture());
    load(s, false);
    t.f.pump(1);
    let mut d = Doc::new();
    for open in [false, true] {
        for review in [false, true] {
            with(s, |p, _| {
                p.reviews.open = open;
                p.reviews.review_id = if review { 23 } else { 22 };
                p.reviews.finding_id = if review { 202 } else { 201 };
                p.reviews.summary_id = if open { p.reviews.review_id } else { 0 };
            });
            draw(s, &mut d, 1200);
            assert!(contains(&d, "no verdict"));
            let counts = with(s, |p, _| code_reviews_counts(p.reviews.items.as_ref().unwrap()));
            assert_eq!(counts, "2 findings: 0 critical, 0 high, 2 medium, 0 low; 0 pending verdicts; 2 without verdict");
            assert!(!contains(&d, "1 pending verdict") && !contains(&d, "partial cost"));
            if !open {
                continue;
            }
            assert!(contains(&d, "not verified"));
            assert!(contains(&d, if review { "stopped before verification" } else { "Inconclusive:" }));
            assert!(contains(&d, if review { "Stored failed review." } else { "Stored completed review." }));
        }
    }
    with(s, |p, _| {
        p.reviews.items = None;
        p.reviews.read = false;
    });
    advance(30);
    t.f.state().read_response = Some(reviews_fixture());
    load(s, false);
    t.f.pump(1);
    with(s, |p, _| {
        p.reviews.open = true;
        p.reviews.review_id = 21;
        p.reviews.finding_id = 101;
    });
    draw(s, &mut d, 390);
    let counts = with(s, |p, _| code_reviews_counts(p.reviews.items.as_ref().unwrap()));
    assert!(counts.contains("1 pending verdict; 0 without verdict"));
    assert!(contains(&d, "pending") && !contains(&d, "not verified"));
    cleanup(t);
}

#[test]
fn completed_snapshots_discover_new_reviews() {
    // PR start, board start, external review, new PR head, and an uncertain PR start.
    for source in 0..5 {
        let t = setup();
        let s = &t.s;
        with_store(|st| {
            st.routes.push(Route { method: "POST".into(), path: "/actions".into(), access: "manage".into() });
            st.device.permission = "admin".into();
        });
        with(s, |p, _| p.pr.set("headRef", "topic"));
        t.f.state().read_response = Some(final_null_fixture());
        load(s, false);
        t.f.pump(1);
        assert!(!with(s, |p, _| code_reviews_running(p.reviews.items.as_ref().unwrap())));
        act(s, ACT_REVIEW_ROW, 22);
        assert_eq!(finding_id(s), 201);
        let action = BoardAction { id: "review".into(), advertised: true, ..Default::default() };
        if source == 0 || source == 4 {
            t.f.state().fail_write = source == 4;
            with(s, |p, cx| start_action(p, cx, &action, None, None));
            t.f.pump(1);
            assert_eq!(t.f.writes(), 1);
            assert_eq!(with(s, |p, _| (p.busy, p.uncertain)), (false, source == 4));
        }
        if source == 1 {
            let board = crate::screens::pulls::new(&Project { repo: "o/r".into(), ..Default::default() });
            board.set_pane(t.f.pane.as_ref());
            let started = |b: &mut PullsScreen, cx: &Cx| board_start(b, cx, 12, "topic", &action, None, None);
            board.with_as::<PullsScreen, _>(started).expect("the board is not busy");
            t.f.pump(1);
            assert_eq!(t.f.writes(), 1);
            let after = board.with_as::<PullsScreen, _>(|b, _| (b.busy, b.write_error.clone())).expect("the board");
            assert_eq!(after, (false, None));
            board.destroy();
        }
        if source == 3 {
            with(s, |p, _| p.pr.set("headSha", "new-head"));
        }
        let mut payload = Json::parse_str(&final_null_fixture()).unwrap();
        let mut r = Json::object();
        r.set_num("id", 24.0);
        r.set("status", "running");
        r.set("headSha", if source == 3 { "new-head" } else { "aaaaaaaaaa1111" });
        r.set("findings", Json::array());
        let with_running = |r: &Json, payload: &mut Json| {
            let mut newest = Json::array();
            newest.push(r.clone());
            for row in Json::parse_str(&final_null_fixture()).unwrap().get("codeReviews").items() {
                newest.push(row.clone());
            }
            payload.set("codeReviews", newest);
            payload.serialize(false)
        };
        t.f.state().read_response = Some(with_running(&r, &mut payload));
        advance(29);
        poll(s);
        load(s, false);
        assert_eq!(t.f.reads(), 1);
        advance(1);
        poll(s);
        poll(s);
        t.f.pump(1);
        assert_eq!(t.f.reads(), 2);
        with(s, |p, _| {
            let items = p.reviews.items.as_ref().unwrap();
            assert!(code_review_find(items, 24).is_some() && code_reviews_running(items));
            let head = p.pr.get("headSha").str().map(str::to_string);
            assert_eq!(code_review_head(code_review_find(items, 24).unwrap(), head.as_deref()), "current head");
        });
        assert_eq!((review_id(s), finding_id(s)), (22, 201));
        assert!(is_open(s));
        r.set("status", "completed");
        t.f.state().read_response = Some(with_running(&r, &mut payload));
        act(s, ACT_PR_TAB, PR_TAB_BODY as isize);
        act(s, ACT_PR_TAB, PR_TAB_CODE_REVIEWS as isize);
        assert_eq!(t.f.reads(), 2, "switching tabs shares the snapshot and deadline");
        advance(30);
        poll(s);
        t.f.pump(1);
        assert_eq!(t.f.reads(), 3);
        assert!(!with(s, |p, _| code_reviews_running(p.reviews.items.as_ref().unwrap())));
        window_visible(s, false);
        advance(60);
        poll(s);
        load(s, false);
        load(s, true);
        assert_eq!(t.f.reads(), 3);
        window_visible(s, true);
        t.f.pump(1);
        assert_eq!(t.f.reads(), 4);
        with(s, |p, _| p.tab = PR_TAB_BODY);
        advance(30);
        poll(s);
        assert_eq!(t.f.reads(), 4);
        act(s, ACT_PR_TAB, PR_TAB_CODE_REVIEWS as isize);
        t.f.pump(1);
        assert_eq!(t.f.reads(), 5);
        assert_eq!(t.f.writes(), usize::from(matches!(source, 0 | 1 | 4)));
        assert_eq!(with(s, |p, _| p.uncertain), source == 4);
        cleanup(t);
    }
}

#[test]
fn cancelled_initial_read_keeps_cadence() {
    let t = setup();
    let s = &t.s;
    t.f.state().block_read = true;
    load(s, false);
    assert!(t.f.entered().wait(5000));
    window_visible(s, false);
    t.f.resume().set();
    t.f.pump(1);
    assert!(with(s, |p, _| !p.reviews.read && p.reviews.items.is_none()));
    window_visible(s, true);
    poll(s);
    advance(29);
    poll(s);
    assert_eq!(t.f.reads(), 1);
    advance(1);
    t.f.state().block_read = false;
    poll(s);
    t.f.pump(1);
    assert_eq!(t.f.reads(), 2);
    assert!(with(s, |p, _| p.reviews.items.is_some()));
    cleanup(t);
}

fn set_bounds(t: &Setup, right: i32, bottom: i32) {
    t.f.pane.as_ref().unwrap().set_bounds(&RECT { left: 0, top: 0, right, bottom });
}

#[test]
fn inspector_selection_and_scroll() {
    let t = setup();
    let s = &t.s;
    let mut payload = polish_fixture();
    t.f.state().read_response = Some(payload.serialize(false));
    load(s, false);
    t.f.pump(1);
    assert_eq!((review_id(s), finding_id(s)), (21, 101));
    act(s, ACT_REVIEW_ROW, 21);
    let mut d = Doc::new();
    for (n, width) in [1652, 390, 780].into_iter().enumerate() {
        theme_set_dpi(if n == 2 { 192 } else { 96 });
        set_bounds(&t, width, 800);
        draw(s, &mut d, width);
        assert_eq!(d.content_width, d.width);
        assert_eq!(d.regions.len(), if n == 0 { 2 } else { 1 });
        assert_eq!(count(&d, ACT_REVIEW_FINDING), 7);
        // Every row remains reachable inside a bounded table; the inspector has its own region on wide panes.
        assert!(d.regions[0].max > 0);
        let table = d.regions[0];
        assert!(d.region_wheel(table.view.left, table.view.top, table.max));
        let scrolled = d.regions[0].scroll;
        with(s, |p, _| p.reviews.reveal_row = true);
        draw(s, &mut d, width);
        assert!(d.regions[0].scroll < scrolled);
        let selected = find(&d, ACT_REVIEW_FINDING, 101).expect("the selected finding");
        let row = d.items[selected].rc;
        assert!(row.top >= d.regions[0].view.top && row.bottom <= d.regions[0].view.bottom);
        assert_eq!(d.hit(row.left + px(3), row.top + px(3)), Some(selected));
        if n == 0 {
            assert!(d.regions[1].view.left > d.regions[0].view.right);
            let before = d.regions[0].scroll;
            let detail = d.regions[1].view;
            d.region_wheel(detail.left, detail.top, px(80));
            assert_eq!(d.regions[0].scroll, before);
        }
        // Rebuilding for a refresh preserves the table position and selected record.
        let before = d.regions[0].scroll;
        draw(s, &mut d, width);
        assert_eq!(d.regions[0].scroll, before);
    }
    theme_set_dpi(96);
    // Reopening a review keeps the finding last read in it; another review starts at its first finding.
    act(s, ACT_REVIEW_FINDING, 105);
    act(s, ACT_REVIEW_BACK, 0);
    act(s, ACT_REVIEW_ROW, 21);
    assert_eq!(finding_id(s), 105);
    act(s, ACT_REVIEW_BACK, 0);
    act(s, ACT_REVIEW_ROW, 23);
    assert_eq!(finding_id(s), 202);
    act(s, ACT_REVIEW_BACK, 0);
    act(s, ACT_REVIEW_ROW, 21);
    assert_eq!(finding_id(s), 101);
    act(s, ACT_REVIEW_FINDING, 105);
    load(s, true);
    t.f.pump(1);
    assert!(is_open(s));
    assert_eq!((review_id(s), finding_id(s)), (21, 105));
    draw(s, &mut d, 1652);
    assert!(contains(&d, "Finding #105"));
    assert_eq!(t.f.writes(), 0);
    // A refresh that drops the selected finding falls back to the review's first, revealed in its table.
    act(s, ACT_REVIEW_FINDING, 107);
    with(s, |p, _| p.reviews.reveal_row = true);
    draw(s, &mut d, 390);
    let old_scroll = d.regions[0].scroll;
    assert!(old_scroll > 0);
    {
        let review = payload.get_mut("codeReviews").and_then(|r| r.at_mut(0)).unwrap();
        let findings = review.get("findings").items();
        let mut kept = Json::array();
        for f in &findings[..findings.len() - 1] {
            kept.push(f.clone());
        }
        review.set("findings", kept);
    }
    t.f.state().read_response = Some(payload.serialize(false));
    load(s, true);
    t.f.pump(1);
    draw(s, &mut d, 390);
    assert_eq!(finding_id(s), 101);
    assert!(d.regions[0].scroll < old_scroll);
    cleanup(t);
}

#[test]
fn inspector_keyboard_page_visibility() {
    let t = setup();
    let s = &t.s;
    let root_backs = Rc::new(Cell::new(0));
    t.f.state().read_response = Some(polish_fixture().serialize(false));
    load(s, false);
    t.f.pump(1);
    let pane = t.f.pane.clone().unwrap();
    pane.set_root(Some(s.clone()));
    with(s, |p, _| p.poller.stop());
    set_bounds(&t, 390, 800);
    act(s, ACT_REVIEW_ROW, 21);
    let window = pane.hwnd();
    let update = || {
        // SAFETY: paints the fixture's own pane.
        let _ = unsafe { UpdateWindow(window) };
    };
    update();
    assert_eq!(pane.with_doc(|d| d.regions.len()), 1);
    pane.scroll_to(pane.with_doc(Doc::height));
    update();
    let before = pane.scroll_y();
    assert!(before > 0);
    assert!(key(s, VK_HOME.0, false));
    update();
    assert!(pane.scroll_y() < before);
    assert!(pane.with_doc(|d| d.regions[0].view.top >= pane.scroll_y() + d.pin_bottom));
    // Force a long stored report so PageDown must scroll the inspector, not the page.
    with(s, |p, _| {
        let review = p.reviews.items.as_mut().unwrap().at_mut(0).unwrap();
        let finding = review.get_mut("findings").and_then(|f| f.at_mut(0)).unwrap();
        let body = "A synthetic paragraph with **evidence** and a [reference](https://example.com/synthetic).\n\n".repeat(50);
        finding.set("body", body.as_str());
    });
    set_bounds(&t, 1652, 800);
    pane.relayout();
    update();
    assert_eq!(pane.with_doc(|d| d.regions.len()), 2);
    assert!(pane.with_doc(|d| d.regions[1].max > 0));
    let (table, page) = (pane.with_doc(|d| d.regions[0].scroll), pane.scroll_y());
    assert!(key(s, VK_NEXT.0, false));
    assert!(pane.with_doc(|d| d.regions[1].scroll > 0));
    assert_eq!(pane.with_doc(|d| d.regions[0].scroll), table);
    assert_eq!(pane.scroll_y(), page);
    assert!(key(s, VK_PRIOR.0, false));
    assert_eq!(pane.with_doc(|d| d.regions[1].scroll), 0);
    assert_eq!(finding_id(s), 101);
    assert_eq!(t.f.writes(), 0);
    // The pane's back keys leave the review before the pull request; Escape first clears selected text.
    let send_key = |vk: u16| {
        // SAFETY: a message to the fixture's own pane.
        unsafe { SendMessageW(window, WM_KEYDOWN, Some(WPARAM(vk as usize)), Some(LPARAM(0))) };
    };
    // C `doc_select_all(pane_doc(..))` first, so the first Escape only clears the selection: the pane's document is not
    // writable from a test here, so this starts without a selection and its first Escape leaves the review.
    assert!(!pane.with_doc(Doc::has_selection));
    send_key(VK_ESCAPE.0);
    assert!(!is_open(s));
    act(s, ACT_REVIEW_ROW, 21);
    send_key(VK_BACK.0);
    assert!(!is_open(s));
    // So does the header's back button, and the table comes back where it was scrolled.
    let counter = root_backs.clone();
    pane.set_root_back(true, Some(Rc::new(move || counter.set(counter.get() + 1))));
    set_bounds(&t, 1652, 360);
    update();
    pane.scroll_to(pane.with_doc(Doc::height));
    update();
    let table_scroll = pane.scroll_y();
    assert!(table_scroll > 0);
    act(s, ACT_REVIEW_ROW, 19);
    update();
    assert!(is_open(s));
    assert_eq!(pane.scroll_y(), 0);
    let at = ((px(34) as u32) | (((pane.content_rect().top / 2) as u32) << 16)) as isize;
    let press = || {
        // SAFETY: as above.
        unsafe {
            SendMessageW(window, WM_LBUTTONDOWN, Some(WPARAM(0)), Some(LPARAM(at)));
            SendMessageW(window, WM_LBUTTONUP, Some(WPARAM(0)), Some(LPARAM(at)));
        }
    };
    press();
    assert!(!is_open(s));
    assert_eq!(root_backs.get(), 0);
    update();
    assert_eq!(pane.scroll_y(), table_scroll);
    press();
    assert_eq!(root_backs.get(), 1);
    pane.set_root_back(false, None);
    pane.set_root(None);
    drop(t.f);
}

#[test]
fn usage_cells_and_totals() {
    let unknown = CodeReviewAmount { value: 0.0, known: 0, unknown: 2 };
    let zero = CodeReviewAmount { value: 0.0, known: 2, unknown: 0 };
    let partial = CodeReviewAmount { value: 1240.0, known: 1, unknown: 2 };
    assert_eq!(review_amount(&unknown, false, false, 0), "Unknown");
    assert_eq!(review_amount(&unknown, true, true, 2), "Unknown\n2 unpriced turns");
    assert_eq!(review_amount(&zero, true, false, 0), "$0.00");
    assert_eq!(review_amount(&partial, false, false, 0), "1.2k\npartial \u{b7} 2 unknown");
    let price = CodeReviewAmount { value: 0.0042, known: 1, unknown: 1 };
    assert_eq!(review_amount(&price, true, true, 3), "<$0.01 estimated\npartial \u{b7} 1 unknown \u{b7} 3 unpriced turns");
}

#[test]
fn usage_columns_and_scoped_totals() {
    // The second half of the C `usage_cells_and_totals`, on the tab.
    let t = setup();
    let s = &t.s;
    load(s, false);
    t.f.pump(1);
    with(s, |p, _| p.tab = PR_TAB_CODE_REVIEWS);
    let mut d = Doc::new();
    draw(s, &mut d, 1652);
    assert_eq!(d.regions.len(), 0);
    assert_eq!(d.content_width, d.width);
    assert!(contains(&d, "Input tokens") && contains(&d, "Output tokens") && contains(&d, "2 displayed reviews"));
    assert!(contains(&d, "partial \u{b7} 1 unknown") && contains(&d, "3 unpriced turns"));
    draw(s, &mut d, 390);
    assert!(d.content_width > d.width);
    assert_eq!(d.regions.len(), 0);
    assert_eq!(t.f.writes(), 0);
    cleanup(t);
}
