//! Port of tests/app_sleep_tests.c: the sleep controller against a deterministic clock, saved setting and fake stream,
//! with real store request delivery and the real input hook.

use crate::sleep_mode::internal::{Follow, FollowInfo};
use crate::sleep_mode::{self, Hooks, State, with_state};
use crate::store::{is_pending, with_store};
use crate::testing::ScreenFixture;
use briareus_core::api::TransportResponse;
use briareus_core::json::Json;
use briareus_core::models::Route;
use briareus_core::sleep::{SLEEP_BACKLOG, SleepInbox};
use std::cell::{Cell, RefCell};
use std::sync::{Arc, Mutex};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::{RDW_INVALIDATE, RDW_UPDATENOW, RedrawWindow};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, CreateWindowExW, GetWindowTextW, MSG, PM_REMOVE, PeekMessageW, PostMessageW, SW_SHOWNA,
    SetWindowsHookExW, ShowWindow, UnhookWindowsHookEx, WH_GETMESSAGE, WINDOW_EX_STYLE, WINDOW_STYLE, WM_CHAR, WM_KEYDOWN,
    WM_KEYUP, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_NCMOUSEMOVE, WM_NULL, WS_CHILD, WS_POPUP,
};
use windows::core::{PCWSTR, w};

thread_local! {
    static FAKE_TIME: Cell<u64> = const { Cell::new(0) };
    static QUEUED: RefCell<SleepInbox> = RefCell::new(SleepInbox::new());
    static FAKE_ENDED: Cell<bool> = const { Cell::new(false) };
    static FAKE_RETRY_AFTER: Cell<f64> = const { Cell::new(0.0) };
    static FOLLOWED: Cell<i32> = const { Cell::new(0) };
    static CANCELLED: Cell<i32> = const { Cell::new(0) };
    static RELEASED: Cell<i32> = const { Cell::new(0) };
    static SAVED_MINUTES: Cell<i32> = const { Cell::new(5) };
    static NATIVE_POINT: Cell<POINT> = const { Cell::new(POINT { x: 0, y: 0 }) };
}

fn bump(c: &'static std::thread::LocalKey<Cell<i32>>) {
    c.with(|c| c.set(c.get() + 1));
}
fn get(c: &'static std::thread::LocalKey<Cell<i32>>) -> i32 {
    c.with(Cell::get)
}

struct FakeFollow;

impl Follow for FakeFollow {
    fn cancel(&self) {
        bump(&CANCELLED);
    }
    fn drain(&self) -> (Json, FollowInfo) {
        let (queue, reconcile) = QUEUED.with(|q| q.borrow_mut().take());
        let info =
            FollowInfo { ended: FAKE_ENDED.with(Cell::get), reconcile, status: 0, retry_after: FAKE_RETRY_AFTER.with(Cell::get) };
        (queue, info)
    }
}

impl Drop for FakeFollow {
    fn drop(&mut self) {
        bump(&RELEASED);
    }
}

const HOOKS: Hooks = Hooks {
    now: || FAKE_TIME.with(Cell::get),
    read_sleep: || SAVED_MINUTES.with(Cell::get),
    write_sleep: |minutes| SAVED_MINUTES.with(|m| m.set(minutes)),
    follow_new: || {
        bump(&FOLLOWED);
        Some(Box::new(FakeFollow) as Box<dyn Follow>)
    },
    cursor: || Some(CURSOR),
};

/// Where the pointer rests. Tests never read the machine's own pointer, which the user may be moving, and which a
/// desktop other than the input desktop cannot read.
const CURSOR: POINT = POINT { x: 321, y: 123 };

fn route(path: &str) -> Route {
    Route { method: "GET".into(), path: path.into(), access: "read".into() }
}
const EVENTS: &str = "/events";
const FILE: &str = "/repo/file";
const HISTORY: &str = "/sessions/{id}";
const SNAPSHOT: &str = "/sessions";

/// C `g_store.routes = ..; g_store.route_count = ..`.
fn set_routes(paths: &[&str]) {
    with_store(|s| s.routes = paths.iter().map(|p| route(p)).collect());
}

fn create(class: PCWSTR, title: PCWSTR, style: WINDOW_STYLE, w: i32, h: i32, parent: Option<HWND>) -> HWND {
    // SAFETY: plain window creation; the fixture destroys the parent, and children with it.
    unsafe {
        let instance = GetModuleHandleW(None).ok().map(|m| m.into());
        CreateWindowExW(WINDOW_EX_STYLE(0), class, title, style, 0, 0, w, h, parent, None, instance, None).expect("window")
    }
}

/// The fixture with the controller started over its parent; dropping it stops the controller (C `clear`).
struct Sleep {
    f: ScreenFixture,
}

impl Drop for Sleep {
    fn drop(&mut self) {
        sleep_mode::stop();
        QUEUED.with(|q| q.borrow_mut().clear());
    }
}

/// C `init`: no snapshot/history/file capability until explicitly enabled.
fn init() -> Sleep {
    FAKE_TIME.with(|t| t.set(100));
    for c in [&FOLLOWED, &CANCELLED, &RELEASED] {
        c.with(|c| c.set(0));
    }
    SAVED_MINUTES.with(|m| m.set(5));
    FAKE_ENDED.with(|e| e.set(false));
    FAKE_RETRY_AFTER.with(|r| r.set(0.0));
    let mut f = ScreenFixture::new(vec![route(EVENTS)]);
    let parent = create(w!("STATIC"), w!("Sleep test"), WS_POPUP, 900, 700, None);
    f.parent = Some(parent);
    sleep_mode::start_with(parent, HOOKS);
    assert!(!st(|s| s.window).is_invalid());
    Sleep { f }
}

fn st<R>(f: impl FnOnce(&mut State) -> R) -> R {
    with_state(f)
}
fn now() -> u64 {
    FAKE_TIME.with(Cell::get)
}
fn pulse(time: u64) {
    FAKE_TIME.with(|t| t.set(time));
    sleep_mode::pulse(time);
}
fn advance(ms: u64) {
    FAKE_TIME.with(|t| t.set(t.get() + ms));
}
#[track_caller]
fn event(kind: &str, data: &str) {
    let j = Json::parse_str(data).expect("test JSON");
    assert!(QUEUED.with(|q| q.borrow_mut().push(kind, j)));
}
fn queued() -> usize {
    QUEUED.with(|q| q.borrow().count())
}
fn asleep() -> bool {
    st(|s| s.idle.asleep)
}
fn commands() -> usize {
    st(|s| s.wall.ticker.len())
}
fn ticker(i: usize) -> String {
    st(|s| s.wall.ticker[i].text.clone())
}
fn has_session(id: &str) -> bool {
    st(|s| s.wall.panes.iter().any(|p| p.session.as_ref().is_some_and(|x| x.id() == id)))
}
fn pane_of(id: &str) -> Option<usize> {
    st(|s| s.wall.panes.iter().position(|p| p.session.as_ref().is_some_and(|x| x.id() == id)))
}
fn sessions_pending() -> bool {
    st(|s| is_pending(&s.sessions))
}

/// Posts `msg` to `hwnd` and removes it again, which runs the thread's message hooks; the message as it came out.
#[track_caller]
fn post_peek(hwnd: HWND, msg: u32, wp: usize) -> u32 {
    let mut m = MSG::default();
    // SAFETY: posting to and peeking from windows of this thread.
    unsafe {
        PostMessageW(Some(hwnd), msg, WPARAM(wp), LPARAM(0)).expect("posted");
        assert!(PeekMessageW(&mut m, Some(hwnd), msg, msg, PM_REMOVE).as_bool(), "the message was queued");
    }
    m.message
}

/// sleep native wake suppression settings modal lifecycle
#[test]
fn idle_modal_wake_and_reset() {
    let s = init();
    let edit = create(w!("EDIT"), w!("unsent draft"), WS_CHILD, 100, 30, s.f.parent);
    pulse(300099);
    assert_eq!(get(&FOLLOWED), 0);
    assert!(!asleep());
    sleep_mode::modal(true);
    pulse(700000);
    assert!(!asleep());
    sleep_mode::modal(false);
    pulse(999999);
    assert!(!asleep());
    pulse(1000000);
    assert!(asleep());
    assert_eq!(get(&FOLLOWED), 1);
    assert_eq!(s.f.reads(), 0); // fake stream only; no unsupported reads
    assert_eq!(post_peek(edit, WM_KEYDOWN, 'A' as usize), WM_NULL);
    assert!(!asleep());
    assert_eq!(get(&CANCELLED), 1);
    assert_eq!(post_peek(edit, WM_CHAR, 'a' as usize), WM_NULL);
    advance(1000);
    assert_eq!(post_peek(edit, WM_KEYUP, 'A' as usize), WM_NULL);
    let mut text = [0u16; 32];
    // SAFETY: the buffer is valid for its length.
    let n = unsafe { GetWindowTextW(edit, &mut text) } as usize;
    assert_eq!(String::from_utf16_lossy(&text[..n]), "unsent draft");
    pulse(now() + 300000);
    assert!(asleep());
    assert_eq!(post_peek(edit, WM_LBUTTONDOWN, 0), WM_NULL);
    advance(1000);
    assert_eq!(post_peek(edit, WM_LBUTTONUP, 0), WM_NULL);
    sleep_mode::set_after(0);
    assert_eq!(SAVED_MINUTES.with(Cell::get), 0);
    pulse(now() + 9999999);
    assert!(!asleep());
    sleep_mode::set_after(1);
    pulse(now() + 60000);
    assert!(asleep());
    sleep_mode::modal(true);
    assert!(!asleep());
    sleep_mode::modal(false);
    drop(s);
    assert_eq!(get(&CANCELLED), get(&RELEASED));
}

/// sleep stale events device transitions and cancelled callbacks
#[test]
fn transitions_and_stale_requests() {
    let s = init();
    pulse(300100);
    event("session", r#"{"id":"s","repo":"o/r","status":"running","branch":"dev","updatedAt":"2026-10-29T10:00:00Z"}"#);
    event("transcript", r#"{"sessionId":"s","event":{"seq":2,"kind":"tool","name":"Edit","summary":"a.c"}}"#);
    pulse(300180);
    let i = pane_of("s").expect("the session has a pane");
    assert!(st(|s| s.wall.panes[i].loaded)); // unsupported file is quiet unavailable
    event("transcript", r#"{"sessionId":"s","event":{"seq":1,"kind":"cmd","text":"stale"}}"#);
    event("session", r#"{"id":"s","repo":"o/r","status":"idle","branch":"old","updatedAt":"2026-10-29T09:00:00Z"}"#);
    pulse(300260);
    assert_eq!(commands(), 0);
    let branch = st(|s| s.wall.panes[i].session.as_ref().and_then(|x| x.raw.get("branch").dup_str()));
    assert_eq!(branch.as_deref(), Some("dev"));
    set_routes(&[EVENTS, FILE]);
    s.f.state().block_read = true;
    event("transcript", r#"{"sessionId":"s","event":{"seq":3,"kind":"tool","name":"Edit","summary":"b.c"}}"#);
    pulse(300340);
    assert!(s.f.entered().wait(10000));
    with_store(|st| st.device.id = "new-device".into());
    sleep_mode::scope_changed();
    assert!(!asleep());
    s.f.state().read_response = Some(r#"{"path":"b.c","content":"stale"}"#.into());
    s.f.resume().set();
    s.f.pump(1);
    assert!(st(|s| s.wall.panes[i].session.is_none()));
    pulse(600340);
    assert!(asleep());
    set_routes(&[EVENTS]);
    event("session", r#"{"id":"new-session","repo":"o/r","status":"running"}"#);
    event("transcript", r#"{"sessionId":"new-session","event":{"seq":1,"kind":"cmd","text":"fresh"}}"#);
    pulse(600420);
    assert_eq!(commands(), 1);
    assert_eq!(ticker(0), "fresh");
    let client = with_store(|st| st.client.take());
    sleep_mode::scope_changed();
    assert!(!asleep());
    with_store(|st| st.client = client);
}

/// Not in the C suite: paints the shown wall once (WM_PAINT through `sleep_mode::paint`), which must not disturb it.
fn paint_now(s: &Sleep) {
    crate::theme::theme_init();
    let (window, before) = st(|st| (st.window, st.wall.clone()));
    // SAFETY: windows this test created; the paint runs synchronously on this thread.
    unsafe {
        let _ = ShowWindow(s.f.parent.expect("parent"), SW_SHOWNA);
        let _ = ShowWindow(window, SW_SHOWNA);
        let _ = RedrawWindow(Some(window), None, None, RDW_INVALIDATE | RDW_UPDATENOW);
    }
    assert!(st(|st| st.wall == before));
}

#[derive(Default)]
struct SleepHttp {
    files: usize,
    snapshots: usize,
    histories: usize,
    missing: bool,
    urls: Vec<String>,
}

/// sleep replay branch fallback live takeover and missing files
#[test]
fn replay_file_fallback_and_live_takeover() {
    let s = init();
    let http = Arc::new(Mutex::new(SleepHttp::default()));
    let theirs = http.clone();
    s.f.wrap_transport(move |_, r| {
        assert_eq!(r.method, "GET");
        let mut http = theirs.lock().unwrap();
        let mut status = 200;
        let answer = if r.url.contains("/repo/file?") {
            if http.urls.len() < 8 {
                http.urls.push(r.url.to_string());
            }
            http.files += 1;
            if r.url.contains("ref=") || http.missing {
                status = 404;
            }
            if status == 404 { r#"{"error":"missing"}"# } else { r#"{"path":"a.c","content":"int value;"}"# }
        } else if r.url.contains("/sessions/s?") {
            http.histories += 1;
            r#"{"events":[{"seq":1,"kind":"cmd","text":"make test"},{"seq":2,"kind":"tool","name":"Edit","summary":"a.c"}]}"#
        } else {
            http.snapshots += 1;
            r#"{"sessions":[{"id":"s","repo":"o/r","status":"idle","branch":"dev/branch"}]}"#
        };
        Ok(TransportResponse {
            status,
            content_type: Some("application/json".into()),
            retry_after: None,
            body: answer.as_bytes().to_vec(),
        })
    });
    set_routes(&[EVENTS, FILE, HISTORY, SNAPSHOT]);
    let files = || http.lock().unwrap().files;
    pulse(300100);
    s.f.pump(1);
    assert_eq!(http.lock().unwrap().snapshots, 1);
    pulse(300180);
    s.f.pump(1);
    assert_eq!(http.lock().unwrap().histories, 1);
    pulse(302500);
    assert_eq!(commands(), 1);
    assert!(st(|s| s.wall.ticker[0].replay));
    assert_eq!(ticker(0), "make test");
    pulse(304900);
    pulse(304980);
    s.f.pump(2);
    assert_eq!(files(), 2);
    {
        let http = http.lock().unwrap();
        assert!(http.urls[0].contains("ref=dev%2Fbranch"), "{}", http.urls[0]);
        assert!(!http.urls[1].contains("ref="), "{}", http.urls[1]);
    }
    let i = st(|s| s.wall.panes.iter().rposition(|p| p.session.is_some())).expect("a pane");
    assert_eq!(st(|s| s.wall.panes[i].content.clone()).as_deref(), Some("int value;"));
    paint_now(&s);
    event("transcript", r#"{"sessionId":"s","event":{"seq":1,"kind":"cmd","text":"duplicate"}}"#);
    pulse(305000);
    assert!(st(|s| s.wall.panes[i].replay));
    assert_eq!(commands(), 1);
    event("transcript", r#"{"sessionId":"s","event":{"seq":3,"kind":"cmd","text":"live test"}}"#);
    pulse(305060);
    s.f.pump(1);
    assert!(!st(|s| s.wall.panes[i].replay));
    assert_eq!(st(|s| s.wall.panes[i].command.clone()).as_deref(), Some("live test"));
    // Changing the branch invalidates the current file and history identity.
    event("session", r#"{"id":"s","repo":"o/r","status":"running","branch":"new"}"#);
    pulse(305140);
    s.f.pump(1);
    assert!(st(|s| s.wall.panes[i].path.is_some()));
    http.lock().unwrap().missing = true;
    pulse(305220);
    s.f.pump(2);
    assert_eq!(files(), 4);
    assert!(st(|s| s.wall.panes[i].content.is_none()));
    assert!(st(|s| s.wall.panes[i].loaded));
    pulse(305300);
    assert_eq!(files(), 4); // missing default is terminal for this file
}

/// sleep record deletion transfers ownership before reuse
#[test]
fn record_delete_then_add() {
    let _s = init();
    pulse(300100);
    event("session", r#"{"id":"a","repo":"o/r","status":"idle"}"#);
    event("session", r#"{"id":"b","repo":"o/r","status":"idle"}"#);
    event("session.deleted", r#"{"id":"a"}"#);
    event("session", r#"{"id":"c","repo":"o/r","status":"idle"}"#);
    event("transcript", r#"{"sessionId":"b","event":{"seq":1,"kind":"cmd","text":"kept"}}"#);
    pulse(300180);
    assert_eq!(st(|s| s.registry.items.len()), 2);
    assert_eq!(commands(), 1);
    assert_eq!(ticker(0), "kept");
    for k in 0..140 {
        event("session", &format!(r#"{{"id":"archive{k}","repo":"o/r","status":"closed"}}"#));
    }
    event("transcript", r#"{"sessionId":"b","event":{"seq":2,"kind":"cmd","text":"still live"}}"#);
    pulse(300260);
    assert_eq!(st(|s| s.registry.items.len()), 128);
    assert_eq!(commands(), 2);
    assert_eq!(ticker(1), "still live");
}

unsafe extern "system" fn inject_mouse_position(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code >= 0 && wp.0 == PM_REMOVE.0 as usize {
        // SAFETY: for WH_GETMESSAGE, lp points at the MSG being retrieved.
        let m = unsafe { &mut *(lp.0 as *mut MSG) };
        if m.message == WM_MOUSEMOVE || m.message == WM_NCMOUSEMOVE {
            m.pt = NATIVE_POINT.with(Cell::get);
        }
    }
    // SAFETY: passing the hook chain on.
    unsafe { CallNextHookEx(None, code, wp, lp) }
}

fn capture_cursor() {
    NATIVE_POINT.with(|p| p.set(CURSOR));
}

/// sleep stationary native mouse moves survive overlay activation
#[test]
fn stationary_moves_do_not_reset_or_wake() {
    let s = init();
    capture_cursor();
    let parent = s.f.parent.expect("parent");
    // Posted messages do not acquire native input coordinates consistently; inject the screen point before the real
    // hook sees each queued move, without moving the machine's physical pointer.
    // SAFETY: a thread-local hook with a procedure that lives for the program, removed below.
    let positions = unsafe { SetWindowsHookExW(WH_GETMESSAGE, Some(inject_mouse_position), None, GetCurrentThreadId()) }
        .expect("the hook installs");
    FAKE_TIME.with(|t| t.set(200000));
    let input = st(|s| s.idle.input);
    assert_eq!(post_peek(parent, WM_MOUSEMOVE, 0), WM_MOUSEMOVE);
    assert_eq!(st(|s| s.idle.input), input);
    pulse(300100);
    assert!(asleep());
    // Showing/reordering the child under the cursor must not turn a native synthetic move into input.
    let window = st(|s| s.window);
    // SAFETY: windows this test created.
    unsafe {
        let _ = ShowWindow(parent, SW_SHOWNA);
        let _ = ShowWindow(window, SW_SHOWNA);
    }
    post_peek(window, WM_MOUSEMOVE, 0);
    assert!(asleep());
    assert_eq!(st(|s| s.idle.input), input);
    NATIVE_POINT.with(|p| p.set(POINT { x: p.get().x + 1, y: p.get().y }));
    assert_eq!(post_peek(window, WM_MOUSEMOVE, 0), WM_NULL);
    assert!(!asleep());
    advance(1000);
    sleep_mode::deactivated();
    capture_cursor();
    let input = st(|s| s.idle.input);
    post_peek(parent, WM_NCMOUSEMOVE, 0);
    assert_eq!(st(|s| s.idle.input), input);
    // SAFETY: the hook installed above.
    unsafe {
        let _ = UnhookWindowsHookEx(positions);
    }
}

/// sleep large connect burst retains stream live events and snapshot reconciliation
#[test]
fn large_connect_burst_reconciles_without_reconnecting() {
    let s = init();
    set_routes(&[EVENTS, SNAPSHOT]);
    s.f.state().block_read = true;
    s.f.state().read_response = Some(
        r#"{"sessions":[{"id":"dropped","repo":"o/r","status":"running"},{"id":"live","repo":"o/r","status":"running"}]}"#
            .into(),
    );
    pulse(300100);
    assert!(s.f.entered().wait(10000));
    for k in 0..220 {
        event("session", &format!(r#"{{"id":"archive{k}","repo":"o/r","status":"closed"}}"#));
        assert!(queued() <= SLEEP_BACKLOG);
    }
    event("session", r#"{"id":"live","repo":"o/r","status":"running"}"#);
    event("transcript", r#"{"sessionId":"live","event":{"seq":1,"kind":"cmd","text":"first"}}"#);
    pulse(300180);
    assert_eq!(get(&FOLLOWED), 1);
    assert_eq!(get(&CANCELLED), 0);
    assert_eq!(commands(), 1);
    assert_eq!(ticker(0), "first");
    assert!(!has_session("dropped"));
    s.f.resume().set();
    s.f.pump(1);
    assert!(!has_session("dropped")); // pre-burst snapshot is stale
    s.f.state().block_read = false;
    pulse(330180);
    event("transcript", r#"{"sessionId":"live","event":{"seq":2,"kind":"cmd","text":"second"}}"#);
    pulse(330260);
    s.f.pump(1);
    assert!(has_session("dropped"));
    assert_eq!(commands(), 2);
    assert_eq!(ticker(1), "second");
    assert_eq!(get(&FOLLOWED), 1);
    assert_eq!(get(&CANCELLED), 0);
    assert!(st(|s| s.registry.items.len()) <= 128);
    pulse(360180);
    event("session.deleted", r#"{"id":"dropped"}"#);
    pulse(360260);
    s.f.pump(1);
    assert!(!has_session("dropped"));
}

/// The server orders listDevSessions by pinnedAt/createdAt descending, including the closed archive.
fn newest_first_archive() -> Json {
    let mut sessions = Json::array();
    for k in 0..220 {
        let mut row = Json::object();
        let date = format!("2026-10-29T10:{:02}:{:02}Z", (219 - k) / 60, (219 - k) % 60);
        row.set_str("id", Some(&format!("session{k}")));
        row.set_str("repo", Some("o/r"));
        row.set_str("status", Some(if k < 5 { "running" } else { "closed" }));
        row.set_str("createdAt", Some(&date));
        row.set_str("updatedAt", Some(&date));
        sessions.push(row);
    }
    sessions
}

fn sessions_answer(list: &Json) -> String {
    let mut answer = Json::object();
    answer.set("sessions", list.clone());
    answer.serialize(false)
}

/// sleep newest-first archive rotates fifth active session with bounded refreshes
#[test]
fn fifth_active_session_rotates_without_refresh_storm() {
    let s = init();
    set_routes(&[EVENTS, SNAPSHOT]);
    let list = newest_first_archive();
    s.f.state().read_response = Some(sessions_answer(&list));
    s.f.state().block_read = true;
    pulse(300100);
    assert!(s.f.entered().wait(10000));
    for row in list.items() {
        event("session", &row.serialize(false));
        assert!(queued() <= SLEEP_BACKLOG);
    }
    pulse(300180);
    s.f.resume().set();
    s.f.pump(1);
    s.f.state().block_read = false;
    let mut target = "session4".to_string();
    if has_session(&target)
        && let Some(id) = (0..5).map(|k| format!("session{k}")).find(|id| !has_session(id))
    {
        target = id;
    }
    assert!(!has_session(&target));
    let mut rotated = false;
    for second in 1..=180u64 {
        event(
            "transcript",
            &format!(r#"{{"sessionId":"{target}","event":{{"seq":{second},"kind":"cmd","text":"fifth active session"}}}}"#),
        );
        pulse(300180 + second * 1000);
        rotated |= has_session(&target);
        if sessions_pending() {
            s.f.pump(1);
        }
        assert!(st(|s| s.registry.items.len()) <= 128);
        assert!(queued() <= SLEEP_BACKLOG);
    }
    println!("  newest-first archive: {} snapshot reads, fifth pane takeover {}", s.f.reads(), if rotated { "yes" } else { "no" });
    assert!(rotated);
    assert!(s.f.reads() <= 9);
    assert!(s.f.reads() >= 4);
    assert_eq!(get(&FOLLOWED), 1);
    assert_eq!(get(&CANCELLED), 0);
}

/// sleep unresolved work and stale metadata retries stay bounded without losing recovery
#[test]
fn unknown_work_and_stale_metadata_retries_are_bounded() {
    let s = init();
    set_routes(&[EVENTS, SNAPSHOT]);
    let mut list = newest_first_archive();
    s.f.state().read_response = Some(sessions_answer(&list));
    pulse(300100);
    s.f.pump(1);
    event("transcript", r#"{"sessionId":"hidden","event":{"seq":7,"kind":"cmd","text":"recover one-off work"}}"#);
    event("transcript", r#"{"sessionId":"hidden","event":{"seq":8,"kind":"text","text":"still working"}}"#);
    pulse(300180);
    assert_eq!(s.f.reads(), 1);
    assert!(!has_session("hidden"));
    list.push(
        Json::parse_str(r#"{"id":"hidden","repo":"o/r","status":"running","createdAt":"2026-01-01T00:00:00Z"}"#).unwrap(),
    );
    s.f.state().read_response = Some(sessions_answer(&list));
    pulse(330100);
    s.f.pump(1);
    assert!(has_session("hidden"));
    assert_eq!(commands(), 1);
    assert_eq!(ticker(0), "recover one-off work");
    for second in 1..=180u64 {
        let now = 330100 + second * 1000;
        event("transcript", &format!(r#"{{"sessionId":"unknown","event":{{"seq":{second},"kind":"cmd","text":"unknown work"}}}}"#));
        pulse(now);
        if sessions_pending() {
            event(
                "session",
                r#"{"id":"session0","repo":"o/r","status":"running","branch":"newer","updatedAt":"2026-10-29T11:00:00Z"}"#,
            );
            pulse(now + 1);
            s.f.pump(1);
        }
        assert!(st(|s| s.registry.items.len()) <= 128);
        assert!(st(|s| s.registry.marks.len()) <= 128);
    }
    println!("  unknown transcripts plus metadata churn: {} snapshot reads", s.f.reads());
    assert!(s.f.reads() <= 6);
    assert!(s.f.reads() >= 3);
    pulse(570100);
    s.f.pump(1); // quiet metadata permits reconciliation again
    let before = commands();
    event("transcript", r#"{"sessionId":"hidden","event":{"seq":6,"kind":"cmd","text":"stale work"}}"#);
    pulse(570180);
    assert_eq!(commands(), before);
    event("transcript", r#"{"sessionId":"hidden","event":{"seq":9,"kind":"cmd","text":"new work"}}"#);
    pulse(570260);
    assert!(has_session("hidden"));
    assert_eq!(ticker(commands() - 1), "new work");
    pulse(600100);
    event("session.deleted", r#"{"id":"hidden"}"#);
    pulse(600180);
    s.f.pump(1);
    assert!(!has_session("hidden"));
    assert_eq!(get(&FOLLOWED), 1);
    assert_eq!(get(&CANCELLED), 0);
}

/// sleep genuine stream failures back off increasingly and reset after health
#[test]
fn stream_failures_increase_backoff() {
    let _s = init();
    FAKE_ENDED.with(|e| e.set(true));
    pulse(300100);
    assert_eq!(get(&FOLLOWED), 1);
    assert_eq!(st(|s| s.retry), 302100);
    pulse(302099);
    assert_eq!(get(&FOLLOWED), 1);
    pulse(302100);
    assert_eq!(get(&FOLLOWED), 2);
    assert_eq!(st(|s| s.retry), 306100);
    pulse(306100);
    assert_eq!(get(&FOLLOWED), 3);
    assert_eq!(st(|s| s.retry), 314100);
    FAKE_ENDED.with(|e| e.set(false));
    pulse(314100);
    assert_eq!(get(&FOLLOWED), 4);
    pulse(374100);
    assert_eq!(st(|s| s.failures), 0);
    FAKE_ENDED.with(|e| e.set(true));
    FAKE_RETRY_AFTER.with(|r| r.set(9.0));
    pulse(374180);
    assert_eq!(st(|s| s.retry), 383180);
    sleep_mode::modal(true);
    assert_eq!(st(|s| s.failures), 0);
    sleep_mode::modal(false);
}
