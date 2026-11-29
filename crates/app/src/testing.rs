//! The screen test harness (`#[cfg(test)]`), port of tests/screen_fixture.h and tests/modal_driver.h: drive a
//! screen without the main window, over a stub transport, and answer its dialogs.
//!
//! # The fixture
//!
//! [`ScreenFixture::new`] makes this test thread's store a paired admin device (`device.permission` "admin", no id)
//! with the given routes, on an [`ApiClient`] for `https://example.com` whose transport is the fixture's
//! [`FixtureTransport`]. Requests then run on real worker threads; their completions wait in this thread's store until
//! [`ScreenFixture::pump`] runs them (C `screen_fixture_pump`), which also asserts how many arrived. Dropping the
//! fixture destroys its windows and resets the store.
//!
//! The transport answers every GET with `read_status`/`read_response` and everything else with
//! `write_status`/`write_response` (`"{}"` when unset), counts `reads` and `writes`, and records the last write's
//! `method`, `url` and `body` (parsed JSON). `block_read`/`block_write` hold the request in the transport: it sets
//! [`FixtureTransport::entered`] and waits (up to 10 s) for [`FixtureTransport::resume`]. `fail_write` makes writes
//! fail as a network timeout after counting them.
//!
//! ```ignore
//! use crate::testing::*;
//! let f = ScreenFixture::new(vec![Route { method: "GET".into(), path: "/runtimes".into(), access: "read".into() }]);
//! f.state().read_response = Some(r#"{"providers":[]}"#.into());
//! let slot = store::call("runtimes", args, 0, |req| assert!(req.ok));
//! f.pump(1);                                   // exactly one completion arrived and ran
//! assert_eq!(f.reads(), 1);
//!
//! // Hold a write in flight, change the connection, then let it answer.
//! f.state().block_write = true;
//! /* start the write */
//! assert!(f.entered().wait(5000));
//! f.set_permission("read");
//! f.resume().set();
//! f.pump(1);
//! assert_eq!(f.state().method.as_deref(), Some("POST"));
//! ```
//!
//! A test that needs its own answers per URL wraps the default behaviour (the C tests' own `transport`):
//!
//! ```ignore
//! f.wrap_transport(|t, r| {
//!     if r.url.contains("/providers") { t.state().read_status = 403; }
//!     t.round_trip(r)
//! });
//! ```
//!
//! # Screens
//!
//! [`ScreenFixture::mount`] gives a screen a pane in a hidden 900x2000 popup (C `screen_fixture_pane`). [`draw`] lays a
//! screen out into a fresh [`Doc`] 800 wide, [`find`] looks an item up by its text or tooltip, [`click`] fires the
//! action of the item with that text, [`select`] fires the row under that subject's centre, and [`action`] calls the
//! screen's action directly:
//!
//! ```ignore
//! let screen = screens::pulls::new(&project);
//! let pane = f.mount(&screen);
//! click(&screen, "Start review");
//! f.pump(1);
//! assert!(find(&draw(&screen), "Review started").is_some());
//! ```
//!
//! # Modal dialogs
//!
//! [`modal_answer`] runs a screen action that opens a modal dialog (a `#32770` window of this thread) and answers it
//! with `WM_COMMAND(answer)` from a helper thread (C `modal_driver_action_during`). `during` runs inside the dialog's
//! message loop just before the answer is handled, to inspect or change things while the dialog is up:
//!
//! ```ignore
//! modal_answer(&screen, ACT_START_ACTION, 0, IDCANCEL, Some(Box::new(|| { f.resume().set(); f.pump(2); })));
//! ```

use crate::doc::Doc;
use crate::pane::Pane;
use crate::screens::ScreenRef;
use crate::store::{self, Store, with_store};
use briareus_core::api::{ApiClient, ServerAddress, Transport, TransportRequest, TransportResponse};
use briareus_core::json::Json;
use briareus_core::models::Route;
use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, CreateWindowExW, DestroyWindow, EnumThreadWindows, GetClassNameW, HWND_MESSAGE, IsWindowVisible, MSG,
    PM_REMOVE, PeekMessageW, PostMessageW, PostThreadMessageW, SW_SHOWNA, SetWindowsHookExW, ShowWindow, UnhookWindowsHookEx,
    WH_GETMESSAGE, WINDOW_EX_STYLE, WINDOW_STYLE, WM_COMMAND, WM_QUIT, WS_POPUP,
};
use windows::core::{BOOL, PCWSTR, w};

// MARK: - A desktop of their own

/// The tests run headless: every thread of the test process is put on a desktop of its own before it makes a window,
/// so the panes, detached windows, dialogs and message boxes the tests open are real (visible, painted, answered) on
/// that desktop but never reach the user's screen, never activate and never take the foreground there. A desktop
/// that is not the input desktop cannot take the foreground at all. Set `BRIAREUS_TEST_DESKTOP=0` to watch them on
/// the user's own desktop instead.
mod headless {
    use std::ffi::c_void;
    use std::sync::atomic::{AtomicIsize, Ordering};

    #[link(name = "user32")]
    unsafe extern "system" {
        fn CreateDesktopW(
            desktop: *const u16,
            device: *const u16,
            devmode: *const c_void,
            flags: u32,
            access: u32,
            attributes: *const c_void,
        ) -> isize;
        fn SetThreadDesktop(desktop: isize) -> i32;
    }

    const GENERIC_ALL: u32 = 0x1000_0000;
    const DLL_THREAD_ATTACH: u32 = 2;

    /// The tests' desktop, 0 until made (or when turned off).
    static DESKTOP: AtomicIsize = AtomicIsize::new(0);

    /// Runs from the CRT's initializers, on the main thread, before `main`: makes the desktop and moves onto it.
    extern "C" fn init() {
        if std::env::var("BRIAREUS_TEST_DESKTOP").is_ok_and(|v| v == "0") {
            return;
        }
        let name: Vec<u16> = format!("BriareusTests-{}\0", std::process::id()).encode_utf16().collect();
        // SAFETY: a NUL-terminated name and no optional arguments; the handle lives as long as the process.
        let desktop = unsafe { CreateDesktopW(name.as_ptr(), std::ptr::null(), std::ptr::null(), 0, GENERIC_ALL, std::ptr::null()) };
        if desktop == 0 {
            return;
        }
        DESKTOP.store(desktop, Ordering::SeqCst);
        // SAFETY: the main thread has no window or hook yet.
        unsafe {
            SetThreadDesktop(desktop);
        }
    }

    /// The TLS callback every new thread runs before its own code: test threads, workers and helpers alike start on
    /// the tests' desktop, while they have no window or hook (`SetThreadDesktop` refuses a thread that has).
    unsafe extern "system" fn thread_attach(_module: *mut c_void, reason: u32, _reserved: *mut c_void) {
        if reason != DLL_THREAD_ATTACH {
            return;
        }
        let desktop = DESKTOP.load(Ordering::SeqCst);
        if desktop != 0 {
            // SAFETY: a desktop handle this process holds; a new thread has no window or hook.
            unsafe {
                SetThreadDesktop(desktop);
            }
        }
    }

    #[used]
    #[unsafe(link_section = ".CRT$XCU")]
    static INIT: extern "C" fn() = init;

    #[used]
    #[unsafe(link_section = ".CRT$XLB")]
    static THREAD_ATTACH: unsafe extern "system" fn(*mut c_void, u32, *mut c_void) = thread_attach;

    /// Whether the tests run on their own desktop.
    pub fn active() -> bool {
        DESKTOP.load(Ordering::SeqCst) != 0
    }
}

/// Whether this test process runs on a desktop of its own (see `headless`).
pub fn headless() -> bool {
    headless::active()
}

/// A server origin no other test, and no other test process, uses: `https://<tag>-<pid>-<n>.invalid`.
///
/// Windows Credential Manager is one store for the whole user account, so a token a test saves under a fixed origin
/// is also the token of the same test in every other test process running at that moment (several worktrees' test
/// runs, or `cargo test` next to the IDE's), and one process's 401 or cleanup removes the other's.
pub fn unique_origin(tag: &str) -> String {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, Ordering::SeqCst);
    format!("https://{tag}-{}-{n}.invalid", std::process::id())
}

/// The token every fixture client carries.
pub const FIXTURE_TOKEN: &str = "brm_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

/// How long [`ScreenFixture::pump`] waits for the completions it expects (C: 10 s).
const PUMP_TIMEOUT_MS: u64 = 10000;

// MARK: - Events

/// A manual-reset event (C `CreateEventW(NULL, TRUE, FALSE, NULL)`): set until reset, waking every waiter.
#[derive(Debug, Default)]
pub struct Event {
    set: Mutex<bool>,
    changed: Condvar,
}

impl Event {
    pub fn new() -> Event {
        Event::default()
    }
    /// C `SetEvent`.
    pub fn set(&self) {
        *self.set.lock().unwrap_or_else(|e| e.into_inner()) = true;
        self.changed.notify_all();
    }
    /// C `ResetEvent`.
    pub fn reset(&self) {
        *self.set.lock().unwrap_or_else(|e| e.into_inner()) = false;
    }
    pub fn is_set(&self) -> bool {
        *self.set.lock().unwrap_or_else(|e| e.into_inner())
    }
    /// Waits up to `timeout_ms` for the event to be set; whether it was (C `WaitForSingleObject == WAIT_OBJECT_0`).
    pub fn wait(&self, timeout_ms: u64) -> bool {
        let guard = self.set.lock().unwrap_or_else(|e| e.into_inner());
        let (guard, _) = self
            .changed
            .wait_timeout_while(guard, Duration::from_millis(timeout_ms), |set| !*set)
            .unwrap_or_else(|e| e.into_inner());
        *guard
    }
}

// MARK: - Transport

/// What the fixture transport answers and what it saw (the C `ScreenFixture` fields).
#[derive(Debug)]
pub struct FixtureState {
    /// The body of every GET; `"{}"` when `None`.
    pub read_response: Option<String>,
    /// The body of every other method; `"{}"` when `None`.
    pub write_response: Option<String>,
    /// A write's Retry-After header.
    pub write_retry: Option<String>,
    pub read_status: i32,
    pub write_status: i32,
    pub reads: usize,
    pub writes: usize,
    /// The last write's method, URL and JSON body (`None` for a body that is not JSON).
    pub method: Option<String>,
    pub url: Option<String>,
    pub body: Option<Json>,
    /// Hold reads (writes) in the transport until [`FixtureTransport::resume`] is set.
    pub block_read: bool,
    pub block_write: bool,
    /// Writes fail as a timeout, after counting and recording them.
    pub fail_write: bool,
}

impl Default for FixtureState {
    fn default() -> Self {
        FixtureState {
            read_response: None,
            write_response: None,
            write_retry: None,
            read_status: 200,
            write_status: 200,
            reads: 0,
            writes: 0,
            method: None,
            url: None,
            body: None,
            block_read: false,
            block_write: false,
            fail_write: false,
        }
    }
}

/// The fixture's transport (C `screen_fixture_transport`), shared with the workers.
#[derive(Debug, Default)]
pub struct FixtureTransport {
    state: Mutex<FixtureState>,
    /// Set when a blocked request entered the transport.
    pub entered: Event,
    /// Lets blocked requests go on.
    pub resume: Event,
}

impl FixtureTransport {
    /// The answers and the record, to read or change. Do not hold it while pumping.
    pub fn state(&self) -> MutexGuard<'_, FixtureState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
    /// The default behaviour, for wrapping transports to call.
    pub fn round_trip(&self, r: &TransportRequest<'_>) -> Result<TransportResponse, Option<String>> {
        let read = r.method == "GET";
        let block = {
            let mut s = self.state();
            if read {
                s.reads += 1;
            } else {
                s.method = Some(r.method.to_string());
                s.url = Some(r.url.to_string());
                s.body = Json::parse(r.body);
                s.writes += 1;
            }
            if read { s.block_read } else { s.block_write }
        };
        if block {
            self.entered.set();
            self.resume.wait(10000);
        }
        let s = self.state();
        if !read && s.fail_write {
            return Err(Some("Fixture transport timeout".to_string()));
        }
        let (status, answer) = if read { (s.read_status, &s.read_response) } else { (s.write_status, &s.write_response) };
        Ok(TransportResponse {
            status,
            content_type: Some("application/json".to_string()),
            retry_after: if read { None } else { s.write_retry.clone() },
            body: answer.as_deref().unwrap_or("{}").as_bytes().to_vec(),
        })
    }
}

impl Transport for FixtureTransport {
    fn round_trip(&self, request: &TransportRequest<'_>) -> Result<TransportResponse, Option<String>> {
        FixtureTransport::round_trip(self, request)
    }
}

// MARK: - The fixture

/// A screen test's store, transport and windows (C `ScreenFixture`). One per test thread at a time.
pub struct ScreenFixture {
    pub client: Arc<ApiClient>,
    pub transport: Arc<FixtureTransport>,
    /// The store's window: a message-only STATIC that ignores the completions posted to it, so only `pump` runs them.
    pub dispatcher: HWND,
    pub parent: Option<HWND>,
    pub pane: Option<Pane>,
}

fn create_window(class: PCWSTR, title: PCWSTR, style: WINDOW_STYLE, w: i32, h: i32, parent: Option<HWND>) -> HWND {
    // SAFETY: plain window creation with static strings; the window is destroyed by the fixture's Drop.
    unsafe {
        let instance = GetModuleHandleW(None).ok().map(|m| m.into());
        CreateWindowExW(WINDOW_EX_STYLE(0), class, title, style, 0, 0, w, h, parent, None, instance, None)
            .expect("the fixture window could not be created")
    }
}

thread_local! {
    static THEME_READY: Cell<bool> = const { Cell::new(false) };
}

/// C `if (!theme.canvas) theme_init()`, for the parts that draw.
fn ensure_theme() {
    if !THEME_READY.with(Cell::get) {
        crate::theme::theme_init();
        THEME_READY.with(|t| t.set(true));
    }
}

impl ScreenFixture {
    /// C `screen_fixture_init`.
    pub fn new(routes: Vec<Route>) -> ScreenFixture {
        let dispatcher =
            create_window(w!("STATIC"), w!("Screen test dispatcher"), WINDOW_STYLE(0), 0, 0, Some(HWND_MESSAGE));
        let address = ServerAddress::parse("https://example.com").expect("the fixture address parses");
        let client = Arc::new(ApiClient::new(&address, FIXTURE_TOKEN).expect("the fixture token is valid"));
        let transport = Arc::new(FixtureTransport::default());
        client.set_transport(transport.clone());
        let store_client = client.clone();
        with_store(|s| {
            *s = Store::default();
            s.hwnd = dispatcher;
            s.has_device = true;
            s.active = true;
            s.device.permission = "admin".to_string();
            s.routes = routes;
            s.client = Some(store_client);
        });
        ScreenFixture { client, transport, dispatcher, parent: None, pane: None }
    }
    /// The transport's answers and record (`f->read_status = ..`, `f->method`).
    pub fn state(&self) -> MutexGuard<'_, FixtureState> {
        self.transport.state()
    }
    pub fn reads(&self) -> usize {
        self.state().reads
    }
    pub fn writes(&self) -> usize {
        self.state().writes
    }
    /// Set when a blocked request entered the transport (C `f->entered`).
    pub fn entered(&self) -> &Event {
        &self.transport.entered
    }
    /// Lets blocked requests go on (C `f->resume`).
    pub fn resume(&self) -> &Event {
        &self.transport.resume
    }
    /// Replaces the client's transport with `f`, which may call `t.round_trip(r)` for the fixture's own behaviour.
    pub fn wrap_transport(
        &self,
        f: impl Fn(&FixtureTransport, &TransportRequest<'_>) -> Result<TransportResponse, Option<String>> + Send + Sync + 'static,
    ) {
        let inner = self.transport.clone();
        let wrapped = move |r: &TransportRequest<'_>| f(&inner, r);
        self.client.set_transport(Arc::new(wrapped));
    }
    /// The store's device permission ("read", "manage", "admin").
    pub fn set_permission(&self, permission: &str) {
        with_store(|s| s.device.permission = permission.to_string());
    }
    /// Runs the completions that arrive within 10 s and asserts that exactly `expected` request completions ran
    /// (C `screen_fixture_pump`).
    #[track_caller]
    pub fn pump(&self, expected: usize) {
        let delivered = store::dispatch_wait(expected, PUMP_TIMEOUT_MS);
        assert_eq!(delivered, expected, "request completions delivered");
    }
    /// Gives `screen` a pane in a hidden 900x2000 popup (C `screen_fixture_pane`).
    pub fn mount(&mut self, screen: &ScreenRef) -> Pane {
        ensure_theme();
        let parent = create_window(w!("STATIC"), w!("Screen test controls"), WS_POPUP, 900, 2000, None);
        let pane = Pane::create(parent, false);
        pane.set_bounds(&RECT { left: 0, top: 0, right: 900, bottom: 2000 });
        // SAFETY: a window this fixture created.
        unsafe {
            let _ = ShowWindow(parent, SW_SHOWNA);
        }
        pane.show(true);
        screen.set_pane(Some(&pane));
        self.parent = Some(parent);
        self.pane = Some(pane.clone());
        pane
    }
}

impl Drop for ScreenFixture {
    /// C `screen_fixture_clear`.
    fn drop(&mut self) {
        // A request still held in the transport would wait out its 10 s.
        self.transport.resume.set();
        if let Some(pane) = self.pane.take() {
            pane.destroy();
        }
        // SAFETY: windows this fixture created, destroyed once.
        unsafe {
            if let Some(parent) = self.parent.take() {
                let _ = DestroyWindow(parent);
            }
            let _ = DestroyWindow(self.dispatcher);
        }
        with_store(|s| *s = Store::default());
    }
}

// MARK: - Screens

/// Lays `screen` out into a fresh document 800 wide (C `screen_fixture_draw`).
pub fn draw(screen: &ScreenRef) -> Doc {
    ensure_theme();
    let mut doc = Doc::new();
    doc.begin(800);
    screen.with(|s, cx| s.layout(cx, &mut doc)).expect("the screen is not busy");
    doc.end();
    doc
}

/// The first item whose text or tooltip is `text` (C `screen_fixture_find`).
pub fn find(doc: &Doc, text: &str) -> Option<usize> {
    doc.items.iter().position(|i| i.text.as_deref() == Some(text) || i.tip.as_deref() == Some(text))
}

/// Calls the screen's action.
pub fn action(screen: &ScreenRef, action: i32, arg: isize) {
    screen.with(|s, cx| s.action(cx, action, arg, POINT::default())).expect("the screen is not busy");
}

/// Draws and fires the action of the item with this text (C `screen_fixture_click`).
#[track_caller]
pub fn click(screen: &ScreenRef, text: &str) {
    let doc = draw(screen);
    let i = find(&doc, text).unwrap_or_else(|| panic!("no item {text:?}"));
    let item = &doc.items[i];
    assert_ne!(item.action, 0, "item {text:?} has no action");
    action(screen, item.action, item.arg);
}

/// Draws and fires the row under the centre of the item with this subject (C `screen_fixture_select`).
#[track_caller]
pub fn select(screen: &ScreenRef, subject: &str) {
    let doc = draw(screen);
    let i = find(&doc, subject).unwrap_or_else(|| panic!("no item {subject:?}"));
    let rc = doc.items[i].rc;
    let hit = doc.hit((rc.left + rc.right) / 2, (rc.top + rc.bottom) / 2).unwrap_or_else(|| panic!("nothing under {subject:?}"));
    let row = &doc.items[hit];
    assert_ne!(row.action, 0, "the row under {subject:?} has no action");
    action(screen, row.action, row.arg);
}

// MARK: - Modal dialogs

/// What the helper thread shares with the test thread (C `ModalDriver`).
struct Driver {
    thread: u32,
    answer: i32,
    found: AtomicBool,
}

/// The answer being waited for and what runs just before it is handled.
type During = Option<(i32, Box<dyn FnOnce()>)>;

thread_local! {
    static DURING: RefCell<During> = const { RefCell::new(None) };
}

fn class_name(window: HWND) -> String {
    let mut name = [0u16; 32];
    // SAFETY: the buffer is valid for its length; a stale handle just yields 0.
    let n = unsafe { GetClassNameW(window, &mut name) }.max(0) as usize;
    String::from_utf16_lossy(&name[..n])
}

/// The WH_GETMESSAGE hook: runs `during` when the dialog's loop takes the answer's WM_COMMAND.
unsafe extern "system" fn modal_message(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code >= 0 && wp.0 == PM_REMOVE.0 as usize {
        // SAFETY: for WH_GETMESSAGE, lp points at the MSG being retrieved.
        let msg = unsafe { &*(lp.0 as *const MSG) };
        let take = DURING.with(|d| {
            let mut d = d.borrow_mut();
            let matches = d.as_ref().is_some_and(|(answer, _)| {
                msg.message == WM_COMMAND && (msg.wParam.0 & 0xFFFF) as i32 == *answer && class_name(msg.hwnd) == "#32770"
            });
            if matches { d.take() } else { None }
        });
        if let Some((_, during)) = take {
            during();
        }
    }
    // SAFETY: passing the hook chain on, as every hook must.
    unsafe { CallNextHookEx(None, code, wp, lp) }
}

/// Posts the answer to the thread's visible dialog (C `modal_driver_find`).
unsafe extern "system" fn modal_find(window: HWND, lp: LPARAM) -> BOOL {
    // SAFETY: lp is the `Driver` the enumerating thread keeps alive for the call.
    let driver = unsafe { &*(lp.0 as *const Driver) };
    // SAFETY: a window handle the enumeration gave.
    if class_name(window) != "#32770" || !unsafe { IsWindowVisible(window) }.as_bool() {
        return BOOL(1);
    }
    driver.found.store(true, Ordering::SeqCst);
    // SAFETY: posting to a window of another thread is allowed; BN_CLICKED is 0 in the high word.
    unsafe {
        let _ = PostMessageW(Some(window), WM_COMMAND, WPARAM(driver.answer as u16 as usize), LPARAM(0));
    }
    BOOL(0)
}

/// Runs `screen`'s `action` while a helper thread answers its modal dialog with `answer` (a control id such as IDOK,
/// IDCANCEL or a dialog's own button), asserting that a dialog was found within 10 s. `during` runs inside the
/// dialog's message loop as the answer arrives (C `modal_driver_action_during`). Tests do not initialize
/// TaskDialogIndirect, so confirmations use the standard message box, which is a #32770 too.
#[track_caller]
pub fn modal_answer(screen: &ScreenRef, action_id: i32, arg: isize, answer_id: i32, during: Option<Box<dyn FnOnce()>>) {
    // SAFETY: plain thread query.
    let thread = unsafe { GetCurrentThreadId() };
    let driver = Arc::new(Driver { thread, answer: answer_id, found: AtomicBool::new(false) });
    let hook = during.as_ref().map(|_| {
        // SAFETY: a thread-local hook on this thread with a procedure that lives for the program.
        unsafe { SetWindowsHookExW(WH_GETMESSAGE, Some(modal_message), None, thread) }.expect("the hook installs")
    });
    if let Some(during) = during {
        DURING.with(|d| *d.borrow_mut() = Some((answer_id, during)));
    }
    let helper = {
        let driver = driver.clone();
        std::thread::spawn(move || {
            let end = Instant::now() + Duration::from_secs(10);
            while !driver.found.load(Ordering::SeqCst) && Instant::now() < end {
                // SAFETY: the callback only reads `driver`, which this thread keeps alive.
                unsafe {
                    let _ = EnumThreadWindows(driver.thread, Some(modal_find), LPARAM(Arc::as_ptr(&driver) as isize));
                }
                if !driver.found.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(1));
                }
            }
            if !driver.found.load(Ordering::SeqCst) {
                // SAFETY: ends a modal loop that never showed a dialog this thread could find.
                unsafe {
                    let _ = PostThreadMessageW(driver.thread, WM_QUIT, WPARAM(0), LPARAM(0));
                }
            }
        })
    };
    action(screen, action_id, arg);
    let _ = helper.join();
    let found = driver.found.load(Ordering::SeqCst);
    if !found {
        let mut quit = MSG::default();
        // SAFETY: removes the WM_QUIT the helper posted, if nothing consumed it.
        unsafe {
            let _ = PeekMessageW(&mut quit, None, WM_QUIT, WM_QUIT, PM_REMOVE);
        }
    }
    if let Some(hook) = hook {
        // SAFETY: the hook installed above.
        unsafe {
            let _ = UnhookWindowsHookEx(hook);
        }
    }
    DURING.with(|d| d.borrow_mut().take());
    assert!(found, "no modal dialog was shown");
}
