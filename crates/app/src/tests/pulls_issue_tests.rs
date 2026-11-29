//! Port of the issue screen cases of tests/app_pulls_tests.c (test_truncated_issue_is_not_gone_and_reads_detail),
//! with the C file's shared transport and reset as private helpers, and checks of the issue screen's own parts.

use crate::screens::ScreenRef;
use crate::screens::pulls::internal::{FlowData, IssueScreen};
use crate::screens::pulls::issue_detail_new;
use crate::screens::pulls::pull_badges::{col_make, flow_add, flow_new};
use crate::store::with_store;
use crate::testing::{ScreenFixture, draw};
use crate::theme::{FontId, px};
use briareus_core::api::TransportResponse;
use briareus_core::board::IssueSummary;
use briareus_core::cache::DiskCache;
use briareus_core::json::Json;
use briareus_core::models::{Project, Route};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

/// The C file's counters and answers (`list_calls`, `detail_calls`, `list_body`, ...).
#[derive(Default)]
struct Answers {
    list_calls: AtomicUsize,
    detail_calls: AtomicUsize,
    session_calls: AtomicUsize,
    list_body: Mutex<String>,
}

/// The C file's `routes`, of which a test lists the first `count`.
fn routes(count: usize) -> Vec<Route> {
    let r = |m: &str, p: &str| Route { method: m.into(), path: p.into(), access: "read".into() };
    let all = vec![r("GET", "/pulls"), r("GET", "/sessions"), r("GET", "/issues/{number}"), r("GET", "/pulls/{pr}"), r("GET", "/issues")];
    all.into_iter().take(count).collect()
}

/// The C file's `transport`, as far as the issue screen reads: the board, the issue, and the sessions.
fn transport(f: &ScreenFixture, answers: &Arc<Answers>) {
    let answers = answers.clone();
    f.wrap_transport(move |_t, r| {
        let payload = if r.url.contains("/pulls?") {
            answers.list_calls.fetch_add(1, Ordering::SeqCst);
            answers.list_body.lock().unwrap().clone()
        } else if r.url.contains("/issues/") {
            answers.detail_calls.fetch_add(1, Ordering::SeqCst);
            r#"{"issue":{"number":101,"title":"Outside page","state":"open","body":"Still accessible"}}"#.to_string()
        } else {
            answers.session_calls.fetch_add(1, Ordering::SeqCst);
            r#"{"sessions":[]}"#.to_string()
        };
        Ok(TransportResponse { status: 200, content_type: Some("application/json".into()), retry_after: None, body: payload.into_bytes() })
    });
}

/// The C file's `reset`: a fresh cache and the default board.
fn reset(name: &str) -> Arc<DiskCache> {
    let dir = std::env::temp_dir().join(format!("briareus-pulls-issue-tests-{name}-{}", std::process::id()));
    let cache = Arc::new(DiskCache::new(dir));
    cache.remove_all();
    with_store(|s| {
        s.cache = Some(cache.clone());
        s.device.id = format!("test-device-{name}");
    });
    cache
}

fn project() -> Project {
    Project { repo: "o/r".into(), label: Some("Test".into()), ..Default::default() }
}

fn outside_page() -> IssueSummary {
    IssueSummary { number: 101, title: "Outside page".into(), ..Default::default() }
}

/// The C file's `layout_contains`: some item's text holds `text`.
fn layout_contains(s: &ScreenRef, text: &str) -> bool {
    draw(s).items.iter().any(|i| i.text.as_deref().is_some_and(|t| t.contains(text)))
}

fn set_routes(count: usize) {
    with_store(|s| s.routes = routes(count));
}

#[test]
fn truncated_issue_is_not_gone_and_reads_detail() {
    let mut f = ScreenFixture::new(routes(3));
    let cache = reset("truncated");
    let answers = Arc::new(Answers::default());
    *answers.list_body.lock().unwrap() = r#"{"pulls":[],"issues":[],"issuesTruncated":true}"#.into();
    transport(&f, &answers);
    let s = issue_detail_new(&project(), &outside_page());
    f.mount(&s);
    s.with(|s, cx| s.refresh(cx));
    f.pump(3);
    assert_eq!(answers.detail_calls.load(Ordering::SeqCst), 1);
    assert!(layout_contains(&s, "Still accessible"));
    assert!(!layout_contains(&s, "This issue is no longer on the board"));
    // Older servers without detail must still preserve the supplied row on an incomplete list.
    drop(s);
    cache.remove_all();
    set_routes(2);
    let s = issue_detail_new(&project(), &outside_page());
    f.mount(&s);
    s.with(|s, cx| s.refresh(cx));
    f.pump(2);
    assert!(!layout_contains(&s, "This issue is no longer on the board"));
    cache.remove_all();
}

// MARK: - The issue screen's own parts

#[test]
fn flow_keeps_each_word_with_its_spaces_and_a_chip_whole() {
    let mut f: FlowData = flow_new(px(22));
    flow_add(&mut f, "added  the label ", FontId::Footnote, 0, false);
    flow_add(&mut f, "needs review", FontId::CaptionSemibold, 0, true);
    let runs: Vec<(&str, bool)> = f.runs.iter().map(|r| (r.text.as_str(), r.chip)).collect();
    assert_eq!(runs, [("added  ", false), ("the ", false), ("label ", false), ("needs review", true)]);
    let c = col_make(10, 200);
    assert_eq!((c.ix, c.iw), (10 + px(12), 200 - px(24)));
}

#[test]
fn a_board_cut_short_says_nothing_about_the_issue_and_a_whole_one_does() {
    let _f = ScreenFixture::new(routes(2));
    let mut s = IssueScreen { project: project(), issue: outside_page(), ..Default::default() };
    s.board_show(&Json::parse_str(r#"{"pulls":[],"issues":[],"issuesTruncated":true}"#).unwrap(), false);
    assert!(s.board_read && !s.gone);
    s.board_show(&Json::parse_str(r#"{"pulls":[],"issues":[{"number":5,"title":"Other"}]}"#).unwrap(), false);
    assert!(s.gone);
    // A saved board only fills in.
    s.gone = false;
    s.board_show(&Json::parse_str(r#"{"pulls":[],"issues":[]}"#).unwrap(), true);
    assert!(!s.gone);
    // Its own read brings it back, with its sub-issues; another issue's read is ignored.
    s.gone = true;
    let other = Json::parse_str(r#"{"number":7,"title":"Seven"}"#).unwrap();
    s.detail_show(&other);
    assert!(s.gone && s.detail.is_none());
    let read = Json::parse_str(r#"{"number":101,"title":"Renamed","subIssues":{"total":2,"items":[{"number":3},{"title":"no number"}]}}"#).unwrap();
    s.detail_show(&read);
    assert!(!s.gone);
    assert_eq!(s.issue.title, "Renamed");
    assert_eq!(s.subs.len(), 1);
}

#[test]
fn the_saved_issue_and_timeline_show_before_any_read() {
    let timeline_route = Route { method: "GET".into(), path: "/issues/{issue}/timeline".into(), access: "read".into() };
    let mut f = ScreenFixture::new(routes(5).into_iter().chain([timeline_route]).collect());
    assert!(crate::store::supports("issue") && crate::store::supports("issue_timeline"));
    let cache = reset("saved");
    cache.store(&Json::parse_str(r#"{"issue":{"number":101,"title":"Outside page","state":"closed","stateReason":"not_planned","body":"Saved body"}}"#).unwrap(), "issue:o/r#101");
    let timeline = r#"{"events":[{"kind":"labeled","actor":"octo","label":{"name":"bug"}},{"kind":"commented","actor":"octo","body":"A saved comment"},{"kind":"unknown"}],"nextPage":2}"#;
    cache.store(&Json::parse_str(timeline).unwrap(), "issue-timeline:o/r#101");
    let s = issue_detail_new(&project(), &outside_page());
    f.mount(&s);
    assert!(layout_contains(&s, "Saved body"));
    assert!(s.with_as(|s: &mut IssueScreen, _| s.is_closed()).unwrap());
    assert!(layout_contains(&s, "A saved comment"));
    assert!(layout_contains(&s, "Show more activity"));
    assert_eq!(s.with_as(|s: &mut IssueScreen, _| s.events.as_ref().map_or(0, Json::count)).unwrap(), 3);
    cache.remove_all();
}
