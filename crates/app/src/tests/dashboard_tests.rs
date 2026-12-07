//! Port of tests/app_dashboard_tests.c: the 📊 Dashboard's ledger reads, custom ranges, and the account quota reads
//! with their permissions, cancellation and Retry-After cooldowns.

use crate::doc::{Doc, DocPos};
use crate::pane::Pane;
use crate::screens::ScreenRef;
use crate::screens::dashboard::{self, DashboardScreen};
use crate::screens::dashboard::internal::{FilterId, TIMER_POLL, cache_value, range_dialog, set_preference, test_cache};
use crate::testing::{Event, ScreenFixture};
use briareus_core::api::{TransportRequest, TransportResponse};
use briareus_core::models::Route;
use briareus_core::usage::{USAGE_CUSTOM, UsageRange, UsageWindow, usage_comparison};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

const LEDGER: &str = r#"{"turns":0,"period":"month","month":"2026-10"}"#;
const ACCOUNTS: &str = r#"{"providers":[{"id":7,"label":"Work","binary":"codex"}]}"#;
const STATUS: &str = r#"{"status":{"auth":{"email":"work@example.com"},"usage":{"windows":[{"label":"fixture-window","usedPct":25}]}}}"#;

const LEDGER_READ: usize = 0;
const ACCOUNTS_READ: usize = 1;
const STATUS_READ: usize = 2;

fn routes(count: usize) -> Vec<Route> {
    let r = |p: &str| Route { method: "GET".into(), path: p.into(), access: "admin".into() };
    let all = vec![r("/usage/all"), r("/settings/providers"), r("/settings/providers/{id}/status")];
    all.into_iter().take(count).collect()
}

// MARK: - The stub (C `DashboardStub`)

#[derive(Default)]
struct StubState {
    ledger: Option<String>,
    accounts: Option<String>,
    status: Option<String>,
    second_status: Option<String>,
    retry: Option<String>,
    second_retry: Option<String>,
    block_path: Option<String>,
    accounts_code: i32,
    status_code: i32,
    second_code: i32,
    count: [usize; 3],
    urls: Vec<String>,
    reads: Vec<bool>,
    /// Set by `block`: the kind of read held in the transport.
    block_kind: Option<usize>,
}

#[derive(Default)]
struct Stub {
    state: Mutex<StubState>,
    entered: Event,
    resume: Event,
}

impl Stub {
    fn st(&self) -> MutexGuard<'_, StubState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn round_trip(&self, r: &TransportRequest<'_>) -> Result<TransportResponse, Option<String>> {
        let (response, held) = {
            let mut s = self.st();
            let kind = if r.url.contains("/usage/all") {
                LEDGER_READ
            } else if r.url.contains("/status") {
                STATUS_READ
            } else {
                ACCOUNTS_READ
            };
            s.count[kind] += 1;
            let sequence = s.count[kind];
            s.urls.push(r.url.to_string());
            s.reads.push(r.method == "GET" && r.body.is_empty());
            let mut answer = s.ledger.clone().unwrap_or_else(|| LEDGER.into());
            let mut status = 200;
            if kind == ACCOUNTS_READ {
                answer = s.accounts.clone().unwrap_or_else(|| ACCOUNTS.into());
                if s.accounts_code != 0 {
                    status = s.accounts_code;
                }
            }
            let second = r.url.contains("/8/status");
            if kind == STATUS_READ {
                answer = if second && s.second_status.is_some() { s.second_status.clone() } else { s.status.clone() }
                    .unwrap_or_else(|| STATUS.into());
                let code = if second { s.second_code } else { s.status_code };
                if code != 0 {
                    status = code;
                }
            }
            let delay = if second && s.second_retry.is_some() { s.second_retry.clone() } else { s.retry.clone() }
                .unwrap_or_else(|| "300".into());
            let retry_after = (kind != LEDGER_READ && status == 429).then_some(delay);
            // Own the response before blocking: the next generation may replace the fixture on the UI thread.
            let response = TransportResponse {
                status,
                content_type: Some("application/json".into()),
                retry_after,
                body: answer.into_bytes(),
            };
            let held = match &s.block_path {
                Some(path) => r.url.contains(path.as_str()),
                None => sequence == 1,
            };
            (response, s.block_kind == Some(kind) && held)
        };
        if held {
            self.entered.set();
            self.resume.wait(10000);
        }
        Ok(response)
    }
}

// MARK: - The harness

struct Harness {
    f: ScreenFixture,
    stub: Arc<Stub>,
    pane: Pane,
    screen: RefCell<ScreenRef>,
    delivered: Cell<usize>,
    cache: PathBuf,
}

/// C `setup`: a paired device with `permission` and the first `route_count` routes, a fresh dashboard as the pane's
/// root, and its first poll.
fn setup(stub: Stub, permission: &str, route_count: usize, name: &str) -> Harness {
    let mut f = ScreenFixture::new(routes(route_count));
    f.set_permission(permission);
    set_preference(&UsageWindow::default());
    let cache = std::env::temp_dir().join(format!("briareus-dashboard-tests-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&cache);
    test_cache(&cache);
    let stub = Arc::new(stub);
    let transport = stub.clone();
    f.wrap_transport(move |_, r| transport.round_trip(r));
    let screen = dashboard::new();
    let pane = f.mount(&screen);
    pane.set_root(Some(screen.clone()));
    let h = Harness { f, stub, pane, screen: RefCell::new(screen), delivered: Cell::new(0), cache };
    h.poll();
    h
}

/// C `block`: holds the first read of `kind` (or the one whose URL has `block_path`) in the transport.
fn blocking(kind: usize) -> Stub {
    let stub = Stub::default();
    stub.st().block_kind = Some(kind);
    stub
}

impl Harness {
    fn s(&self) -> ScreenRef {
        self.screen.borrow().clone()
    }
    fn st(&self) -> MutexGuard<'_, StubState> {
        self.stub.st()
    }
    fn count(&self, kind: usize) -> usize {
        self.st().count[kind]
    }
    #[track_caller]
    fn pump(&self, expected: usize) {
        self.f.pump(expected);
        self.delivered.set(self.delivered.get() + expected);
    }
    /// C `poll` and `first_poll`: the poll timer fires.
    fn poll(&self) {
        self.s().with(|s, cx| s.timer(cx, TIMER_POLL)).expect("the screen is not busy");
    }
    #[track_caller]
    fn await_block(&self) {
        assert!(self.stub.entered.wait(10000), "a read was held");
    }
    fn visible(&self, shown: bool) {
        self.s().with(|s, cx| s.visible(cx, shown)).expect("the screen is not busy");
    }
    fn refresh(&self) {
        self.s().with(|s, cx| s.refresh(cx)).expect("the screen is not busy");
    }
    fn dash<R>(&self, f: impl FnOnce(&mut DashboardScreen, &crate::screens::Cx) -> R) -> R {
        self.s().with_as(f).expect("a dashboard that is not busy")
    }
    fn draw(&self, width: i32) -> Doc {
        crate::theme::theme_init();
        let mut doc = Doc::new();
        doc.begin(width);
        self.s().with(|s, cx| s.layout(cx, &mut doc)).expect("the screen is not busy");
        doc.end();
        doc
    }
    #[track_caller]
    fn check_url(&self, url: &str) {
        let matches = self.st().urls.iter().filter(|u| *u == url).count();
        assert_eq!(matches, 1, "{url} was read once; read: {:?}", self.st().urls);
    }
    /// C `cleanup`: every read was a GET without a body, and every one was delivered.
    #[track_caller]
    fn cleanup(self) {
        self.pane.set_root(None);
        let recorded = self.st().urls.len();
        assert_eq!(self.delivered.get(), recorded, "every read was delivered");
        assert!(self.st().reads.iter().all(|r| *r), "every request was a read");
        let cache = self.cache.clone();
        drop(self);
        let _ = std::fs::remove_dir_all(cache);
        set_preference(&UsageWindow::default());
    }
}

fn text_with<'a>(doc: &'a Doc, fixture: &str) -> Option<&'a str> {
    doc.items.iter().filter_map(|i| i.text.as_deref()).find(|t| t.contains(fixture))
}

/// The quota text beside `fixture`, or the fallback line for a missing percentage.
#[track_caller]
fn check_percent(doc: &Doc, fixture: &str, expected: Option<i32>) {
    if let Some(expected) = expected {
        let label = doc.items.iter().position(|it| it.text.as_deref() == Some(fixture)).unwrap_or_else(|| panic!("no label {fixture}"));
        assert_eq!(doc.items[label + 1].text.as_deref(), Some(format!("{expected}% used").as_str()), "{fixture}");
    } else {
        assert_eq!(text_with(doc, fixture), Some(format!("{fixture}: Usage unavailable").as_str()));
    }
}

// MARK: - Tests

#[test]
fn usage_date_dialog_validates_days_and_preserves_cancel() {
    use crate::dialogs::ids::{IDC_USAGE_FROM, IDC_USAGE_TO};
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetActiveWindow, IsWindowEnabled};
    use windows::Win32::UI::WindowsAndMessaging::{
        GetDlgItem, IDCANCEL, IDOK, KillTimer, PostMessageW, SetDlgItemTextW, SetTimer, WM_COMMAND,
    };
    use windows::core::w;
    thread_local! {
        static APPLY: Cell<bool> = const { Cell::new(false) };
        static SEEN: Cell<i32> = const { Cell::new(0) };
        static OK_STATES: RefCell<Vec<bool>> = const { RefCell::new(Vec::new()) };
    }
    unsafe extern "system" fn tick(_: HWND, _: u32, timer: usize, _: u32) {
        // SAFETY: plain window queries and messages on this thread's dialog.
        unsafe {
            let dialog = GetActiveWindow();
            if GetDlgItem(Some(dialog), IDC_USAGE_FROM).is_err() {
                return;
            }
            let _ = KillTimer(None, timer);
            SEEN.with(|s| s.set(s.get() + 1));
            let enabled = |dialog: HWND| GetDlgItem(Some(dialog), IDOK.0).is_ok_and(|ok| IsWindowEnabled(ok).as_bool());
            let _ = SetDlgItemTextW(dialog, IDC_USAGE_FROM, w!("2024-02-30"));
            OK_STATES.with(|o| o.borrow_mut().push(enabled(dialog)));
            let _ = SetDlgItemTextW(dialog, IDC_USAGE_FROM, w!("2024-12-31"));
            let _ = SetDlgItemTextW(dialog, IDC_USAGE_TO, w!("2024-01-01"));
            OK_STATES.with(|o| o.borrow_mut().push(enabled(dialog)));
            let answer = if APPLY.with(Cell::get) { IDOK } else { IDCANCEL };
            let _ = PostMessageW(Some(dialog), WM_COMMAND, WPARAM(answer.0 as usize), LPARAM(0));
        }
    }
    crate::theme::theme_init();
    for apply in [false, true] {
        let range = UsageRange::new("2026-08-03", "2026-08-09");
        APPLY.with(|a| a.set(apply));
        SEEN.with(|s| s.set(0));
        OK_STATES.with(|o| o.borrow_mut().clear());
        // SAFETY: a thread timer whose procedure lives for the program; killed below.
        let timer = unsafe { SetTimer(None, 0, 10, Some(tick)) };
        assert_ne!(timer, 0);
        let accepted = range_dialog(HWND::default(), &range);
        // SAFETY: the timer set above.
        let _ = unsafe { KillTimer(None, timer) };
        assert_eq!(SEEN.with(Cell::get), 1);
        assert_eq!(OK_STATES.with(|o| o.borrow().clone()), vec![false, true]);
        let range = accepted.clone().unwrap_or(range);
        assert_eq!(accepted.is_some(), apply);
        assert_eq!(range.from, if apply { "2024-01-01" } else { "2026-08-03" });
        assert_eq!(range.to, if apply { "2024-12-31" } else { "2026-08-09" });
    }
}

#[test]
fn custom_ranges_read_fresh_isolate_caches_and_discard_stale_or_destroyed_owners() {
    let h = setup(Stub::default(), "admin", 1, "ranges");
    h.pump(1);
    let a = UsageRange::new("2026-03-07", "2026-03-09");
    let b = UsageRange::new("2024-02-29", "2024-02-29");
    assert!(cache_value("usage:month").is_some());
    let reads = h.count(LEDGER_READ);
    assert!(!h.dash(|s, cx| s.apply_range(cx, None)));
    assert_eq!(h.count(LEDGER_READ), reads);
    assert_eq!(h.dash(|s, _| s.window.period), 0);
    assert!(h.dash(|s, _| s.shown().is_some()));
    {
        let mut s = h.st();
        s.block_kind = Some(LEDGER_READ);
        s.block_path = Some("from=2026-03-07".into());
        s.ledger = Some(r#"{"turns":111,"period":"custom"}"#.into());
    }
    assert!(h.dash(|s, cx| s.apply_range(cx, Some(&a))));
    h.await_block();
    assert!(h.dash(|s, _| s.shown().is_none()));
    h.st().ledger = Some(r#"{"turns":222,"period":"custom","comparison":{"totalTokens":1}}"#.into());
    assert!(h.dash(|s, cx| s.apply_range(cx, Some(&b))));
    h.pump(1);
    let turns = |h: &Harness| h.dash(|s, _| s.shown().map(|u| u.get("turns").int_or(0)));
    assert_eq!(turns(&h), Some(222));
    h.stub.resume.set();
    h.pump(1);
    assert_eq!(turns(&h), Some(222));
    assert!(h.dash(|s, _| s.shown().is_some_and(|u| usage_comparison(u).present)));
    h.check_url("https://example.com/api/v1/usage/all?period=custom&from=2026-03-07&to=2026-03-09");
    h.check_url("https://example.com/api/v1/usage/all?period=custom&from=2024-02-29&to=2024-02-29");
    assert_eq!(cache_value("usage:month").map(|v| v.get("turns").int_or(-1)), Some(0));
    assert!(cache_value("usage:custom").is_none());
    assert!(h.dash(|s, cx| s.apply_range(cx, Some(&b))));
    h.pump(1);
    assert_eq!(h.count(LEDGER_READ), reads + 3);
    h.dash(|s, cx| {
        s.pick_only(FilterId::Account, "7");
        s.repick(cx);
    });
    h.pump(1);
    h.check_url("https://example.com/api/v1/usage/all?period=custom&from=2024-02-29&to=2024-02-29&account=7");
    // A newly opened view remembers the days but must not restore a custom payload.
    h.pane.set_root(None);
    let screen = dashboard::new();
    *h.screen.borrow_mut() = screen.clone();
    h.pane.set_root(Some(screen));
    assert!(h.dash(|s, _| s.shown().is_none()));
    h.poll();
    h.pump(1);
    assert_eq!(h.dash(|s, _| s.window.period), USAGE_CUSTOM);
    assert_eq!(h.dash(|s, _| s.window.range.from.clone()), "2024-02-29");
    // Navigation destroys a pending range owner; its late answer must be discarded.
    h.stub.entered.reset();
    h.stub.resume.reset();
    assert!(h.dash(|s, cx| s.apply_range(cx, Some(&a))));
    h.await_block();
    h.pane.set_root(None);
    h.stub.resume.set();
    h.pump(1);
    h.cleanup();
}

#[test]
fn quota_percentages_distinguish_missing_data_from_full_allowance() {
    let stub = Stub::default();
    stub.st().status = Some(
        r#"{"status":{"usage":{"windows":[
        {"label":"partial-fixture","usedPct":25},{"label":"exhausted-fixture","usedPct":100},
        {"label":"unused-fixture","usedPct":0},{"label":"over-fixture","usedPct":120},
        {"label":"under-fixture","usedPct":-10},{"label":"null-fixture","usedPct":null},
        {"label":"string-fixture","usedPct":"25"},{"label":"missing-fixture"}]}}}"#
            .into(),
    );
    let h = setup(stub, "admin", 3, "remaining");
    h.pump(3);
    let mut doc = h.draw(600);
    check_percent(&doc, "partial-fixture", Some(25));
    check_percent(&doc, "exhausted-fixture", Some(100));
    check_percent(&doc, "unused-fixture", Some(0));
    check_percent(&doc, "over-fixture", Some(100));
    check_percent(&doc, "under-fixture", Some(0));
    check_percent(&doc, "null-fixture", None);
    check_percent(&doc, "string-fixture", None);
    check_percent(&doc, "missing-fixture", None);

    doc.search(Some("25% used"));
    assert_eq!(doc.matches.len(), 1);
    let usage = doc.matches[0].item;
    let label = usage - 1;
    let left = doc.items[label].rc;
    let right = doc.items[usage].rc;
    assert_eq!(doc.text_item_at(left.left, left.top), Some(label));
    assert_eq!(doc.item_plain_text(label).as_deref(), Some("partial-fixture"));
    assert_eq!(doc.text_item_at(right.right - 1, right.top), Some(usage));
    assert_eq!(doc.item_plain_text(usage).as_deref(), Some("25% used"));
    doc.sel_anchor = doc.position_at(left.left, left.top);
    doc.sel_focus = doc.position_at(right.right, right.top);
    assert_eq!(doc.sel_anchor, Some(DocPos { item: label, offset: 0 }));
    assert_eq!(doc.selection_text().as_deref(), Some("partial-fixture 25% used"));
    h.cleanup();
}

#[test]
fn reads_each_valid_account_once_while_ledger_polls_continue() {
    let stub = blocking(ACCOUNTS_READ);
    {
        let mut s = stub.st();
        s.accounts = Some(r#"{"providers":[{"id":7,"label":"Work"},{"id":8,"label":"Personal","active":false},{"id":0}]}"#.into());
        s.second_code = 404;
    }
    let h = setup(stub, "admin", 3, "accounts");
    h.await_block();
    h.pump(1);
    h.poll();
    h.pump(1);
    h.poll();
    h.pump(1);
    assert_eq!(h.count(ACCOUNTS_READ), 1);
    h.stub.resume.set();
    h.pump(3);
    assert_eq!(h.count(STATUS_READ), 2);
    h.check_url("https://example.com/api/v1/settings/providers");
    h.check_url("https://example.com/api/v1/settings/providers/7/status");
    h.check_url("https://example.com/api/v1/settings/providers/8/status");
    for width in [360, 980, 1600] {
        let doc = h.draw(width);
        assert!(text_with(&doc, "work@example.com").is_some());
        assert!(text_with(&doc, "Personal").is_some());
        check_percent(&doc, "fixture-window", Some(25));
    }
    h.cleanup();
}

#[test]
fn quota_reads_respect_permissions_and_recover_from_malformed_or_empty_accounts() {
    for restricted in [false, true] {
        let name = if restricted { "restricted" } else { "read-only" };
        let h = setup(Stub::default(), if restricted { "admin" } else { "read" }, if restricted { 2 } else { 3 }, name);
        if restricted {
            h.pump(1);
        }
        assert_eq!(h.count(ACCOUNTS_READ), 0);
        assert_eq!(h.count(STATUS_READ), 0);
        assert_eq!(h.count(LEDGER_READ), usize::from(restricted));
        assert!(text_with(&h.draw(600), "work@example.com").is_none());
        h.cleanup();
    }
    let stub = Stub::default();
    stub.st().accounts = Some("{}".into());
    let h = setup(stub, "admin", 3, "malformed");
    h.pump(2);
    assert_eq!(h.count(STATUS_READ), 0);
    {
        let mut s = h.st();
        s.accounts = Some(ACCOUNTS.into());
        s.status = Some(r#"{"status":{"auth":{"email":"missing@example.com"},"usage":null}}"#.into());
    }
    h.poll();
    h.pump(3);
    let doc = h.draw(600);
    assert!(text_with(&doc, "missing@example.com").is_some());
    assert!(text_with(&doc, "Quota:").is_none_or(|q| !q.contains('%')));
    for invalid in ["{}", r#"{"status":{"usage":{"windows":[{"usedPct":1e999}]}}}"#] {
        h.st().status = Some(invalid.into());
        h.poll();
        h.pump(3);
        let doc = h.draw(600);
        assert!(text_with(&doc, "Work").is_some());
        assert!(text_with(&doc, "Quota:").is_none_or(|q| !q.contains('%')));
    }
    h.st().accounts = Some(r#"{"providers":[]}"#.into());
    h.poll();
    h.pump(2);
    let doc = h.draw(600);
    assert_eq!(h.count(STATUS_READ), 3);
    assert!(text_with(&doc, "missing@example.com").is_none());
    h.cleanup();
}

#[test]
fn hiding_discards_in_flight_account_and_status_responses() {
    for kind in [ACCOUNTS_READ, STATUS_READ] {
        let h = setup(blocking(kind), "admin", 3, &format!("hidden-{kind}"));
        h.pump(if kind == ACCOUNTS_READ { 1 } else { 2 });
        h.await_block();
        h.visible(false);
        h.stub.resume.set();
        h.pump(1);
        assert_eq!(h.count(STATUS_READ), usize::from(kind == STATUS_READ));
        assert!(text_with(&h.draw(600), "work@example.com").is_none());
        h.poll();
        assert_eq!(h.count(LEDGER_READ), 1);
        h.visible(true);
        h.poll();
        h.pump(3);
        let doc = h.draw(600);
        assert!(text_with(&doc, "work@example.com").is_some());
        check_percent(&doc, "fixture-window", Some(25));
        h.cleanup();
    }
}

#[test]
fn fresh_refresh_replaces_pending_account_and_status_reads() {
    for kind in [ACCOUNTS_READ, STATUS_READ] {
        let h = setup(blocking(kind), "admin", 3, &format!("fresh-{kind}"));
        h.pump(if kind == ACCOUNTS_READ { 1 } else { 2 });
        h.await_block();
        {
            let mut s = h.st();
            s.accounts = Some(r#"{"providers":[{"id":3}]}"#.into());
            s.status = Some(
                r#"{"status":{"auth":{"email":"replacement@example.com"},"usage":{"windows":[{"label":"replacement-window","usedPct":10}]}}}"#
                    .into(),
            );
        }
        h.refresh();
        h.pump(3);
        h.check_url("https://example.com/api/v1/settings/providers/3/status?fresh=1");
        h.stub.resume.set();
        h.pump(1);
        assert_eq!(h.count(STATUS_READ), if kind == ACCOUNTS_READ { 1 } else { 2 });
        let doc = h.draw(600);
        assert!(text_with(&doc, "replacement@example.com").is_some());
        assert!(text_with(&doc, "work@example.com").is_none());
        check_percent(&doc, "replacement-window", Some(10));
        h.cleanup();
    }
}

#[test]
fn quota_cooldown_survives_successful_ledger_reads_and_visibility_changes() {
    for status_failure in 0..3 {
        let stub = if status_failure > 0 { blocking(STATUS_READ) } else { Stub::default() };
        {
            let mut s = stub.st();
            if status_failure > 0 {
                s.block_path = Some("/8/status".into());
                s.accounts = Some(r#"{"providers":[{"id":7},{"id":8}]}"#.into());
                s.status_code = 429;
                s.second_status = Some(STATUS.into());
                if status_failure == 2 {
                    s.second_code = 429;
                    s.second_retry = Some("0.25".into());
                }
            } else {
                s.accounts_code = 429;
            }
        }
        let h = setup(stub, "admin", 3, &format!("cooldown-{status_failure}"));
        if status_failure > 0 {
            h.pump(3);
            h.await_block();
            h.stub.resume.set();
            h.pump(1);
        } else {
            h.pump(2);
        }
        if status_failure == 2 {
            // A shorter later failure must not replace the first deadline.
            std::thread::sleep(Duration::from_millis(300));
        }
        let (accounts, statuses) = (h.count(ACCOUNTS_READ), h.count(STATUS_READ));
        for _ in 0..3 {
            h.poll();
            h.pump(1);
        }
        assert_eq!(h.count(ACCOUNTS_READ), accounts);
        assert_eq!(h.count(STATUS_READ), statuses);
        h.visible(false);
        h.visible(true);
        h.poll();
        h.pump(1);
        assert_eq!(h.count(ACCOUNTS_READ), accounts);
        // Explicit refresh can request fresh quotas despite a periodic-read cooldown.
        {
            let mut s = h.st();
            s.accounts_code = 0;
            s.status_code = 0;
            s.second_code = 0;
            s.block_path = None;
        }
        h.refresh();
        h.pump(if status_failure > 0 { 4 } else { 3 });
        assert!(text_with(&h.draw(600), "work@example.com").is_some());
        h.cleanup();
    }
}

#[test]
fn quota_reads_resume_when_retry_after_expires() {
    let stub = Stub::default();
    {
        let mut s = stub.st();
        s.accounts_code = 429;
        s.retry = Some("0.25".into());
    }
    let h = setup(stub, "admin", 3, "expiry");
    h.pump(2);
    // Use the real clock, with a short transport deadline, rather than changing screen internals.
    std::thread::sleep(Duration::from_millis(300));
    h.st().accounts_code = 0;
    h.poll();
    h.pump(3);
    assert_eq!(h.count(ACCOUNTS_READ), 2);
    assert_eq!(h.count(STATUS_READ), 1);
    check_percent(&h.draw(600), "fixture-window", Some(25));
    h.cleanup();
}

/// Not in the C suite: a full ledger lays out at both widths, and a breakdown row filters (and unfilters) the ledger.
#[test]
fn a_full_ledger_lays_out_and_its_rows_filter() {
    use crate::screens::HeaderInfo;
    use crate::screens::dashboard::internal::ACT_ROW;
    let stub = Stub::default();
    let project = |key: &str, tokens: i32| {
        format!(r#"{{"key":"{key}","label":"{key}","turns":2,"sessions":1,"totalTokens":{tokens},"inputTokens":1,"outputTokens":2,"durationMs":1500,"costUsd":0.5}}"#)
    };
    let projects: Vec<String> = ["alpha", "beta", "gamma", "delta", "epsilon"].iter().zip([500, 400, 300, 200, 100]).map(|(k, t)| project(k, t)).collect();
    stub.st().ledger = Some(format!(
        r#"{{"turns":10,"sessions":5,"period":"7d","unit":"day","today":"2026-08-04","totalTokens":1500,"costUsd":2.5,
        "buckets":[{{"date":"2026-08-03","turns":4,"totalTokens":900,"costUsd":1}},{{"date":"2026-08-04","turns":6,"totalTokens":600}},{{"date":"2026-08-05","turns":1,"totalTokens":5}}],
        "projects":[{}],"models":[{{"key":"m1","model":"m1","provider":"p","totalTokens":1500}}],
        "topSessions":[{{"key":"s1","label":"First session","repo":"o/r","turns":3,"totalTokens":1200,"costUsd":1.25}}],
        "options":{{"projects":[{{"key":"alpha","label":"Alpha project"}}]}}}}"#,
        projects.join(",")
    ));
    let h = setup(stub, "admin", 1, "full");
    h.pump(1);
    for width in [600, 1600] {
        let doc = h.draw(width);
        assert!(text_with(&doc, "Tokens per day").is_none(), "the chart title is painted, not text");
        assert!(text_with(&doc, "By project").is_some());
        assert!(text_with(&doc, "By model").is_some());
        assert!(text_with(&doc, "share of tokens").is_some(), "five projects make a ring");
        assert!(text_with(&doc, "Most expensive sessions in this selection").is_some());
        assert!(text_with(&doc, "$2.50").is_some());
        assert!(text_with(&doc, "All projects \u{25BE}").is_some());
    }
    let mut info = HeaderInfo::default();
    h.s().with(|s, cx| s.header(cx, &mut info));
    assert_eq!(info.title, "\u{1F4CA} Dashboard");
    assert!(info.subtitle.ends_with("5 projects with usage \u{B7} 10 turns"), "{}", info.subtitle);
    assert_eq!(info.buttons.len(), 2);
    crate::testing::action(&h.s(), ACT_ROW, 0);
    h.pump(1);
    h.check_url("https://example.com/api/v1/usage/all?period=month&project=alpha");
    let mut info = HeaderInfo::default();
    h.s().with(|s, cx| s.header(cx, &mut info));
    assert!(info.subtitle.contains(" \u{B7} only Alpha project \u{B7} "), "{}", info.subtitle);
    assert!(text_with(&h.draw(600), "Alpha project \u{25BE}").is_some());
    crate::testing::action(&h.s(), ACT_ROW, 0);
    h.pump(1);
    assert!(h.dash(|s, _| !s.any_pick()));
    h.cleanup();
}

#[test]
fn the_registry_opens_the_dashboard() {
    let s = crate::screens::open(crate::screens::ScreenKind::Dashboard);
    assert!(s.has_id("dashboard"));
    assert!(s.flags().detachable);
    assert!(s.with_as(|_: &mut DashboardScreen, _| ()).is_some());
}
