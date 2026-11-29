//! Port of tests/app_status_approvals_tests.c: Status reads the pull requests waiting on a person's approval from
//! attention, each with its own review outcome, and approves them in place.

use crate::doc::Doc;
use crate::pane::Pane;
use crate::screens::status::review_cards::{APPROVAL_ACT_APPROVE, APPROVAL_ACT_SEND, APPROVAL_ACTIONS, APPROVAL_FORM_APPROVE};
use crate::screens::status::{self, StatusScreen, internal::STATUS_APPROVALS_BASE};
use crate::screens::{Cx, Screen, ScreenRef};
use crate::store::{self, with_store};
use crate::testing::{self, Event, ScreenFixture};
use briareus_core::api::{TransportRequest, TransportResponse};
use briareus_core::json::Json;
use briareus_core::models::Route;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyboardState, IsWindowEnabled, SetKeyboardState, VK_CONTROL, VK_RETURN};
use windows::Win32::UI::WindowsAndMessaging::{IsWindowVisible, SendMessageW, WM_KEYDOWN};

const INBOX: &str = r#"{"items":[{"id":"a1","kind":"review-approval","sessionId":null,"repo":"one/repo","prNumber":12,"title":"Fix the guard","summary":"High risk: 1 more approval"},{"id":"q","kind":"question","sessionId":"s","repo":"one/repo","title":"Which?"}]}"#;
const REVIEW: &str = r#"{"codeReviews":[],"reviewOutcome":{"outcome":"passed","security":{"policy":"required","result":"passed"},"approvals":{"enabled":true,"result":"pending","headSha":"abcdef1234567890","tier":"high","required":1,"valid":0,"missing":1,"reviewCurrent":true,"risk":{"reasons":[{"code":"sensitive_path","tier":"high","message":"migrations matched"}]},"approvals":[]}},"reviewRounds":{"limit":3,"used":1}}"#;

fn routes(count: usize) -> Vec<Route> {
    let r = |m: &str, p: &str, a: &str| Route { method: m.into(), path: p.into(), access: a.into() };
    let all = [
        r("GET", "/projects", "read"),
        r("GET", "/sessions", "read"),
        r("GET", "/pulls/{number}/code-reviews", "read"),
        r("POST", "/pulls/{number}/approvals", "manage"),
        r("GET", "/attention", "read"),
    ];
    all[..count].to_vec()
}

#[derive(Default)]
struct State {
    inbox: Option<String>,
    review: Option<String>,
    write: Option<String>,
    write_status: i32,
    inbox_status: i32,
    inbox_retry: Option<String>,
    inbox_reads: usize,
    review_reads: usize,
    writes: usize,
    url: Option<String>,
    body: Option<Json>,
    /// Holds a review read, or a write when `hold_write` is set.
    hold: bool,
    hold_write: bool,
}

#[derive(Default)]
struct Stub {
    state: Mutex<State>,
    held: Event,
    release: Event,
}

impl Stub {
    fn st(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
    fn round_trip(&self, r: &TransportRequest<'_>) -> Result<TransportResponse, Option<String>> {
        let (status, retry, answer, hold) = {
            let mut s = self.st();
            let mut status = 200;
            let mut retry = None;
            let answer;
            if r.method == "POST" {
                s.writes += 1;
                s.url = Some(r.url.to_string());
                s.body = Json::parse(r.body);
                if s.write_status != 0 {
                    status = s.write_status;
                }
                answer = s.write.clone().unwrap_or_else(|| "{}".into());
            } else if r.url.contains("/attention") {
                s.inbox_reads += 1;
                let mut a = s.inbox.clone().unwrap_or_else(|| INBOX.into());
                if s.inbox_status != 0 {
                    status = s.inbox_status;
                    a = r#"{"error":"Slow down"}"#.into();
                }
                retry = s.inbox_retry.clone();
                answer = a;
            } else if r.url.contains("/code-reviews") {
                s.review_reads += 1;
                answer = s.review.clone().unwrap_or_else(|| REVIEW.into());
            } else if r.url.contains("/projects") {
                answer = r#"[{"repo":"one/repo","label":"One"}]"#.into();
            } else {
                answer = "[]".into();
            }
            let hold = s.hold && if s.hold_write { r.method == "POST" } else { r.url.contains("/code-reviews") };
            (status, retry, answer, hold)
        };
        if hold {
            self.held.set();
            self.release.wait(10000);
        }
        Ok(TransportResponse { status, content_type: Some("application/json".into()), retry_after: retry, body: answer.into_bytes() })
    }
}

/// A test's fixture, Status mounted as its pane's root, and the stub behind it.
struct Env {
    f: ScreenFixture,
    pane: Pane,
    s: ScreenRef,
    stub: Arc<Stub>,
    dir: PathBuf,
}

static DIRS: AtomicUsize = AtomicUsize::new(0);

fn setup(stub: Stub, permission: &str, route_count: usize, me: i64) -> Env {
    let mut f = ScreenFixture::new(routes(route_count));
    f.set_permission(permission);
    let dir = std::env::temp_dir()
        .join(format!("briareus-status-approvals-tests-{}-{}", std::process::id(), DIRS.fetch_add(1, Ordering::SeqCst)));
    // TODO(wire): core::cache (`briareus_core::cache::DiskCache`).
    let cache = crate::wire::cache::DiskCache::new(&dir);
    cache.remove_all();
    with_store(|s| {
        s.device.user_id = me;
        s.cache = Some(cache);
    });
    let stub = Arc::new(stub);
    let transport = stub.clone();
    f.wrap_transport(move |_t, r| transport.round_trip(r));
    let s = status::new();
    let pane = f.mount(&s);
    pane.set_root(Some(s.clone()));
    Env { f, pane, s, stub, dir }
}

impl Env {
    fn st(&self) -> MutexGuard<'_, State> {
        self.stub.st()
    }
    /// (inbox reads, review reads), under one lock.
    fn reads(&self) -> (usize, usize) {
        let st = self.st();
        (st.inbox_reads, st.review_reads)
    }
    fn with<R>(&self, f: impl FnOnce(&mut StatusScreen, &Cx) -> R) -> R {
        self.s.with_as(f).expect("the screen is not busy")
    }
    fn act(&self, action: i32, arg: isize) {
        testing::action(&self.s, action, arg);
    }
    fn draw(&self) -> Doc {
        let mut doc = Doc::new();
        doc.begin(900);
        self.s.with(|s, cx| s.layout(cx, &mut doc)).expect("the screen is not busy");
        doc.end();
        doc
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        self.stub.release.set();
        self.pane.set_root(None);
        if let Some(cache) = with_store(|s| s.cache.take()) {
            cache.remove_all();
        }
        let _ = std::fs::remove_dir(&self.dir);
    }
}

fn contains(doc: &Doc, text: &str) -> bool {
    doc.items.iter().any(|i| i.text.as_deref().is_some_and(|t| t.contains(text)))
}
fn find(doc: &Doc, action: i32, arg: isize) -> Option<usize> {
    doc.items.iter().position(|i| i.action == action && i.arg == arg)
}

/// Delivers whatever completes within a moment, cancelled requests included, whose count depends on timing.
fn settle() {
    let until = Instant::now() + Duration::from_millis(400);
    while Instant::now() < until {
        store::dispatch();
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn a_pull_waiting_on_approval_shows_its_review_and_risk() {
    // The inbox, projects and sessions are read on showing; then the pull request's own review.
    let e = setup(Stub::default(), "manage", 5, 9);
    e.f.pump(4);
    assert_eq!(e.reads(), (1, 1));
    assert_eq!(e.with(|s, _| s.approvals.len()), 1);
    let doc = e.draw();
    assert!(contains(&doc, "Pull requests"));
    assert!(contains(&doc, "one/repo #12 \u{b7} Fix the guard"));
    assert!(contains(&doc, "High risk: 1 more approval"));
    assert!(contains(&doc, "Review outcome: Passed"));
    assert!(contains(&doc, "Passed \u{b7} required"));
    assert!(contains(&doc, "0 of 1 approval"));
    // What set the risk starts open here, and Approve is offered in place.
    assert!(contains(&doc, "migrations matched"));
    assert!(find(&doc, STATUS_APPROVALS_BASE + APPROVAL_ACT_APPROVE, 0).is_some());
    // A poll inside 30 seconds reads nothing; a read of attention leaves the unchanged review as it was.
    e.with(|s, cx| s.attention_load(cx, false));
    assert!(!e.with(|s, _| store::is_pending(&s.attention_read)));
    e.with(|s, cx| s.attention_load(cx, true));
    e.f.pump(1);
    assert_eq!(e.reads(), (2, 1));
    // A changed summary reads the review again; F5 reads every one again.
    e.st().inbox = Some(r#"{"items":[{"id":"a1","kind":"review-approval","repo":"one/repo","prNumber":12,"summary":"Moved"}]}"#.into());
    e.with(|s, cx| s.attention_load(cx, true));
    e.f.pump(2);
    assert_eq!(e.st().review_reads, 2);
    e.with(|s, cx| s.refresh(cx));
    e.f.pump(4);
    assert_eq!(e.st().review_reads, 3);
}

#[test]
fn approving_in_place_reads_the_inbox_again() {
    let e = setup(Stub::default(), "manage", 5, 9);
    e.f.pump(4);
    e.act(STATUS_APPROVALS_BASE + APPROVAL_ACT_APPROVE, 0);
    let doc = e.draw();
    assert!(find(&doc, STATUS_APPROVALS_BASE + APPROVAL_ACT_SEND, 0).is_some());
    e.st().write = Some(r#"{"approval":{"id":5},"approvals":{"enabled":true,"result":"satisfied","required":1,"valid":1,"missing":0}}"#.into());
    e.st().inbox = Some(r#"{"items":[]}"#.into());
    e.act(STATUS_APPROVALS_BASE + APPROVAL_ACT_SEND, 0);
    e.f.pump(2);
    assert_eq!(e.st().writes, 1);
    assert!(e.st().url.as_deref().unwrap_or("").contains("/api/v1/pulls/12/approvals"));
    let body = e.st().body.clone().unwrap_or_default();
    assert_eq!(body.get("headSha").str(), Some("abcdef1234567890"));
    assert_eq!(body.get("repo").str(), Some("one/repo"));
    // Once the write landed the inbox was read again, and the pull request with its approvals left the list.
    assert_eq!(e.st().inbox_reads, 2);
    assert_eq!(e.with(|s, _| s.approvals.len()), 0);
    assert!(!contains(&e.draw(), "Fix the guard"));
}

#[test]
fn a_server_without_the_inbox_or_a_read_token_approves_nothing() {
    {
        let e = setup(Stub::default(), "manage", 4, 9);
        e.f.pump(2);
        assert_eq!(e.st().inbox_reads, 0);
        assert_eq!(e.with(|s, _| s.approvals.len()), 0);
        assert!(!contains(&e.draw(), "Review outcome"));
    }
    let e = setup(Stub::default(), "read", 5, 9);
    e.f.pump(4);
    let doc = e.draw();
    assert!(contains(&doc, "0 of 1 approval"));
    assert_eq!(find(&doc, STATUS_APPROVALS_BASE + APPROVAL_ACT_APPROVE, 0), None);
}

#[test]
fn hiding_cancels_the_reads_and_showing_reads_them_again() {
    let e = setup(Stub::default(), "manage", 5, 9);
    e.f.pump(4);
    // A review read cut short by hiding Status is read again once it shows.
    e.st().hold = true;
    e.with(|s, cx| {
        s.approvals[0].stale = true;
        s.attention_load(cx, true);
    });
    e.f.pump(1);
    assert!(e.stub.held.wait(10000));
    assert!(e.with(|s, _| store::is_pending(&s.approvals[0].req)));
    e.with(|s, cx| s.visible(cx, false));
    assert!(!e.with(|s, _| store::is_pending(&s.attention_read)));
    assert!(!e.with(|s, _| store::is_pending(&s.approvals[0].req)));
    e.st().hold = false;
    e.stub.release.set();
    // The cancelled read finishes and is discarded.
    settle();
    let before = e.st().review_reads;
    e.with(|s, cx| s.visible(cx, true));
    settle();
    assert_eq!(e.st().review_reads, before + 1);
    assert!(!e.with(|s, _| s.approvals[0].stale));
}

#[test]
fn a_refused_inbox_waits_for_its_retry_after() {
    let e = setup(Stub::default(), "manage", 5, 9);
    settle();
    {
        let mut st = e.st();
        st.inbox_status = 429;
        st.inbox_retry = Some("120".into());
    }
    e.with(|s, cx| s.attention_load(cx, true));
    settle();
    assert!(e.with(|s, _| s.attention_error.is_some()));
    // Polls wait for it past the usual 30 seconds, and so does the forced read an approval landing asks for.
    e.with(|s, cx| {
        s.attention_at = 1.0;
        s.attention_load(cx, false);
        assert!(!store::is_pending(&s.attention_read));
        s.attention_load(cx, true);
        assert!(!store::is_pending(&s.attention_read));
    });
    assert_eq!(e.st().inbox_reads, 2);
    // Once it has passed, the next read goes out.
    {
        let mut st = e.st();
        st.inbox_status = 0;
        st.inbox_retry = None;
    }
    e.with(|s, cx| {
        s.attention_retry_until = 0.0;
        s.attention_load(cx, true);
    });
    settle();
    assert_eq!(e.st().inbox_reads, 3);
    assert!(e.with(|s, _| s.attention_error.is_none()));
}

#[test]
fn a_pull_leaving_attention_hides_controls_and_reports_the_write() {
    for status in [503, 403, 200] {
        let e = setup(Stub::default(), "manage", 5, 9);
        e.f.pump(4);
        e.act(STATUS_APPROVALS_BASE + APPROVAL_ACT_APPROVE, 0);
        e.draw();
        let content = e.pane.content_rect();
        e.with(|s, cx| s.approvals_place(cx, Some(&content), 0));
        let note_box = e.with(|s, _| s.approvals[0].form.note_box).expect("the note box is placed");
        // SAFETY: window queries on our own control.
        unsafe {
            assert!(IsWindowVisible(note_box).as_bool());
            assert!(IsWindowEnabled(note_box).as_bool());
        }
        {
            let mut st = e.st();
            st.hold = true;
            st.hold_write = true;
            st.write_status = status;
            st.write = Some(if status == 200 { "{}" } else { r#"{"error":"Fixture write failed"}"# }.into());
        }
        e.act(STATUS_APPROVALS_BASE + APPROVAL_ACT_SEND, 0);
        assert!(e.stub.held.wait(10000));
        e.st().inbox = Some(r#"{"items":[]}"#.into());
        e.with(|s, cx| s.attention_load(cx, true));
        e.f.pump(1);
        assert_eq!(e.with(|s, _| s.approvals.len()), 1);
        assert!(e.with(|s, _| s.approvals[0].form.writing()));
        // Controls disappear as soon as the list changes, even before the pending repaint.
        // SAFETY: as above.
        unsafe {
            assert!(!IsWindowVisible(note_box).as_bool());
            assert!(!IsWindowEnabled(note_box).as_bool());
        }
        e.draw();
        e.with(|s, cx| s.approvals_place(cx, Some(&content), 0));
        e.stub.release.set();
        e.f.pump(if status == 200 { 2 } else { 1 });
        // The result survives the next poll freeing the owner, including an uncertain write outcome.
        assert!(e.with(|s, _| s.approval_notice.is_some()));
        if status != 200 {
            // SAFETY: window queries and a key sent to our own control; the keyboard state is put back.
            unsafe {
                assert!(!IsWindowVisible(note_box).as_bool());
                assert!(!IsWindowEnabled(note_box).as_bool());
                let mut previous = [0u8; 256];
                let _ = GetKeyboardState(&mut previous);
                let mut keys = [0u8; 256];
                keys[VK_CONTROL.0 as usize] = 0x80;
                let _ = SetKeyboardState(&keys);
                SendMessageW(note_box, WM_KEYDOWN, Some(WPARAM(VK_RETURN.0 as usize)), Some(LPARAM(0)));
                let _ = SetKeyboardState(&previous);
            }
            e.act(STATUS_APPROVALS_BASE + APPROVAL_ACT_SEND, 0);
            e.with(|s, cx| {
                let action = s.approvals[0].form.action_base + APPROVAL_ACT_SEND;
                s.approval_form_action(cx, 0, action, 0)
            });
            settle();
            assert_eq!(e.st().writes, 1);
        }
        e.with(|s, cx| s.attention_load(cx, true));
        e.f.pump(1);
        assert_eq!(e.with(|s, _| s.approvals.len()), 0);
        let doc = e.draw();
        assert!(contains(&doc, "one/repo #12:"));
        if status != 200 {
            assert!(contains(&doc, "Fixture write failed"));
        }
        if status == 503 {
            assert!(contains(&doc, "may still have been saved"));
        }
        assert_eq!(find(&doc, STATUS_APPROVALS_BASE + APPROVAL_ACT_SEND, 0), None);
    }
}

#[test]
fn hidden_write_results_defer_reads_until_showing() {
    for status in [409, 200] {
        let e = setup(Stub::default(), "manage", 5, 9);
        e.f.pump(4);
        {
            let mut st = e.st();
            st.hold = true;
            st.hold_write = true;
            st.write_status = status;
            st.write = Some(if status == 409 { r#"{"error":"Head moved","code":"head_moved"}"# } else { "{}" }.into());
        }
        e.act(STATUS_APPROVALS_BASE + APPROVAL_ACT_APPROVE, 0);
        e.act(STATUS_APPROVALS_BASE + APPROVAL_ACT_SEND, 0);
        assert!(e.stub.held.wait(10000));
        e.with(|s, cx| s.visible(cx, false));
        e.stub.release.set();
        settle();
        assert_eq!(e.reads(), (1, 1));
        if status == 409 {
            assert!(e.with(|s, _| s.approvals[0].stale));
        } else {
            e.st().inbox = Some(r#"{"items":[]}"#.into());
        }
        e.with(|s, cx| s.visible(cx, true));
        settle();
        if status == 409 {
            assert_eq!(e.st().review_reads, 2);
            assert!(!e.with(|s, _| s.approvals[0].stale));
        } else {
            assert_eq!(e.st().inbox_reads, 2);
            assert_eq!(e.with(|s, _| s.approvals.len()), 0);
        }
    }
}

const TWO: &str = r#"{"items":[{"kind":"review-approval","repo":"one/repo","prNumber":12},{"kind":"review-approval","repo":"one/repo","prNumber":13}]}"#;

#[test]
fn merged_cards_have_distinct_actions_before_layout() {
    let stub = Stub::default();
    stub.st().inbox = Some(TWO.into());
    let e = setup(stub, "manage", 5, 9);
    e.f.pump(5);
    assert_eq!(e.with(|s, _| s.approvals.len()), 2);
    e.act(STATUS_APPROVALS_BASE + APPROVAL_ACTIONS + APPROVAL_ACT_APPROVE, 0);
    assert_eq!(e.with(|s, _| (s.approvals[0].form.open, s.approvals[1].form.open)), (0, APPROVAL_FORM_APPROVE));
}

#[test]
fn concurrent_unlisted_writes_keep_both_results() {
    let stub = Stub::default();
    stub.st().inbox = Some(TWO.into());
    let e = setup(stub, "manage", 5, 9);
    e.f.pump(5);
    {
        let mut st = e.st();
        st.hold = true;
        st.hold_write = true;
        st.write_status = 503;
        st.write = Some(r#"{"error":"Fixture write failed"}"#.into());
    }
    for i in 0..2 {
        let base = STATUS_APPROVALS_BASE + i * APPROVAL_ACTIONS;
        e.act(base + APPROVAL_ACT_APPROVE, 0);
        e.act(base + APPROVAL_ACT_SEND, 0);
    }
    let until = Instant::now() + Duration::from_secs(10);
    while e.st().writes < 2 && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(e.st().writes, 2);
    e.st().inbox = Some(r#"{"items":[]}"#.into());
    e.with(|s, cx| s.attention_load(cx, true));
    e.f.pump(1);
    e.stub.release.set();
    e.f.pump(2);
    let doc = e.draw();
    assert!(contains(&doc, "one/repo #12:"));
    assert!(contains(&doc, "one/repo #13:"));
}
