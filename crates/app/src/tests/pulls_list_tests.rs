//! Port of the board cases of tests/app_pulls_tests.c: the real screen refresh/visibility/activation and request
//! completion paths of a project's board, its filters, Issues tab and pages, and the shared pull list cooldown.
//! The issue and pull request cases are in pulls_issue_tests.rs and pulls_pull_tests.rs.

use crate::common::{pulls_note_failure, pulls_note_success, pulls_retry_deadline};
use crate::detached;
use crate::doc::{ACTION_TIP, ButtonStyle, Doc};
use crate::pane::Pane;
use crate::screens::conversation::control_text;
use crate::screens::pulls::internal::*;
use crate::screens::pulls::list_issues::{board_issue_closed, listed_issues};
use crate::screens::pulls::list_search::ID_PULL_SEARCH;
use crate::screens::pulls::{issue_detail_new, pull_detail_new};
use crate::screens::{Cx, HeaderButton, HeaderInfo, Screen, ScreenRef, placeholder, ScreenKind};
use crate::store::with_store;
use crate::testing::{Event, ScreenFixture, draw, FIXTURE_TOKEN};
use crate::theme::{format_relative, px};
use briareus_core::api::{ApiClient, ApiError, ApiErrorKind, ServerAddress, TransportRequest, TransportResponse};
use briareus_core::board::{FilterKind, IssueSummary, board_filter_set, pull_summaries_parse};
use briareus_core::cache::DiskCache;
use briareus_core::json::Json;
use briareus_core::models::{Project, Route, board_date_parse, sessions_parse};
use briareus_core::strutil::utf8_to_wide;
use std::cell::Cell;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{VK_ESCAPE, VK_F5};
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyWindow, GA_ROOT, GetAncestor, GetDlgItem, GetWindowTextLengthW, IsWindow, KillTimer, MSG, PM_REMOVE, PeekMessageW, SendMessageW,
    SetDlgItemTextW, WM_KEYDOWN, WM_TIMER,
};
use windows::core::PCWSTR;

// MARK: - The transport (the C test's own)

struct Cfg {
    list_status: i32,
    list_body: String,
    retry_header: Option<String>,
    page_body: Option<String>,
    page_url: String,
    network_fail: bool,
    reject_fresh: bool,
    page_fail: bool,
}

const KEEP_BODY: &str = r#"{"pulls":[{"number":1,"title":"Keep this row"}],"issues":[],"syncedAt":"2026-10-07T12:00:00.000Z"}"#;

impl Default for Cfg {
    fn default() -> Self {
        Cfg {
            list_status: 200,
            list_body: KEEP_BODY.to_string(),
            retry_header: None,
            page_body: None,
            page_url: String::new(),
            network_fail: false,
            reject_fresh: false,
            page_fail: false,
        }
    }
}

/// What the transport answers and counts, shared with the workers. `hold`/`page_hold` gate the board read and an
/// issue page read: while on, the read sets `entered` and waits (5 s at most) for the event.
#[derive(Default)]
struct Wire {
    cfg: Mutex<Cfg>,
    list_calls: AtomicUsize,
    session_calls: AtomicUsize,
    detail_calls: AtomicUsize,
    pull_calls: AtomicUsize,
    fresh_calls: AtomicUsize,
    page_calls: AtomicUsize,
    hold_on: AtomicBool,
    hold: Event,
    entered: Event,
    page_hold_on: AtomicBool,
    page_hold: Event,
    page_entered: Event,
}

impl Wire {
    fn cfg(&self) -> std::sync::MutexGuard<'_, Cfg> {
        self.cfg.lock().unwrap_or_else(|e| e.into_inner())
    }
    fn count(c: &AtomicUsize) -> usize {
        c.load(Ordering::SeqCst)
    }
    fn round_trip(&self, r: &TransportRequest<'_>) -> Result<TransportResponse, Option<String>> {
        let url = r.url;
        let mut status = 200;
        let mut retry_after = None;
        let payload: String = if url.contains("/pulls?") {
            self.list_calls.fetch_add(1, Ordering::SeqCst);
            let (s, body, retry, reject, fail) = {
                let c = self.cfg();
                (c.list_status, c.list_body.clone(), c.retry_header.clone(), c.reject_fresh, c.network_fail)
            };
            status = s;
            let mut body = body;
            if url.contains("fresh=1") {
                self.fresh_calls.fetch_add(1, Ordering::SeqCst);
                if reject {
                    status = 400;
                    body = r#"{"error":"Unknown fresh argument"}"#.to_string();
                }
            }
            retry_after = retry;
            if self.hold_on.load(Ordering::SeqCst) {
                self.entered.set();
                self.hold.wait(5000);
            }
            if fail {
                return Err(Some("Connection failed".to_string()));
            }
            body
        } else if url.contains("/issues?") {
            self.page_calls.fetch_add(1, Ordering::SeqCst);
            let body = {
                let mut c = self.cfg();
                c.page_url = url.to_string();
                c.page_body.clone().unwrap_or_default()
            };
            if self.page_hold_on.load(Ordering::SeqCst) {
                self.page_entered.set();
                self.page_hold.wait(5000);
            }
            if self.cfg().page_fail {
                return Err(Some("Connection failed".to_string()));
            }
            body
        } else if url.contains("/pulls/") {
            self.pull_calls.fetch_add(1, Ordering::SeqCst);
            r#"{"pr":{"number":1,"title":"Pull detail","state":"open","body":"Description"}}"#.to_string()
        } else if url.contains("/issues/") {
            self.detail_calls.fetch_add(1, Ordering::SeqCst);
            r#"{"issue":{"number":101,"title":"Outside page","state":"open","body":"Still accessible"}}"#.to_string()
        } else {
            self.session_calls.fetch_add(1, Ordering::SeqCst);
            r#"{"sessions":[]}"#.to_string()
        };
        Ok(TransportResponse { status, content_type: Some("application/json".to_string()), retry_after, body: payload.into_bytes() })
    }
}

fn route(method: &str, path: &str) -> Route {
    Route { method: method.into(), path: path.into(), access: "read".into() }
}

/// `routes[..n]` of the C test: pulls, sessions, an issue, a pull request, the issue pages.
fn routes(n: usize) -> Vec<Route> {
    let all = vec![
        route("GET", "/pulls"),
        route("GET", "/sessions"),
        route("GET", "/issues/{issue}"),
        route("GET", "/pulls/{pr}"),
        route("GET", "/issues"),
    ];
    all.into_iter().take(n).collect()
}

fn set_routes(n: usize) {
    with_store(|s| s.routes = routes(n));
}

static DIRS: AtomicUsize = AtomicUsize::new(0);

thread_local! {
    static ACCOUNTS: Cell<usize> = const { Cell::new(0) };
}

/// Active deadlines deliberately survive response-cache deletion; another account starts afresh.
fn next_account() {
    let n = ACCOUNTS.with(|a| {
        let n = a.get();
        a.set(n + 1);
        n
    });
    with_store(|s| s.device.id = format!("test-device-{n}"));
}

fn expire() {
    next_account();
}

/// The C suite's globals: the store on the test transport, its cache, and a pane.
struct Suite {
    f: ScreenFixture,
    wire: Arc<Wire>,
    pane: Pane,
    dir: PathBuf,
    cache: Arc<DiskCache>,
}

impl Suite {
    fn new() -> Suite {
        let mut f = ScreenFixture::new(routes(2));
        let wire = Arc::new(Wire::default());
        let w = wire.clone();
        f.client.set_transport(Arc::new(move |r: &TransportRequest<'_>| w.round_trip(r)));
        let dir = std::env::temp_dir()
            .join(format!("briareus-pulls-list-tests-{}-{}", std::process::id(), DIRS.fetch_add(1, Ordering::SeqCst)));
        let cache = Arc::new(DiskCache::new(dir.clone()));
        let c = cache.clone();
        with_store(|s| {
            s.cache = Some(c);
            s.device.permission = "read".to_string();
            s.server = Some("https://test.example".to_string());
        });
        let pane = f.mount(&placeholder(ScreenKind::Placeholder, None));
        let suite = Suite { f, wire, pane, dir, cache };
        suite.reset();
        suite
    }
    fn reset(&self) {
        self.pane.set_root(None);
        self.cache.remove_all();
        for c in [
            &self.wire.list_calls,
            &self.wire.session_calls,
            &self.wire.detail_calls,
            &self.wire.pull_calls,
            &self.wire.fresh_calls,
            &self.wire.page_calls,
        ] {
            c.store(0, Ordering::SeqCst);
        }
        *self.wire.cfg() = Cfg::default();
        set_routes(2);
        next_account();
    }
    fn drain(&self, expected: usize) {
        self.f.pump(expected);
    }
    fn list_calls(&self) -> usize {
        Wire::count(&self.wire.list_calls)
    }
    fn session_calls(&self) -> usize {
        Wire::count(&self.wire.session_calls)
    }
    fn page_calls(&self) -> usize {
        Wire::count(&self.wire.page_calls)
    }
    fn set_list(&self, status: i32, body: &str, retry: Option<&str>) {
        let mut c = self.wire.cfg();
        c.list_status = status;
        c.list_body = body.to_string();
        c.retry_header = retry.map(str::to_string);
    }
    fn set_body(&self, body: &str) {
        self.wire.cfg().list_body = body.to_string();
    }
    fn set_page(&self, body: &str) {
        self.wire.cfg().page_body = Some(body.to_string());
    }
    fn page_url(&self) -> String {
        self.wire.cfg().page_url.clone()
    }
    /// A board on the pane's root.
    fn board(&self) -> ScreenRef {
        self.root(crate::screens::pulls::new(&project()))
    }
    fn root(&self, s: ScreenRef) -> ScreenRef {
        self.pane.set_root(Some(s.clone()));
        s
    }
    fn saved(&self, key: &str) -> Option<Json> {
        self.cache.value(key)
    }
    fn hold(&self) {
        self.wire.hold.reset();
        self.wire.entered.reset();
        self.wire.hold_on.store(true, Ordering::SeqCst);
    }
    fn unhold(&self) {
        self.wire.hold_on.store(false, Ordering::SeqCst);
        self.wire.hold.set();
    }
}

impl Drop for Suite {
    fn drop(&mut self) {
        self.wire.hold.set();
        self.wire.page_hold.set();
        self.pane.set_root(None);
        self.cache.remove_all();
        let _ = std::fs::remove_dir(&self.dir);
    }
}

fn project() -> Project {
    Project { repo: "o/r".into(), label: Some("Test".into()), ..Default::default() }
}

fn other_project() -> Project {
    Project { repo: "o/other".into(), ..project() }
}

fn refresh(s: &ScreenRef) {
    s.with(|s, cx| s.refresh(cx)).expect("the screen is not busy");
}
fn timer(s: &ScreenRef, id: usize) {
    s.with(|s, cx| s.timer(cx, id)).expect("the screen is not busy");
}
fn visible(s: &ScreenRef, shown: bool) {
    s.with(|s, cx| s.visible(cx, shown)).expect("the screen is not busy");
}
fn activated(s: &ScreenRef, active: bool) {
    s.with(|s, cx| s.activated(cx, active)).expect("the screen is not busy");
}
fn act(s: &ScreenRef, action: i32, arg: isize) {
    s.with(|s, cx| s.action(cx, action, arg, POINT::default())).expect("the screen is not busy");
}
fn header(s: &ScreenRef) -> HeaderInfo {
    s.with(|s, cx| {
        let mut h = HeaderInfo::default();
        s.header(cx, &mut h);
        h
    })
    .expect("the screen is not busy")
}
fn layout_contains(s: &ScreenRef, text: &str) -> bool {
    draw(s).items.iter().any(|i| i.text.as_deref().is_some_and(|t| t.contains(text)))
}
fn layout_count(s: &ScreenRef, text: &str) -> usize {
    draw(s).items.iter().filter(|i| i.text.as_deref().is_some_and(|t| t.contains(text))).count()
}
fn layout_wide(s: &ScreenRef) -> Doc {
    let mut doc = Doc::new();
    doc.begin(1000);
    s.with(|s, cx| s.layout(cx, &mut doc)).expect("the screen is not busy");
    doc.end();
    doc
}
fn layout_has_action(s: &ScreenRef, action: i32) -> bool {
    layout_wide(s).items.iter().any(|i| i.action == action)
}
#[track_caller]
fn click_header(s: &ScreenRef, label: &str) {
    let h = header(s);
    let b = h.buttons.iter().find(|b| b.label == label).unwrap_or_else(|| panic!("no header button {label:?}"));
    assert!(b.enabled, "{label:?} is enabled");
    act(s, b.action, 0);
}
#[track_caller]
fn clear_filters(s: &ScreenRef) {
    let doc = draw(s);
    let it = doc.items.iter().find(|i| i.text.as_deref() == Some("Clear filters")).expect("Clear filters is laid out");
    let (action, arg) = (it.action, it.arg);
    act(s, action, arg);
}
fn with_board<R>(s: &ScreenRef, f: impl FnOnce(&mut PullsScreen) -> R) -> R {
    s.with_as(|s: &mut PullsScreen, _| f(s)).expect("a board that is not busy")
}
fn issue_label_filter(s: &ScreenRef, label: &str) {
    with_board(s, |b| board_filter_set(&mut b.issue_filter, FilterKind::Label, label));
}
fn kill_timer(pane: &Pane, id: usize) -> bool {
    // SAFETY: a timer on the test pane's own window.
    unsafe { KillTimer(Some(pane.hwnd()), id) }.is_ok()
}
/// The window timer of the board's or issue page's base poll (C's TIMER_POLL on the pane).
fn poll_timer(s: &ScreenRef) -> usize {
    s.with_as(|b: &mut PullsScreen, _| b.poller.window_timer)
        .or_else(|| s.with_as(|i: &mut IssueScreen, _| i.poller.window_timer))
        .expect("a board or issue page that is not busy")
}
fn saved_bool(saved: &Option<Json>, kind: &str, name: &str) -> bool {
    saved.as_ref().is_some_and(|j| j.get(kind).get(name).bool_is(true))
}
fn issue_screen() -> ScreenRef {
    let issue = IssueSummary { number: 101, title: "Outside page".into(), ..Default::default() };
    issue_detail_new(&project(), &issue)
}

#[track_caller]
fn click_issue_control(s: &ScreenRef, action: i32, number: i32) {
    let doc = draw(s);
    let listed = with_board(s, |b| listed_issues(b));
    let mut clicked = false;
    for it in &doc.items {
        if it.action != action || (action == ACT_FOLD_ISSUE && it.arg != number as isize) {
            continue;
        }
        if action == ACT_OPEN_ISSUE && listed.get(it.arg as usize).is_none_or(|i| i.number != number) {
            continue;
        }
        // Hit-test the actual control, including the overlapping issue row.
        let hit = doc.hit((it.rc.left + it.rc.right) / 2, (it.rc.top + it.rc.bottom) / 2).expect("something is under the control");
        let item = &doc.items[hit];
        assert_eq!(item.action, action);
        if action == ACT_OPEN_ISSUE {
            assert_eq!(listed[item.arg as usize].number, number);
        }
        let (a, g) = (item.action, item.arg);
        act(s, a, g);
        clicked = true;
        break;
    }
    assert!(clicked, "the control for #{number} was laid out");
}

/// A pane in a window of its own, so what the board opens is pushed there (C `detached_open`).
fn detached_pane(suite: &Suite) -> Pane {
    let _ = suite;
    detached::open(crate::screens::pulls::new(&project()), None, false).expect("a detached window opens")
}

fn close_detached(pane: &Pane) {
    pane.set_root(None);
    // SAFETY: the detached window this test opened.
    unsafe {
        let _ = DestroyWindow(GetAncestor(pane.hwnd(), GA_ROOT));
    }
}

/// The suite with its pane replaced by a detached one for the test's length.
struct DetachedSuite {
    suite: Suite,
}
impl std::ops::Deref for DetachedSuite {
    type Target = Suite;
    fn deref(&self) -> &Suite {
        &self.suite
    }
}
impl DetachedSuite {
    fn new() -> DetachedSuite {
        let mut suite = Suite::new();
        let pane = detached_pane(&suite);
        let original = std::mem::replace(&mut suite.pane, pane);
        // The fixture keeps the original pane and destroys it.
        drop(original);
        suite.reset();
        DetachedSuite { suite }
    }
}
impl Drop for DetachedSuite {
    fn drop(&mut self) {
        close_detached(&self.suite.pane);
    }
}

// MARK: - Header tooltips

struct TooltipScreen;
impl Screen for TooltipScreen {
    fn layout(&mut self, _cx: &Cx, d: &mut Doc) {
        let i = d.button(0, 160, "Document control", ButtonStyle::Bordered, ACTION_TIP, 0, true);
        if let Some(it) = d.item_mut(i) {
            it.tip = Some("Document description".into());
        }
    }
    fn header(&mut self, _cx: &Cx, h: &mut HeaderInfo) {
        h.title = "Tooltip test".into();
        let b = |glyph: char, tip: Option<&str>| HeaderButton { glyph, enabled: true, tip: tip.map(str::to_string), ..Default::default() };
        h.buttons = vec![
            b('\u{E77B}', Some("Filter by author")),
            b('\u{E71C}', Some("Hide or show stacked pull requests after position 1; keep standalone pull requests visible")),
            b('\u{E72C}', None),
        ];
    }
}

mod tooltips {
    use super::*;
    use windows::Win32::Foundation::{TRUE, WPARAM as W};
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::Controls::{TOOLTIPS_CLASSW, TTM_GETTEXTW, TTM_GETTOOLINFOW, TTTOOLINFOW, WM_MOUSELEAVE};
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumThreadWindows, GetClassNameW, GetParent, IsWindowVisible, SWP_NOACTIVATE, SWP_NOZORDER, SW_HIDE, SW_SHOWNA, SendMessageW,
        SetWindowPos, ShowWindow, WM_MOUSEMOVE,
    };
    use windows::Win32::Graphics::Gdi::{RDW_INVALIDATE, RDW_UPDATENOW, RedrawWindow};
    use windows::core::BOOL;

    fn info(pane: HWND) -> TTTOOLINFOW {
        // TTTOOLINFOW_V2_SIZE, as the pane registers its tool.
        TTTOOLINFOW { cbSize: std::mem::offset_of!(TTTOOLINFOW, lpReserved) as u32, hwnd: pane, uId: 1, ..Default::default() }
    }

    struct Find {
        pane: HWND,
        tip: HWND,
    }

    unsafe extern "system" fn find_tooltip(hwnd: HWND, lp: LPARAM) -> BOOL {
        // SAFETY: lp is the `Find` the enumerating call keeps alive.
        let find = unsafe { &mut *(lp.0 as *mut Find) };
        let mut cls = [0u16; 64];
        // SAFETY: the buffer is valid for its length.
        let n = unsafe { GetClassNameW(hwnd, &mut cls) }.max(0) as usize;
        // SAFETY: TOOLTIPS_CLASSW is a static wide string.
        let want = unsafe { TOOLTIPS_CLASSW.as_wide() };
        let mut ti = info(find.pane);
        // SAFETY: ti lives for the call.
        if &cls[..n] == want && unsafe { SendMessageW(hwnd, TTM_GETTOOLINFOW, Some(W(0)), Some(LPARAM(&mut ti as *mut _ as isize))) }.0 != 0 {
            find.tip = hwnd;
        }
        TRUE
    }

    #[track_caller]
    fn check_tooltip(pane: HWND, tip: HWND, expected: &str) {
        // SAFETY: plain queries and a message whose buffer outlives it.
        unsafe {
            assert!(IsWindowVisible(tip).as_bool(), "the tooltip shows {expected:?}");
            let mut text = [0u16; 512];
            let mut ti = info(pane);
            ti.lpszText = windows::core::PWSTR(text.as_mut_ptr());
            SendMessageW(tip, TTM_GETTEXTW, Some(W(512)), Some(LPARAM(&mut ti as *mut _ as isize)));
            let n = text.iter().position(|&c| c == 0).unwrap_or(text.len());
            assert_eq!(String::from_utf16_lossy(&text[..n]), expected);
        }
    }

    fn mouse(hwnd: HWND, x: i32, y: i32) {
        let lp = ((y as u32 & 0xFFFF) << 16) | (x as u32 & 0xFFFF);
        // SAFETY: a mouse message to our own pane window.
        unsafe {
            SendMessageW(hwnd, WM_MOUSEMOVE, Some(W(0)), Some(LPARAM(lp as isize)));
        }
    }

    #[test]
    fn header_tooltips_preserve_document_hover_and_hide_on_leave() {
        let suite = Suite::new();
        let s = ScreenRef::new(None, TooltipScreen);
        let pane = &suite.pane;
        pane.set_root(Some(s.clone()));
        let hwnd = pane.hwnd();
        // SAFETY: windows of this test's fixture.
        unsafe {
            let parent = GetParent(hwnd).expect("the pane has a parent");
            let _ = SetWindowPos(parent, None, 0, 0, px(400), px(300), SWP_NOZORDER | SWP_NOACTIVATE);
            let bounds = RECT { left: 0, top: 0, right: px(360), bottom: px(240) };
            pane.set_bounds(&bounds);
            let _ = ShowWindow(parent, SW_SHOWNA);
            pane.show(true);
            let _ = RedrawWindow(Some(hwnd), None, None, RDW_INVALIDATE | RDW_UPDATENOW);
            let content = pane.content_rect();
            let (y, right) = (content.top / 2, bounds.right - px(18) - px(16));
            mouse(hwnd, right - px(80), y);
            let mut find = Find { pane: hwnd, tip: HWND::default() };
            let _ = EnumThreadWindows(GetCurrentThreadId(), Some(find_tooltip), LPARAM(&mut find as *mut _ as isize));
            let tip = find.tip;
            assert!(!tip.is_invalid(), "the pane has a tooltip window");
            check_tooltip(hwnd, tip, "Filter by author");
            mouse(hwnd, right - px(40), y);
            check_tooltip(hwnd, tip, "Hide or show stacked pull requests after position 1; keep standalone pull requests visible");
            let item = pane.with_doc(|d| d.items.first().map(|i| i.rc)).expect("the document has its control");
            let padding = (bounds.right - pane.content_width()) / 2;
            mouse(hwnd, padding + (item.left + item.right) / 2, content.top + (item.top + item.bottom) / 2);
            check_tooltip(hwnd, tip, "Document description");
            mouse(hwnd, right - px(80), y);
            check_tooltip(hwnd, tip, "Filter by author");
            mouse(hwnd, right, y);
            assert!(!IsWindowVisible(tip).as_bool());
            mouse(hwnd, right - px(40), y);
            check_tooltip(hwnd, tip, "Hide or show stacked pull requests after position 1; keep standalone pull requests visible");
            SendMessageW(hwnd, WM_MOUSELEAVE, Some(W(0)), Some(LPARAM(0)));
            assert!(!IsWindowVisible(tip).as_bool());
            pane.set_root(None);
            let _ = ShowWindow(parent, SW_HIDE);
        }
    }
}

// MARK: - Filters

#[test]
fn pulls_stack_filter_saves_restores_and_clears() {
    let t = Suite::new();
    t.set_body(concat!(
        r#"{"pulls":["#,
        r#"{"number":1,"title":"Standalone"},"#,
        r#"{"number":2,"title":"Next in stack","stack":{"position":1,"total":3}},"#,
        r#"{"number":3,"title":"Later in stack","stack":{"position":2,"total":3}},"#,
        r#"{"number":4,"title":"Partial later","stack":{"position":3,"total":3,"partial":true}},"#,
        r#"{"number":5,"title":"Unknown stack","stack":{"total":3}}],"issues":[]}"#
    ));
    let s = t.board();
    refresh(&s);
    t.drain(2);
    let h = header(&s);
    // A project's header has no microphone button.
    assert!(h.buttons.iter().all(|b| b.glyph != '\u{E720}'));
    let selectors = ["All authors \u{25BE}", "All reviewers \u{25BE}", "All labels \u{25BE}"];
    let tips = ["Filter by author", "Filter by reviewer", "Filter by label"];
    let mut glyphs = ['\0'; 3];
    for i in 0..3 {
        for b in h.buttons.iter().filter(|b| b.label == selectors[i]) {
            glyphs[i] = b.glyph;
            assert_eq!(b.tip.as_deref(), Some(tips[i]));
        }
        assert_ne!(glyphs[i], '\0');
    }
    assert!(glyphs[0] != glyphs[1] && glyphs[0] != glyphs[2] && glyphs[1] != glyphs[2]);
    assert!(layout_contains(&s, "Later in stack"));
    click_header(&s, "Hide later stacked PRs");
    assert!(layout_contains(&s, "Standalone"));
    assert!(layout_contains(&s, "Next in stack"));
    assert!(layout_contains(&s, "Unknown stack"));
    assert!(layout_contains(&s, "Showing 3 of 5"));
    assert!(!layout_contains(&s, "Later in stack"));
    assert!(!layout_contains(&s, "Partial later"));
    assert!(saved_bool(&t.saved("pulls-filters:o/r"), "pulls", "hideLaterStacked"));
    let s = t.board();
    refresh(&s);
    t.drain(2);
    assert!(!layout_contains(&s, "Later in stack"));
    assert!(layout_contains(&s, "Showing 3 of 5"));
    click_header(&s, "Show later stacked PRs");
    assert!(layout_contains(&s, "Later in stack"));
    assert!(layout_contains(&s, "Partial later"));
    click_header(&s, "Hide later stacked PRs");
    clear_filters(&s);
    assert!(layout_contains(&s, "Later in stack"));
    let s = t.board();
    refresh(&s);
    t.drain(2);
    assert!(layout_contains(&s, "Later in stack"));
}

#[test]
fn pulls_failing_checks_filter_persists_per_repository_and_clears() {
    let t = Suite::new();
    t.set_body(concat!(
        r#"{"pulls":[{"number":1,"title":"Failed PR","checks":"failure"},"#,
        r#"{"number":2,"title":"Error PR","checks":"error"},"#,
        r#"{"number":3,"title":"Pending PR","checks":"pending"},"#,
        r#"{"number":4,"title":"Passing PR","checks":"success"},"#,
        r#"{"number":5,"title":"No checks PR"},"#,
        r#"{"number":6,"title":"Later PR","stack":{"position":2,"total":2}}],"#,
        r#""issues":[{"number":10,"title":"Visible issue"}]}"#
    ));
    let s = t.board();
    refresh(&s);
    t.drain(2);
    assert!(layout_contains(&s, "Failed PR"));
    click_header(&s, "Hide failing checks");
    assert!(!layout_contains(&s, "Failed PR"));
    assert!(!layout_contains(&s, "Error PR"));
    assert!(layout_contains(&s, "Pending PR"));
    assert!(layout_contains(&s, "Passing PR"));
    assert!(layout_contains(&s, "No checks PR"));
    assert!(layout_contains(&s, "Showing 4 of 6"));
    click_header(&s, "Hide later stacked PRs");
    assert!(!layout_contains(&s, "Later PR"));
    assert!(layout_contains(&s, "Showing 3 of 6"));
    assert!(saved_bool(&t.saved("pulls-filters:o/r"), "pulls", "hideFailingChecks"));
    let s = t.board();
    refresh(&s);
    t.drain(2);
    assert!(!layout_contains(&s, "Failed PR"));
    assert!(!layout_contains(&s, "Later PR"));
    let h = header(&s);
    assert!(h.buttons.len() <= crate::screens::HEADER_BUTTONS);
    for b in h.buttons.iter().filter(|b| b.label == "Show failing checks") {
        assert_ne!(b.glyph, '\0');
        assert!(b.tip.is_some());
    }
    // Another repository starts without this repository's saved picks.
    let other = t.root(crate::screens::pulls::new(&other_project()));
    refresh(&other);
    t.drain(2);
    assert!(layout_contains(&other, "Failed PR"));
    let s = t.board();
    refresh(&s);
    t.drain(2);
    clear_filters(&s);
    assert!(layout_contains(&s, "Failed PR"));
    assert!(layout_contains(&s, "Later PR"));
    let s = t.board();
    refresh(&s);
    t.drain(2);
    assert!(layout_contains(&s, "Failed PR"));
    click_header(&s, "Hide failing checks");
    click_header(&s, "Show failing checks");
    assert!(layout_contains(&s, "Error PR"));
}

/// Types `text` into the board's search box, which notifies the pane it is in.
#[track_caller]
fn search(t: &Suite, text: &str) {
    let text = utf8_to_wide(text);
    // SAFETY: the pane's own child edit; the text outlives the call.
    unsafe { SetDlgItemTextW(t.pane.hwnd(), ID_PULL_SEARCH, PCWSTR(text.as_ptr())) }.expect("the search edit exists");
}

fn search_edit(t: &Suite) -> HWND {
    // SAFETY: a plain query of the pane's own child.
    unsafe { GetDlgItem(Some(t.pane.hwnd()), ID_PULL_SEARCH) }.expect("the search edit exists")
}

#[test]
fn pulls_search_narrows_the_rows_beside_the_filters() {
    let t = Suite::new();
    t.set_body(concat!(
        r#"{"pulls":[{"number":1,"title":"Guest checkout","author":"ana","branch":"feat/guest"},"#,
        r#"{"number":2,"title":"Cart totals","author":"luis","checks":"failure"},"#,
        r#"{"number":3,"title":"Checkout copy","author":"luis"}],"#,
        r#""issues":[{"number":10,"title":"Visible issue"}]}"#
    ));
    let s = t.board();
    refresh(&s);
    t.drain(2);
    assert!(layout_has_action(&s, ACT_FOCUS_SEARCH));
    assert!(!layout_has_action(&s, ACT_CLEAR_SEARCH));
    search(&t, " CHECKOUT ");
    assert!(layout_contains(&s, "Guest checkout"));
    assert!(layout_contains(&s, "Checkout copy"));
    assert!(!layout_contains(&s, "Cart totals"));
    assert!(layout_contains(&s, "Pull requests (2)"));
    assert!(layout_contains(&s, "Showing 2 of 3"));
    // No filter is on, so there is none to clear.
    assert!(!layout_contains(&s, "Clear filters"));
    search(&t, "luis checkout");
    assert!(layout_contains(&s, "Showing 1 of 3"));
    search(&t, "nothing like it");
    assert!(layout_contains(&s, "No pull requests match your search."));

    // A filter hides a match: the list says so, and clearing the filters keeps the search.
    search(&t, "cart");
    click_header(&s, "Hide failing checks");
    assert!(layout_contains(&s, "No pull requests match your search and the filters."));
    clear_filters(&s);
    assert!(layout_contains(&s, "Cart totals"));
    assert!(layout_contains(&s, "Showing 1 of 3"));

    // The box and what it holds are the Pull requests tab's alone.
    act(&s, ACT_TAB, TAB_ISSUES as isize);
    assert!(layout_contains(&s, "Visible issue"));
    assert!(!layout_has_action(&s, ACT_FOCUS_SEARCH));
    act(&s, ACT_TAB, TAB_PULLS as isize);
    assert!(!layout_contains(&s, "Guest checkout"));
    // A reread of the list keeps it.
    refresh(&s);
    t.drain(2);
    assert!(layout_contains(&s, "Showing 1 of 3"));

    act(&s, ACT_CLEAR_SEARCH, 0);
    assert!(layout_contains(&s, "Guest checkout"));
    assert!(!layout_contains(&s, "Showing"));
    // SAFETY: a plain query of the pane's own child.
    assert_eq!(unsafe { GetWindowTextLengthW(search_edit(&t)) }, 0);
}

#[test]
fn pulls_search_f5_refreshes_the_board_and_keeps_the_text() {
    let t = Suite::new();
    t.set_body(r#"{"pulls":[{"number":1,"title":"Cart totals"}],"issues":[]}"#);
    let s = t.board();
    refresh(&s);
    t.drain(2);
    draw(&s);
    search(&t, " cart ");
    let edit = search_edit(&t);
    let reads = t.list_calls();
    // SAFETY: a key to the board's own edit.
    unsafe { SendMessageW(edit, WM_KEYDOWN, Some(WPARAM(VK_F5.0 as usize)), Some(LPARAM(0))) };
    t.drain(2);
    assert_eq!(t.list_calls(), reads + 1);
    assert_eq!(control_text(Some(edit)), " cart ");
}

#[test]
fn pulls_search_clears_on_escape_and_goes_with_its_board() {
    let t = Suite::new();
    t.set_body(r#"{"pulls":[{"number":1,"title":"Guest checkout"},{"number":2,"title":"Cart totals"}],"issues":[]}"#);
    let s = t.board();
    refresh(&s);
    t.drain(2);
    draw(&s);
    search(&t, "cart");
    assert!(!layout_contains(&s, "Guest checkout"));
    let edit = search_edit(&t);
    // SAFETY: a key to the board's own edit.
    unsafe { SendMessageW(edit, WM_KEYDOWN, Some(WPARAM(VK_ESCAPE.0 as usize)), Some(LPARAM(0))) };
    assert!(layout_contains(&s, "Guest checkout"));
    t.pane.set_root(None);
    // SAFETY: a plain query.
    assert!(!unsafe { IsWindow(Some(edit)) }.as_bool(), "the edit goes with its board");
}

#[test]
fn review_list_loads_quality_for_its_project_when_supported() {
    let mut f = ScreenFixture::new(vec![route("GET", "/review-quality")]);
    f.set_permission("read");
    f.wrap_transport(|_, req| {
        assert_eq!(req.method, "GET");
        assert_eq!(req.url, "https://example.com/api/v1/review-quality?repo=o%2Fr");
        let body = br#"{"quality":{
            "since":"2026-11-10T10:00:00Z","until":"2026-12-10T10:00:00Z","reviews":{"total":18},
            "rounds":{"perPull":{"3":4}},"dispositions":{"byVerdict":{"fix":6}},
            "repeats":{"byReconciliation":{"suppressed":3}},
            "cost":{"usd":12.34,"estimated":true},
            "waiting":{"verdicts":{"medianMs":90000},"approvals":{"medianMs":120000},"now":{"forApproval":{"count":2}}}
        }}"#;
        Ok(TransportResponse { status: 200, content_type: Some("application/json".into()), body: body.to_vec(), ..Default::default() })
    });
    let s = crate::screens::pulls::new(&project());
    f.mount(&s);
    assert!(!layout_contains(&s, "Review quality"));
    act(&s, ACT_TAB, TAB_REVIEW as isize);
    f.pump(1);
    for value in [
        "18 reviews", "6 fix", "3: 4", "3 suppressed", "$12.34", "partly estimated", "1m 30s", "2m 0s", "2 awaiting approval",
    ] {
        assert!(layout_contains(&s, value), "{value}");
    }
    with_store(|st| st.routes.clear());
    assert!(!layout_contains(&s, "Review quality"));
    assert!(!layout_contains(&s, "$12.34"));
    assert!(layout_contains(&s, "Review List"));
    s.destroy();
}

#[test]
fn feedback_waiting_for_an_answer_opens_its_conversation() {
    let t = DetachedSuite::new();
    let s = t.board();
    with_board(&s, |b| {
        b.pulls = pull_summaries_parse(&Json::parse_str(r#"[{"number":12,"title":"Fixture","branch":"topic"}]"#).unwrap());
        let runs = r#"[{"id":"other","status":"idle","awaitingAnswer":true,"activity":"implement-feedback","startedOnPr":11},
            {"id":"asking","status":"idle","awaitingAnswer":true,"activity":"implement-feedback","startedOnPr":12}]"#;
        b.runs = sessions_parse(&Json::parse_str(runs).unwrap()).unwrap();
    });
    act(&s, ACT_OPEN_FEEDBACK, 0);
    assert_eq!(t.pane.top().and_then(|s| s.id().map(str::to_string)).as_deref(), Some("conversation:asking"));
}

// MARK: - Issues

#[test]
fn issue_folding_controls_and_board_lifetime() {
    let t = DetachedSuite::new();
    t.set_body(concat!(
        r#"{"pulls":[],"issues":[{"number":1,"title":"Epic root","subIssues":{"total":3}},"#,
        r#"{"number":2,"title":"Nested epic","parent":{"number":1}},"#,
        r#"{"number":3,"title":"Grandchild","labels":["match"],"parent":{"number":2}},"#,
        r#"{"number":4,"title":"Standalone","subIssues":{"total":8}}]}"#
    ));
    let s = t.board();
    refresh(&s);
    t.drain(2);
    act(&s, ACT_TAB, TAB_ISSUES as isize);
    assert!(layout_contains(&s, "Grandchild"));
    click_issue_control(&s, ACT_FOLD_ISSUE, 2);
    assert_eq!(t.pane.depth(), 1);
    assert!(!layout_contains(&s, "Grandchild"));
    assert!(layout_contains(&s, "Nested epic"));
    click_issue_control(&s, ACT_FOLD_ISSUE, 1);
    assert!(!layout_contains(&s, "Nested epic"));
    assert!(layout_contains(&s, "Standalone"));
    act(&s, ACT_TAB, TAB_PULLS as isize);
    act(&s, ACT_TAB, TAB_ISSUES as isize);
    // A refresh reorders the source rows; folds follow issue identity, not their former indices.
    t.set_body(concat!(
        r#"{"pulls":[],"issues":[{"number":4,"title":"Standalone","subIssues":{"total":8}},"#,
        r#"{"number":3,"title":"Grandchild","labels":["match"],"parent":{"number":2}},"#,
        r#"{"number":2,"title":"Nested epic","parent":{"number":1}},"#,
        r#"{"number":1,"title":"Epic root","subIssues":{"total":3}}]}"#
    ));
    refresh(&s);
    t.drain(2);
    assert!(!layout_contains(&s, "Nested epic"));
    click_issue_control(&s, ACT_FOLD_ISSUE, 1);
    assert!(layout_contains(&s, "Nested epic"));
    assert!(!layout_contains(&s, "Grandchild"));
    click_issue_control(&s, ACT_FOLD_ISSUE, 2);
    assert!(layout_contains(&s, "Grandchild"));
    for it in draw(&s).items.iter().filter(|i| i.action == ACT_FOLD_ISSUE) {
        assert_ne!(it.arg, 4);
    }
    click_issue_control(&s, ACT_OPEN_ISSUE, 1);
    assert_eq!(t.pane.depth(), 2);
    assert_eq!(t.pane.top().and_then(|s| s.id().map(str::to_string)).as_deref(), Some("issue:o/r#1"));
    t.pane.pop();
    click_issue_control(&s, ACT_FOLD_ISSUE, 1);
    let other = crate::screens::pulls::new(&other_project());
    t.pane.push(other.clone());
    refresh(&other);
    t.drain(2);
    act(&other, ACT_TAB, TAB_ISSUES as isize);
    assert!(layout_contains(&other, "Grandchild"));
    t.pane.pop();
    assert!(!layout_contains(&s, "Nested epic"));
    // Filtering away a folded ancestor keeps the matching child as a root.
    issue_label_filter(&s, "match");
    assert!(!layout_contains(&s, "Epic root"));
    assert!(layout_contains(&s, "Grandchild"));
    issue_label_filter(&s, "");
    assert!(!layout_contains(&s, "Nested epic"));
}

#[test]
fn issues_partial_errors_retain_server_diagnostics() {
    let t = Suite::new();
    for message in ["no GitHub token for o/r", "GitHub account registry is unavailable; initialize it before use"] {
        t.reset();
        let mut body = Json::object();
        body.set_str("issuesError", Some(message));
        t.set_body(&body.serialize(false));
        let s = t.board();
        act(&s, ACT_TAB, TAB_ISSUES as isize);
        refresh(&s);
        t.drain(2);
        assert!(layout_contains(&s, message));
        t.pane.set_root(None);
    }
}

const CUT_BOARD: &str = concat!(
    r#"{"pulls":[],"issuesTruncated":true,"issues":[{"number":5,"title":"Board five","labels":["bug"]},"#,
    r#"{"number":4,"title":"Board four"}]}"#
);
const CUT_NOTE: &str = "This repository has more open issues";
const STALE_PAGE: &str = r#"{"issues":[{"number":3,"title":"Stale three"}],"nextOffset":40}"#;

#[test]
fn pulls_issue_pages_load_filter_retry_close_and_reset_past_a_cut_board() {
    let t = DetachedSuite::new();
    set_routes(5);
    t.set_body(CUT_BOARD);
    let s = t.board();
    refresh(&s);
    t.drain(2);
    act(&s, ACT_TAB, TAB_ISSUES as isize);
    assert!(layout_contains(&s, "Board five"));
    assert!(layout_contains(&s, "Load more"));
    assert!(!layout_contains(&s, CUT_NOTE));
    // The first page reaches back over the board's rows; one it lists too is shown once.
    t.set_page(concat!(
        r#"{"issues":[{"number":4,"title":"Board four"},{"number":3,"title":"Paged three","labels":["bug"]},"#,
        r#"{"number":2,"title":"Paged two"}],"nextOffset":40}"#
    ));
    act(&s, ACT_MORE_ISSUES, 0);
    assert!(layout_contains(&s, "Loading\u{2026}"));
    act(&s, ACT_MORE_ISSUES, 0); // one page at a time
    t.drain(1);
    assert_eq!(t.page_calls(), 1);
    let url = t.page_url();
    assert!(url.contains("offset=0") && url.contains("limit=50") && url.contains("repo=o"), "{url}");
    assert!(layout_contains(&s, "Paged three"));
    assert!(layout_contains(&s, "Paged two"));
    assert_eq!(layout_count(&s, "Board four"), 1);
    // The board's filters keep and count the loaded rows too.
    issue_label_filter(&s, "bug");
    assert!(layout_contains(&s, "Showing 2 of 4"));
    assert!(layout_contains(&s, "Paged three"));
    assert!(!layout_contains(&s, "Paged two"));
    issue_label_filter(&s, "");
    // A failed page shows why, and Retry reads the same page again.
    t.wire.cfg().page_fail = true;
    act(&s, ACT_MORE_ISSUES, 0);
    t.drain(1);
    assert!(t.page_url().contains("offset=30"));
    assert!(layout_contains(&s, "Connection failed"));
    assert!(layout_contains(&s, "Retry"));
    assert!(layout_contains(&s, "Paged two"));
    {
        let mut c = t.wire.cfg();
        c.page_fail = false;
        c.page_url.clear();
    }
    t.set_page(r#"{"issues":[{"number":1,"title":"Paged one"}],"nextOffset":null}"#);
    act(&s, ACT_MORE_ISSUES, 0);
    t.drain(1);
    assert_eq!(t.page_calls(), 3);
    assert!(t.page_url().contains("offset=30"));
    assert!(!layout_contains(&s, "Connection failed"));
    assert!(layout_contains(&s, "Paged one"));
    // The last page read issues the board lacks: nothing is cut and nothing more is offered.
    assert!(!layout_contains(&s, "Load more"));
    assert!(!layout_contains(&s, "Retry"));
    assert!(!layout_contains(&s, CUT_NOTE));
    act(&s, ACT_MORE_ISSUES, 0);
    assert_eq!(t.page_calls(), 3);
    // An issue from a loaded page opens as itself, and one closed in the app leaves its board's pages.
    click_issue_control(&s, ACT_OPEN_ISSUE, 1);
    assert_eq!(t.pane.depth(), 2);
    assert_eq!(t.pane.top().and_then(|s| s.id().map(str::to_string)).as_deref(), Some("issue:o/r#1"));
    board_issue_closed(Some(&t.pane), "o/other", 3);
    assert!(layout_contains(&s, "Paged three"));
    board_issue_closed(Some(&t.pane), "o/r", 3);
    assert!(!layout_contains(&s, "Paged three"));
    t.pane.pop();
    // A refresh drops the pages, and Load more starts again after the board.
    refresh(&s);
    t.drain(2);
    assert!(!layout_contains(&s, "Paged one"));
    assert!(layout_contains(&s, "Load more"));
    assert!(layout_contains(&s, "Board five"));
}

fn more_issues_held(t: &Suite, s: &ScreenRef) {
    t.wire.page_hold.reset();
    t.wire.page_entered.reset();
    act(s, ACT_MORE_ISSUES, 0);
    assert!(t.wire.page_entered.wait(5000));
    assert!(with_board(s, |b| b.req_issue_pages.is_some()));
}

#[test]
fn pulls_refresh_cancels_a_pending_issue_page() {
    let t = Suite::new();
    set_routes(5);
    t.set_body(CUT_BOARD);
    let s = t.board();
    refresh(&s);
    t.drain(2);
    act(&s, ACT_TAB, TAB_ISSUES as isize);
    t.wire.page_hold_on.store(true, Ordering::SeqCst);
    t.set_page(STALE_PAGE);
    more_issues_held(&t, &s);
    // F5 gives the page up while its read is still out, and the board is read again.
    refresh(&s);
    assert!(with_board(&s, |b| b.req_issue_pages.is_none() && b.issue_pages.issues.is_empty()));
    t.drain(2);
    assert!(layout_has_action(&s, ACT_MORE_ISSUES));
    // A page asked for after the refresh is its own read: the old answer neither fills it nor ends it.
    t.set_page(r#"{"issues":[{"number":2,"title":"Fresh two"}],"nextOffset":null}"#);
    act(&s, ACT_MORE_ISSUES, 0);
    assert!(with_board(&s, |b| b.req_issue_pages.is_some()));
    t.wire.page_hold.set();
    t.drain(2);
    assert_eq!(t.page_calls(), 2);
    with_board(&s, |b| {
        assert!(b.req_issue_pages.is_none());
        assert_eq!(b.issue_pages.issues.len(), 1);
        assert_eq!(b.issue_pages.issues[0].number, 2);
        assert!(b.issue_pages.ended);
        assert!(b.issue_pages.error.is_none());
    });
    assert!(!layout_contains(&s, "Stale three"));
    assert_eq!(layout_count(&s, "Fresh two"), 1);
    assert!(!layout_has_action(&s, ACT_MORE_ISSUES));
    // F5 with nothing asked for since: the cancelled answer adds no row and leaves the pages ready to load.
    t.set_page(STALE_PAGE);
    refresh(&s);
    t.drain(2);
    more_issues_held(&t, &s);
    refresh(&s);
    t.wire.page_hold.set();
    t.drain(3);
    assert_eq!(t.page_calls(), 3);
    with_board(&s, |b| {
        assert!(b.req_issue_pages.is_none());
        assert!(b.issue_pages.issues.is_empty());
        assert!(!b.issue_pages.answered && !b.issue_pages.ended && b.issue_pages.error.is_none());
    });
    assert!(!layout_contains(&s, "Stale three"));
    assert!(layout_contains(&s, "Board five"));
    assert!(layout_has_action(&s, ACT_MORE_ISSUES));
    t.wire.page_hold_on.store(false, Ordering::SeqCst);
}

#[test]
fn pulls_teardown_discards_a_pending_issue_page() {
    let t = Suite::new();
    set_routes(5);
    t.set_body(CUT_BOARD);
    t.set_page(STALE_PAGE);
    let s = t.board();
    refresh(&s);
    t.drain(2);
    act(&s, ACT_TAB, TAB_ISSUES as isize);
    t.wire.page_hold_on.store(true, Ordering::SeqCst);
    more_issues_held(&t, &s);
    // Another board takes the pane while the page is out: the answer belongs to no screen.
    let s = t.board();
    refresh(&s);
    t.wire.page_hold.set();
    t.drain(3);
    assert_eq!(t.page_calls(), 1);
    act(&s, ACT_TAB, TAB_ISSUES as isize);
    with_board(&s, |b| {
        assert!(b.req_issue_pages.is_none());
        assert!(b.issue_pages.issues.is_empty());
        assert!(!b.issue_pages.answered);
    });
    assert!(!layout_contains(&s, "Stale three"));
    assert!(layout_has_action(&s, ACT_MORE_ISSUES));
    // The pane empties with a page out; the answer is dropped without a screen to reach.
    more_issues_held(&t, &s);
    t.pane.set_root(None);
    t.wire.page_hold.set();
    t.drain(1);
    assert_eq!(t.page_calls(), 2);
    t.wire.page_hold_on.store(false, Ordering::SeqCst);
}

#[test]
fn pulls_issue_pages_need_a_cut_board_and_the_route() {
    let t = Suite::new();
    t.set_body(CUT_BOARD);
    // A server without `issues` keeps the note that the list is cut.
    let s = t.board();
    refresh(&s);
    t.drain(2);
    act(&s, ACT_TAB, TAB_ISSUES as isize);
    assert!(layout_contains(&s, CUT_NOTE));
    assert!(!layout_contains(&s, "Load more"));
    act(&s, ACT_MORE_ISSUES, 0);
    assert_eq!(t.page_calls(), 0);
    // A whole board lists every open issue itself.
    set_routes(5);
    t.set_body(r#"{"pulls":[],"issues":[{"number":5,"title":"Board five"}],"issuesTruncated":false}"#);
    let s = t.board();
    refresh(&s);
    t.drain(2);
    act(&s, ACT_TAB, TAB_ISSUES as isize);
    assert!(layout_contains(&s, "Board five"));
    assert!(!layout_contains(&s, CUT_NOTE));
    assert!(!layout_contains(&s, "Load more"));
    act(&s, ACT_MORE_ISSUES, 0);
    assert_eq!(t.page_calls(), 0);
    // A page that ends without a row the board lacks leaves the list saying it is cut.
    t.set_body(CUT_BOARD);
    t.set_page(r#"{"issues":[{"number":4,"title":"Board four"}],"nextOffset":null}"#);
    let s = t.board();
    refresh(&s);
    t.drain(2);
    act(&s, ACT_TAB, TAB_ISSUES as isize);
    act(&s, ACT_MORE_ISSUES, 0);
    t.drain(1);
    assert_eq!(t.page_calls(), 1);
    assert!(layout_contains(&s, CUT_NOTE));
    assert!(!layout_contains(&s, "Load more"));
    assert_eq!(layout_count(&s, "Board four"), 1);
    // An answer that is not a page is an error Retry reads again.
    t.set_page(r#"{"issues":{}}"#);
    refresh(&s);
    t.drain(2);
    act(&s, ACT_MORE_ISSUES, 0);
    t.drain(1);
    assert_eq!(t.page_calls(), 2);
    assert!(layout_contains(&s, "Retry"));
}

// MARK: - Reading the board

#[test]
fn pulls_cached_freshness_cooldown_and_recovery_transitions() {
    let t = Suite::new();
    let s = t.board();
    refresh(&s);
    t.drain(2);
    let before = header(&s);
    let synced = board_date_parse("2026-10-07T12:00:00Z").expect("the date parses");
    assert!(before.subtitle.contains(&format_relative(synced)), "{}", before.subtitle);
    refresh(&s);
    t.drain(2);
    assert_eq!(header(&s).subtitle, before.subtitle);
    t.set_list(429, r#"{"error":"Allowance spent"}"#, Some("3600"));
    refresh(&s);
    t.drain(2);
    assert!(layout_contains(&s, "Keep this row"));
    assert!(layout_contains(&s, "rate limiting requests"));
    assert!(header(&s).subtitle.contains("retry after"));
    let sent = t.list_calls();
    refresh(&s);
    t.drain(1);
    visible(&s, false);
    visible(&s, true);
    timer(&s, 1);
    t.drain(1);
    activated(&s, true);
    timer(&s, 1);
    t.drain(1);
    assert_eq!(t.list_calls(), sent);
    assert_eq!(t.session_calls(), 6);
    // A newly opened board shares the deadline and restores both row and server freshness.
    let s = t.board();
    refresh(&s);
    t.drain(1);
    assert!(layout_contains(&s, "Keep this row"));
    assert_eq!(t.list_calls(), sent);
    assert!(header(&s).subtitle.contains(&format_relative(synced)));
    expire();
    t.set_list(200, r#"{"pulls":[{"number":2,"title":"Recovered"}],"syncedAt":"2026-10-07T13:00:00Z"}"#, None);
    refresh(&s);
    t.drain(2);
    assert_eq!(t.list_calls(), sent + 1);
    assert!(layout_contains(&s, "Recovered"));
    assert!(!layout_contains(&s, "rate limiting requests"));
}

#[test]
fn pulls_legacy_freshness_catalog_and_account_transitions() {
    let t = Suite::new();
    t.set_body(r#"{"pulls":[],"issues":[]}"#);
    let s = t.board();
    refresh(&s);
    t.drain(2);
    assert!(header(&s).subtitle.contains("synced"));
    let s = t.board();
    refresh(&s);
    t.drain(2);
    assert!(header(&s).subtitle.contains("synced"));
    let mut legacy = t.saved("pulls:o/r").expect("the board was saved");
    let received = crate::common::now_seconds() - 86400;
    legacy.set_num("_receivedAt", received as f64);
    t.cache.store(&legacy, "pulls:o/r");
    let e = ApiError::new(ApiErrorKind::Http, 503, Some("Unavailable"), 3600.0);
    pulls_note_failure("o/r", &e, crate::common::now_seconds());
    let s = t.board();
    refresh(&s);
    t.drain(1);
    let sent = t.list_calls();
    assert!(header(&s).subtitle.contains(&format_relative(received)));
    with_store(|st| st.device.id = "d2".into());
    refresh(&s);
    t.drain(2);
    assert_eq!(t.list_calls(), sent + 1);
    set_routes(0);
    refresh(&s);
    assert_eq!(t.list_calls(), sent + 1);
}

#[test]
fn pulls_older_fresh_argument_and_network_recovery() {
    let t = Suite::new();
    t.wire.cfg().reject_fresh = true;
    let s = t.board();
    refresh(&s);
    t.drain(3);
    assert_eq!(t.list_calls(), 2);
    assert!(layout_contains(&s, "Keep this row"));
    {
        let mut c = t.wire.cfg();
        c.reject_fresh = false;
        c.network_fail = true;
    }
    refresh(&s);
    t.drain(2);
    assert!(layout_contains(&s, "Keep this row"));
    assert!(layout_contains(&s, "Connection failed"));
    expire();
    t.wire.cfg().network_fail = false;
    refresh(&s);
    t.drain(2);
    assert!(!layout_contains(&s, "Connection failed"));
}

#[test]
fn pulls_http_failures_and_permission_gates() {
    let t = Suite::new();
    let s = t.board();
    refresh(&s);
    t.drain(2);
    for status in [403, 404, 409, 502, 503] {
        expire();
        let said = if status == 503 { "no GitHub token for o/r" } else { "Read refused" };
        t.set_list(status, &format!(r#"{{"error":"{said}"}}"#), None);
        refresh(&s);
        t.drain(2);
        assert!(layout_contains(&s, "Keep this row"));
        assert!(layout_contains(&s, said), "{status}");
    }
    let sent = t.list_calls();
    t.f.set_permission("unknown");
    refresh(&s);
    assert_eq!(t.list_calls(), sent);
    t.f.set_permission("read");
}

#[test]
fn pulls_hidden_and_replaced_client_stale_completions() {
    let t = Suite::new();
    let s = t.board();
    refresh(&s);
    t.drain(2);
    t.hold();
    t.set_body(r#"{"pulls":[{"number":3,"title":"Stale row"}]}"#);
    refresh(&s);
    assert!(t.wire.entered.wait(5000));
    refresh(&s); // An in-flight read is retained rather than replaced by F5.
    assert_eq!(t.list_calls(), 2);
    visible(&s, false);
    t.wire.hold.set();
    t.drain(2);
    assert!(layout_contains(&s, "Keep this row"));
    assert!(!layout_contains(&s, "Stale row"));
    t.wire.hold.reset();
    t.wire.entered.reset();
    visible(&s, true);
    refresh(&s);
    assert!(t.wire.entered.wait(5000));
    let address = ServerAddress::parse("https://other.example").expect("the address parses");
    let other = Arc::new(ApiClient::new(&address, FIXTURE_TOKEN).expect("the token is valid"));
    let w = t.wire.clone();
    other.set_transport(Arc::new(move |r: &TransportRequest<'_>| w.round_trip(r)));
    let previous = with_store(|st| st.client.replace(other));
    t.wire.hold.set();
    t.drain(2);
    assert!(!layout_contains(&s, "Stale row"));
    t.unhold();
    with_store(|st| st.client = previous);
}

#[test]
fn pulls_fresh_reconciliation_waits_for_in_flight_snapshot() {
    let t = Suite::new();
    let s = t.board();
    refresh(&s);
    t.drain(2);
    t.hold();
    t.set_body(r#"{"pulls":[{"number":3,"title":"Before mutation"}]}"#);
    timer(&s, 1);
    assert!(t.wire.entered.wait(5000));
    t.drain(1);
    // The merge completion and F5 both request pulls_load(true) while the poll is in flight.
    refresh(&s);
    t.drain(1);
    assert_eq!(t.list_calls(), 2);
    t.set_body(r#"{"pulls":[{"number":4,"title":"After mutation"}]}"#);
    t.wire.hold.set();
    t.drain(2);
    assert_eq!(t.list_calls(), 3);
    assert_eq!(Wire::count(&t.wire.fresh_calls), 2);
    assert!(layout_contains(&s, "After mutation"));
    assert!(!layout_contains(&s, "Before mutation"));
    let saved = t.saved("pulls:o/r").expect("the board was saved");
    assert_eq!(saved.get("pulls").at(0).get("title").str(), Some("After mutation"));
    t.unhold();
}

/// C `test_route_loss_rearms_board_and_issue_polling`, for one screen kind.
fn route_loss_rearms_polling(issue: bool) {
    let t = Suite::new();
    set_routes(3);
    let s = t.root(if issue { issue_screen() } else { crate::screens::pulls::new(&project()) });
    refresh(&s);
    t.drain(if issue { 3 } else { 2 });
    t.hold();
    t.set_body(r#"{"pulls":[{"number":3,"title":"Removed route payload"}]}"#);
    timer(&s, 1);
    assert!(t.wire.entered.wait(5000));
    t.drain(if issue { 2 } else { 1 });
    assert!(!kill_timer(&t.pane, poll_timer(&s)));
    // Catalog verification keeps sessions and issue details on the same client.
    with_store(|st| st.routes = routes(3).into_iter().skip(1).collect());
    t.wire.hold.set();
    t.drain(1);
    assert!(kill_timer(&t.pane, poll_timer(&s)));
    assert!(!layout_contains(&s, "Removed route payload"));
    let (sent, sessions) = (t.list_calls(), t.session_calls());
    timer(&s, 1);
    t.drain(if issue { 2 } else { 1 });
    assert_eq!(t.list_calls(), sent);
    assert_eq!(t.session_calls(), sessions + 1);
    t.unhold();
}

#[test]
fn pulls_route_loss_rearms_board_polling() {
    route_loss_rearms_polling(false);
}

#[test]
fn pulls_route_loss_rearms_issue_polling() {
    route_loss_rearms_polling(true);
}

/// Waits up to 5 s for the pane's TIMER_LIST_RETRY, without a base poll or manual refresh, and fires it.
fn wait_for_retry_timer(pane: &Pane, s: &ScreenRef) -> bool {
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(5) {
        let mut msg = MSG::default();
        // SAFETY: peeking this thread's timer messages for the test pane's window.
        while unsafe { PeekMessageW(&mut msg, Some(pane.hwnd()), WM_TIMER, WM_TIMER, PM_REMOVE) }.as_bool() {
            if msg.wParam == WPARAM(TIMER_LIST_RETRY) {
                timer(s, TIMER_LIST_RETRY);
                return true;
            }
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    false
}

/// C `test_list_deadline_retries_board_and_issue`, for one screen kind.
fn list_deadline_retries(issue: bool) {
    let t = Suite::new();
    set_routes(3);
    let s = t.root(if issue { issue_screen() } else { crate::screens::pulls::new(&project()) });
    t.set_list(503, r#"{"error":"Unavailable"}"#, None);
    refresh(&s);
    t.drain(if issue { 3 } else { 2 });
    assert!(header(&s).subtitle.contains("retry after"));
    let (sessions, details) = (t.session_calls(), Wire::count(&t.wire.detail_calls));
    t.set_list(200, KEEP_BODY, None);
    // Removing the base timer lets us detect if the list retry resets ancillary polling.
    assert!(kill_timer(&t.pane, poll_timer(&s)));
    // Observe the actual deadline timer, without a base poll or manual refresh.
    assert!(wait_for_retry_timer(&t.pane, &s));
    t.drain(1);
    assert_eq!(t.list_calls(), 2);
    assert_eq!(t.session_calls(), sessions);
    assert_eq!(Wire::count(&t.wire.detail_calls), details);
    assert!(!header(&s).subtitle.contains("retry after"));
    assert!(!kill_timer(&t.pane, poll_timer(&s)));
    assert!(!kill_timer(&t.pane, TIMER_LIST_RETRY));
    // A 60s Retry-After has its own timer and early delivery rechecks the gate.
    t.set_list(429, KEEP_BODY, Some("60"));
    refresh(&s);
    t.drain(if issue { 3 } else { 2 });
    assert!(kill_timer(&t.pane, TIMER_LIST_RETRY));
    timer(&s, TIMER_LIST_RETRY);
    assert_eq!(t.list_calls(), 3);
    assert!(kill_timer(&t.pane, TIMER_LIST_RETRY));
    visible(&s, false);
    timer(&s, TIMER_LIST_RETRY);
    assert_eq!(t.list_calls(), 3);
    assert!(!kill_timer(&t.pane, TIMER_LIST_RETRY));
    visible(&s, true);
    assert!(kill_timer(&t.pane, TIMER_LIST_RETRY));
    expire();
    t.set_list(200, KEEP_BODY, None);
    timer(&s, TIMER_LIST_RETRY);
    t.drain(1);
    assert_eq!(t.list_calls(), 4);
    t.pane.set_root(None);
    assert!(!kill_timer(&t.pane, TIMER_LIST_RETRY));
}

#[test]
fn pulls_board_retries_at_list_deadlines() {
    list_deadline_retries(false);
}

#[test]
fn pulls_issue_retries_at_list_deadlines() {
    list_deadline_retries(true);
}

// MARK: - The shared cooldown

fn saved_retry_deadline(t: &Suite, repo: &str) -> i64 {
    let key = with_store(|s| format!("pulls-retry:{}:{}:{repo}", s.server.as_deref().unwrap_or(""), s.device.id));
    t.saved(&key).and_then(|j| j.get("until").num()).expect("the deadline was saved") as i64
}

#[test]
fn pulls_persistent_failure_backoff_survives_expiry_and_resets() {
    let t = Suite::new();
    let delays = [2, 4, 8, 16, 32, 60, 60, 60];
    for status in [403, 404, 503, 0] {
        next_account();
        let kind = if status != 0 { ApiErrorKind::Http } else { ApiErrorKind::Network };
        let mut e = ApiError::new(kind, status, Some("Unavailable"), -1.0);
        // Expired deadlines exercise successive retries without a minute-long sleep.
        let now = crate::common::now_seconds() - 120;
        for delay in delays {
            pulls_note_failure("o/r", &e, now);
            assert_eq!(saved_retry_deadline(&t, "o/r"), now + delay);
            assert!(pulls_retry_deadline("o/r") <= crate::common::now_seconds());
            t.cache.remove_all();
        }
        pulls_note_failure("other/repo", &e, now);
        assert_eq!(saved_retry_deadline(&t, "other/repo"), now + 2);
        pulls_note_success("o/r");
        pulls_note_failure("o/r", &e, now);
        assert_eq!(saved_retry_deadline(&t, "o/r"), now + 2);
        e = ApiError::new(ApiErrorKind::Cancelled, 0, Some("Cancelled"), -1.0);
        pulls_note_failure("o/r", &e, now);
        e = ApiError::new(ApiErrorKind::Http, 503, Some("Unavailable"), -1.0);
        pulls_note_failure("o/r", &e, now);
        assert_eq!(saved_retry_deadline(&t, "o/r"), now + 4);
        // Explicit server cooldowns and the default 429 delay retain their existing semantics.
        e.retry_after = 120.0;
        pulls_note_failure("o/r", &e, now);
        assert_eq!(saved_retry_deadline(&t, "o/r"), now + 120);
        pulls_note_success("o/r");
        t.cache.remove_all();
        e.status = 429;
        e.retry_after = -1.0;
        pulls_note_failure("o/r", &e, now);
        assert_eq!(saved_retry_deadline(&t, "o/r"), now + 60);
    }
    next_account();
    let e = ApiError::new(ApiErrorKind::Http, 503, Some("Unavailable"), -1.0);
    let cache = with_store(|s| s.cache.take());
    let now = crate::common::now_seconds();
    pulls_note_failure("o/r", &e, now - 120);
    pulls_note_failure("o/r", &e, now);
    assert_eq!(pulls_retry_deadline("o/r"), now + 4);
    pulls_note_success("o/r");
    assert_eq!(pulls_retry_deadline("o/r"), now + 4);
    with_store(|s| s.cache = cache);
}

/// C `test_successful_list_completions_reset_shared_backoff`, for one screen kind (0 board, 1 issue, 2 pull request).
fn successful_completions_reset_backoff(kind: i32) {
    let t = Suite::new();
    set_routes(4);
    let e = ApiError::new(ApiErrorKind::Http, 503, Some("Unavailable"), -1.0);
    let old = crate::common::now_seconds() - 120;
    pulls_note_failure("o/r", &e, old);
    pulls_note_failure("o/r", &e, old);
    let s = t.root(match kind {
        0 => crate::screens::pulls::new(&project()),
        1 => issue_screen(),
        _ => pull_detail_new(&project(), 1, None, None),
    });
    refresh(&s);
    t.drain(if kind != 0 { 3 } else { 2 });
    t.set_list(503, r#"{"error":"GitHub account registry is unavailable; initialize it before use"}"#, None);
    let before = crate::common::now_seconds();
    refresh(&s);
    t.drain(if kind != 0 { 3 } else { 2 });
    let deadline = pulls_retry_deadline("o/r");
    assert!(deadline >= before + 2 && deadline <= crate::common::now_seconds() + 2, "{deadline} {before}");
    if kind < 2 {
        assert!(layout_contains(&s, "GitHub account registry is unavailable"));
    }
    let sent = t.list_calls();
    refresh(&s);
    t.drain(if kind != 0 { 2 } else { 1 });
    assert_eq!(t.list_calls(), sent);
}

#[test]
fn pulls_successful_board_completions_reset_shared_backoff() {
    successful_completions_reset_backoff(0);
}

#[test]
fn pulls_successful_issue_completions_reset_shared_backoff() {
    successful_completions_reset_backoff(1);
}

#[test]
fn pulls_successful_pull_completions_reset_shared_backoff() {
    successful_completions_reset_backoff(2);
}

#[test]
fn pulls_failed_deadline_write_retains_account_repository_cooldown() {
    let t = Suite::new();
    with_store(|s| s.device.id = "d1".into());
    let server = with_store(|s| s.server.clone());
    let long_server = "a".repeat(399);
    with_store(|s| s.server = Some(long_server.clone()));
    let mut e = ApiError::new(ApiErrorKind::Http, 429, Some("Slow down"), 3600.0);
    let now = crate::common::now_seconds();
    pulls_note_failure("o/r", &e, now);
    assert!(t.saved(&format!("pulls-retry:{long_server}:d1:o/r")).is_none());
    assert_eq!(pulls_retry_deadline("o/r"), now + 3600);
    e.retry_after = 60.0;
    pulls_note_failure("o/r", &e, now);
    assert_eq!(pulls_retry_deadline("o/r"), now + 3600);
    let s = t.board();
    refresh(&s);
    t.drain(1);
    assert_eq!(t.list_calls(), 0);
    with_store(|s| s.device.id = "d2".into());
    assert_eq!(pulls_retry_deadline("o/r"), 0);
    with_store(|s| s.device.id = "d1".into());
    assert_eq!(pulls_retry_deadline("other/repo"), 0);
    with_store(|s| s.server = server.clone());
    assert_eq!(pulls_retry_deadline("o/r"), 0);
    with_store(|s| s.server = Some(long_server.clone()));
    pulls_note_failure("expired/repo", &e, now - 61);
    assert_eq!(pulls_retry_deadline("expired/repo"), 0);
    let cache = with_store(|s| s.cache.take());
    pulls_note_failure("no-cache/repo", &e, now);
    assert_eq!(pulls_retry_deadline("no-cache/repo"), now + 60);
    with_store(|s| {
        s.cache = cache;
        s.server = server;
    });
}

#[test]
fn pulls_saved_cooldown_survives_cache_invalidation() {
    let t = Suite::new();
    let e = ApiError::new(ApiErrorKind::Http, 429, Some("Slow down"), 3600.0);
    let now = crate::common::now_seconds();
    pulls_note_failure("o/r", &e, now);
    let key = with_store(|s| format!("pulls-retry:{}:{}:o/r", s.server.as_deref().unwrap_or(""), s.device.id));
    assert!(t.saved(&key).is_some());
    // Same-device startup verification clears responses when the repository catalog changes.
    t.cache.remove_all();
    assert_eq!(pulls_retry_deadline("o/r"), now + 3600);
    let s = t.board();
    refresh(&s);
    t.drain(1);
    assert_eq!(t.list_calls(), 0);
    assert_eq!(pulls_retry_deadline("other/repo"), 0);
}
