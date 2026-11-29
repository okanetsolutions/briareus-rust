//! Port of tests/app_mail_wake_tests.c: the session mail wake editor's form, gating, per-route errors and cooldowns,
//! the uncertain-write interlock shared between editors, leave confirmations that retire their owner, and the Edit
//! fields' keyboard.
//!
//! The C fixture's per-route transport (`wake_transport`) is a wrapped transport here: each route has its own answer,
//! status, Retry-After, call count and entered/release gates.

use crate::detached;
use crate::doc::Doc;
use crate::pane::Pane;
use crate::screens::mail_wake::{self, internal::*};
use crate::screens::{Cx, HeaderInfo, Screen, ScreenRef};
use crate::store::with_store;
use crate::testing::{Event, ScreenFixture, action, modal_answer};
use crate::theme::px;
use briareus_core::api::{ApiClient, ServerAddress, TransportResponse};
use briareus_core::json::Json;
use briareus_core::mail_wake::MAIL_WAKE_LIMIT;
use briareus_core::models::{Route, Session};
use briareus_core::strutil::utf8_to_wide;
use std::cell::Cell;
use std::rc::Rc;
use std::sync::{Arc, Mutex, MutexGuard};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{RDW_INVALIDATE, RDW_UPDATENOW, RedrawWindow};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetFocus, IsWindowEnabled, SetFocus, SetKeyboardState, VK_SHIFT, VK_TAB};
use windows::Win32::UI::WindowsAndMessaging::{
    EN_CHANGE, IDCANCEL, IDOK, IsWindow, IsWindowVisible, SendMessageW, SetWindowTextW, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP,
};
use windows::core::PCWSTR;

const EMPTY: &str = "{\"rules\":[],\"perHour\":30,\"maxTurns\":10}";
const SAVED: &str = "{\"rules\":[{\"id\":\"server-id\",\"account\":7,\"enabled\":true,\"to\":\"\",\"from\":\"\",\"subject\":\"Alert\"}],\"perHour\":30,\"maxTurns\":10}";
const ACCOUNTS: &str = "{\"accounts\":[{\"id\":7,\"provider\":\"gmail\",\"email\":\"me@example.com\",\"enabled\":true,\"status\":\"connected\",\"access\":\"read\"}],\"providers\":[\"gmail\"]}";

fn routes() -> Vec<Route> {
    let r = |m: &str, p: &str| Route { method: m.into(), path: p.into(), access: "admin".into() };
    vec![
        r("GET", "/sessions/{id}/mail-wake"),
        r("PUT", "/sessions/{id}/mail-wake"),
        r("GET", "/settings/mail/accounts"),
        r("GET", "/settings/projects"),
    ]
}

// MARK: - Fixture

/// The C `WakeFixture`'s per-route answers and record.
struct WakeState {
    responses: [String; MW_ROUTES],
    retry: [Option<String>; MW_ROUTES],
    status: [i32; MW_ROUTES],
    calls: [usize; MW_ROUTES],
    block: [bool; MW_ROUTES],
    fail_write: bool,
    method: Option<String>,
    url: Option<String>,
    body: Option<Json>,
}

struct Wake {
    state: Mutex<WakeState>,
    entered: [Event; MW_ROUTES],
    release: [Event; MW_ROUTES],
}

impl Wake {
    fn state(&self) -> MutexGuard<'_, WakeState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

struct WakeFixture {
    f: ScreenFixture,
    w: Arc<Wake>,
}

impl WakeFixture {
    /// C `init`.
    fn new() -> WakeFixture {
        let f = ScreenFixture::new(routes());
        let mut responses: [String; MW_ROUTES] = Default::default();
        responses[MW_READ] = EMPTY.into();
        responses[MW_WRITE] = EMPTY.into();
        responses[MW_ACCOUNTS] = ACCOUNTS.into();
        responses[MW_PROJECTS] = "{\"projects\":[{\"repo\":\"o/r\",\"mailToolsEnabled\":true}]}".into();
        let w = Arc::new(Wake {
            state: Mutex::new(WakeState {
                responses,
                retry: Default::default(),
                status: [200; MW_ROUTES],
                calls: [0; MW_ROUTES],
                block: [false; MW_ROUTES],
                fail_write: false,
                method: None,
                url: None,
                body: None,
            }),
            entered: Default::default(),
            release: Default::default(),
        });
        let t = w.clone();
        f.wrap_transport(move |_, r| {
            let route = if r.method == "PUT" {
                MW_WRITE
            } else if r.url.ends_with("/mail-wake") {
                MW_READ
            } else if r.url.ends_with("/settings/projects") {
                MW_PROJECTS
            } else {
                MW_ACCOUNTS
            };
            // Snapshot each response before opening its gate. Later fixtures cannot change a result already in flight.
            let (response, fail, block) = {
                let mut s = t.state();
                let response = TransportResponse {
                    status: s.status[route],
                    content_type: Some("application/json".into()),
                    retry_after: s.retry[route].clone(),
                    body: s.responses[route].as_bytes().to_vec(),
                };
                if route == MW_WRITE {
                    s.method = Some(r.method.to_string());
                    s.url = Some(r.url.to_string());
                    s.body = Json::parse(r.body);
                }
                s.calls[route] += 1;
                (response, s.fail_write && route == MW_WRITE, s.block[route])
            };
            if block {
                t.entered[route].set();
                t.release[route].wait(10000);
            }
            if fail {
                return Err(Some("Fixture timeout".to_string()));
            }
            Ok(response)
        });
        WakeFixture { f, w }
    }
    fn state(&self) -> MutexGuard<'_, WakeState> {
        self.w.state()
    }
    fn calls(&self, route: usize) -> usize {
        self.state().calls[route]
    }
    fn pane(&self) -> Pane {
        self.f.pane.clone().expect("a pane")
    }
    fn pump(&self, n: usize) {
        self.f.pump(n);
    }
}

impl Drop for WakeFixture {
    /// C `clear`: the store (and its `mail_wake_state`) goes with the screen fixture.
    fn drop(&mut self) {
        for e in &self.w.release {
            e.set();
        }
    }
}

fn session(id: &str) -> Session {
    let mut raw = Json::object();
    raw.set("id", id);
    raw.set("repo", "o/r");
    Session { raw }
}

/// C `open_form`.
fn open_form(f: &mut WakeFixture, id: &str, completions: usize) -> ScreenRef {
    let s = mail_wake::new(&session(id));
    match f.f.pane.clone() {
        Some(pane) => s.set_pane(Some(&pane)),
        None => {
            f.f.mount(&s);
        }
    }
    s.with(|s, cx| s.visible(cx, true)).expect("not busy");
    if completions > 0 {
        f.pump(completions);
    }
    s
}

fn st<R>(s: &ScreenRef, f: impl FnOnce(&mut MailWakeScreen, &Cx) -> R) -> R {
    s.with_as(f).expect("a mail wake screen, not busy")
}
fn act(s: &ScreenRef, act: i32, arg: isize) {
    action(s, act, arg);
}
fn set_text(hwnd: HWND, text: &str) {
    let wide = utf8_to_wide(text);
    // SAFETY: `wide` is NUL-terminated and outlives the call.
    unsafe {
        let _ = SetWindowTextW(hwnd, PCWSTR(wide.as_ptr()));
    }
}
/// C `edit`.
fn edit(s: &ScreenRef, field: usize, text: &str) {
    let hwnd = st(s, |s, _| s.edits[field]).expect("the field exists");
    set_text(hwnd, text);
    s.with(|s, cx| s.command(cx, MW_FIELD_ID + field as i32, EN_CHANGE as i32, hwnd)).expect("not busy");
}
fn close_form(s: &ScreenRef) {
    s.destroy();
}
fn entry(s: &ScreenRef, route: usize) -> Json {
    st(s, |s, _| s.entry(route))
}
fn uncertain(s: &ScreenRef) -> bool {
    entry(s, MW_WRITE).get("uncertain").bool_is(true)
}
fn dirty(s: &ScreenRef) -> bool {
    st(s, |s, _| s.draft.dirty())
}
fn savable(s: &ScreenRef) -> bool {
    st(s, |s, _| s.savable())
}
fn rules(s: &ScreenRef) -> usize {
    st(s, |s, _| s.draft.rules.count())
}
fn rule_str(s: &ScreenRef, row: usize, key: &str) -> Option<String> {
    st(s, |s, _| s.draft.rules.at(row).get(key).dup_str())
}
fn field(s: &ScreenRef, i: usize) -> HWND {
    st(s, |s, _| s.edits[i]).expect("the field exists")
}
fn is_window(h: HWND) -> bool {
    // SAFETY: a plain query.
    unsafe { IsWindow(Some(h)) }.as_bool()
}
fn visible(h: HWND) -> bool {
    // SAFETY: a plain query.
    unsafe { IsWindowVisible(h) }.as_bool()
}
fn focus() -> HWND {
    // SAFETY: a plain query.
    unsafe { GetFocus() }
}
fn send_tab(h: HWND) {
    // SAFETY: a message to our own Edit.
    unsafe {
        SendMessageW(h, WM_KEYDOWN, Some(WPARAM(VK_TAB.0 as usize)), Some(LPARAM(0)));
    }
}
fn shift_tab(h: HWND) {
    let mut keys = [0u8; 256];
    keys[VK_SHIFT.0 as usize] = 0x80;
    // SAFETY: this thread's keyboard state, restored after.
    unsafe {
        let _ = SetKeyboardState(&keys);
    }
    send_tab(h);
    let keys = [0u8; 256];
    // SAFETY: as above.
    unsafe {
        let _ = SetKeyboardState(&keys);
    }
}

/// A root screen under the editor (C `empty_root`).
struct EmptyRoot;
impl Screen for EmptyRoot {
    fn layout(&mut self, _cx: &Cx, _doc: &mut Doc) {}
    fn header(&mut self, _cx: &Cx, info: &mut HeaderInfo) {
        info.title = "Test root".into();
    }
}
fn empty_root() -> ScreenRef {
    ScreenRef::new(None, EmptyRoot)
}

/// A screen whose action is `run` (C's navigation screens with `navigate`, `check_detached_leave`, `click_back`).
struct Navigation {
    run: Box<dyn FnMut()>,
}
impl Screen for Navigation {
    fn layout(&mut self, _cx: &Cx, _doc: &mut Doc) {}
    fn action(&mut self, _cx: &Cx, _action: i32, _arg: isize, _pt: POINT) {
        (self.run)();
    }
}
fn navigation(run: impl FnMut() + 'static) -> ScreenRef {
    ScreenRef::new(None, Navigation { run: Box::new(run) })
}
/// C `navigate`: pops the pane, which asks the editor to leave.
fn popper(pane: &Pane) -> ScreenRef {
    let pane = pane.clone();
    navigation(move || pane.pop())
}

// MARK: - Tests

#[test]
fn mail_wake_linked_form_add_edit_remove_enable_save_refill_reopen() {
    let mut f = WakeFixture::new();
    let mut s = open_form(&mut f, "s/+", 3);
    assert!(st(&s, |s, _| s.fresh[MW_READ] && s.fresh[MW_ACCOUNTS] && s.fresh[MW_PROJECTS]));
    assert!(!dirty(&s));
    act(&s, MW_ADD, 0);
    assert_eq!(rules(&s), 1);
    assert_eq!(st(&s, |s, _| s.draft.rules.at(0).get("account").int_or(0)), 7);
    edit(&s, 4, "Alert");
    assert!(dirty(&s));
    act(&s, MW_TOGGLE, 0);
    assert!(st(&s, |s, _| s.draft.rules.at(0).get("enabled").bool_is(false)));
    act(&s, MW_TOGGLE, 0);
    act(&s, MW_PICK, 0);
    assert_eq!(st(&s, |s, _| s.picker), 0);
    act(&s, MW_SELECT, 999);
    assert_eq!(st(&s, |s, _| s.picker), 0);
    act(&s, MW_SELECT, 7);
    assert_eq!(st(&s, |s, _| s.picker), -1);
    act(&s, MW_ADD, 0);
    assert_eq!(rules(&s), 2);
    act(&s, MW_REMOVE, 1);
    assert_eq!(rules(&s), 1);
    edit(&s, 1, "0");
    act(&s, MW_SAVE, 0);
    assert_eq!(f.calls(MW_WRITE), 0);
    assert!(st(&s, |s, _| s.errors[MW_WRITE].is_some()));
    edit(&s, 1, "10");
    f.state().responses[MW_WRITE] = SAVED.into();
    assert!(savable(&s));
    assert!(s.with(|s, cx| s.key(cx, 'S' as u32, true, false)).unwrap());
    act(&s, MW_SAVE, 0);
    f.pump(1);
    assert_eq!(f.calls(MW_WRITE), 1);
    {
        let w = f.state();
        assert_eq!(w.method.as_deref(), Some("PUT"));
        assert_eq!(w.url.as_deref(), Some("https://example.com/api/v1/sessions/s%2F%2B/mail-wake"));
        let body = w.body.as_ref().expect("a JSON body");
        assert_eq!(body.count(), 3);
        assert_eq!(body.get("rules").at(0).get("subject").str(), Some("Alert"));
    }
    assert!(!dirty(&s));
    assert_eq!(rule_str(&s, 0, "id").as_deref(), Some("server-id"));
    edit(&s, 4, "draft kept");
    s.with(|s, cx| s.refresh(cx));
    f.pump(3);
    assert_eq!(rule_str(&s, 0, "subject").as_deref(), Some("draft kept"));
    s.with(|s, cx| s.visible(cx, false));
    s.with(|s, cx| s.visible(cx, true));
    f.pump(3);
    assert_eq!(rule_str(&s, 0, "subject").as_deref(), Some("draft kept"));
    st(&s, |s, _| {
        s.draft.discard();
        s.fill_controls();
    });
    assert!(!dirty(&s));
    close_form(&s);
    f.state().responses[MW_READ] = SAVED.into();
    s = open_form(&mut f, "s/+", 3);
    assert_eq!(rule_str(&s, 0, "subject").as_deref(), Some("Alert"));
    close_form(&s);
}

#[test]
fn mail_wake_catalog_token_project_gating_and_unavailable_disabled_accounts() {
    let mut f = WakeFixture::new();
    f.f.set_permission("manage");
    let mut s = open_form(&mut f, "s", 0);
    assert!(!st(&s, |s, _| s.current()));
    assert!(!st(&s, |s, _| s.editable()));
    act(&s, MW_ADD, 0);
    act(&s, MW_SAVE, 0);
    assert_eq!(f.calls(MW_READ), 0);
    close_form(&s);
    f.f.set_permission("admin");
    with_store(|st| st.routes.truncate(1));
    s = open_form(&mut f, "s", 1);
    assert!(!st(&s, |s, _| s.editable()));
    assert!(st(&s, |s, _| s.errors[MW_ACCOUNTS].is_some() && s.errors[MW_PROJECTS].is_some()));
    close_form(&s);
    with_store(|st| st.routes = routes());
    f.state().responses[MW_PROJECTS] = "{\"projects\":[{\"repo\":\"other/repo\",\"mailToolsEnabled\":true}]}".into();
    s = open_form(&mut f, "s", 3);
    assert!(!st(&s, |s, _| s.fresh[MW_PROJECTS]));
    act(&s, MW_ADD, 0);
    assert_eq!(rules(&s), 0);
    {
        let mut w = f.state();
        w.responses[MW_READ] =
            "{\"rules\":[{\"id\":\"old\",\"account\":999,\"enabled\":false,\"subject\":\"keep\"}],\"perHour\":30,\"maxTurns\":10}".into();
        w.responses[MW_PROJECTS] = "[{\"repo\":\"o/r\",\"mailToolsEnabled\":false}]".into();
    }
    s.with(|s, cx| s.refresh(cx));
    f.pump(3);
    assert_eq!(st(&s, |s, _| s.tools), 0);
    act(&s, MW_TOGGLE, 0);
    assert!(st(&s, |s, _| s.draft.rules.at(0).get("enabled").bool_is(false)));
    edit(&s, 4, "editable disabled mailbox");
    assert!(dirty(&s));
    f.state().responses[MW_WRITE] = "{\"rules\":[{\"id\":\"old\",\"account\":999,\"enabled\":false,\"to\":\"\",\"from\":\"\",\"subject\":\"editable disabled mailbox\"}],\"perHour\":30,\"maxTurns\":10}".into();
    act(&s, MW_SAVE, 0);
    f.pump(1);
    assert!(!dirty(&s));
    close_form(&s);
}

#[test]
fn mail_wake_independent_errors_and_route_cooldowns_survive_refresh_reopen() {
    let mut f = WakeFixture::new();
    let mut s = open_form(&mut f, "s", 3);
    act(&s, MW_ADD, 0);
    edit(&s, 4, "local");
    {
        let mut w = f.state();
        w.status[MW_ACCOUNTS] = 429;
        w.retry[MW_ACCOUNTS] = Some("120".into());
        w.status[MW_PROJECTS] = 503;
        w.retry[MW_PROJECTS] = Some("60".into());
        w.status[MW_READ] = 500;
    }
    s.with(|s, cx| s.refresh(cx));
    f.pump(3);
    assert!(st(&s, |s, _| s.errors[MW_READ].is_some() && s.errors[MW_ACCOUNTS].is_some() && s.errors[MW_PROJECTS].is_some()));
    assert!(!savable(&s));
    let (account_deadline, project_deadline) = st(&s, |s, _| (s.deadline(MW_ACCOUNTS), s.deadline(MW_PROJECTS)));
    assert!(account_deadline > now());
    assert!(project_deadline > now());
    f.state().status[MW_READ] = 200;
    act(&s, MW_RETRY, 0);
    f.pump(1);
    assert!(st(&s, |s, _| s.errors[MW_READ].is_none()));
    assert!(st(&s, |s, _| s.errors[MW_ACCOUNTS].is_some() && s.errors[MW_PROJECTS].is_some()));
    assert_eq!(st(&s, |s, _| s.deadline(MW_ACCOUNTS)), account_deadline);
    assert_eq!(st(&s, |s, _| s.deadline(MW_PROJECTS)), project_deadline);
    assert_eq!(rule_str(&s, 0, "subject").as_deref(), Some("local"));
    close_form(&s);
    s = open_form(&mut f, "other", 1);
    assert_eq!(f.calls(MW_ACCOUNTS), 2);
    assert_eq!(f.calls(MW_PROJECTS), 2);
    close_form(&s);
}

#[test]
fn mail_wake_refusal_and_uncertain_save_preserve_drafts_without_duplicate_writes() {
    let mut f = WakeFixture::new();
    let mut s = open_form(&mut f, "s", 3);
    act(&s, MW_ADD, 0);
    edit(&s, 4, "draft");
    f.state().status[MW_WRITE] = 400;
    act(&s, MW_SAVE, 0);
    f.pump(1);
    assert!(dirty(&s));
    assert!(!uncertain(&s));
    act(&s, MW_RETRY, 0);
    f.pump(3);
    assert!(savable(&s));
    {
        let mut w = f.state();
        w.status[MW_WRITE] = 200;
        w.fail_write = true;
    }
    act(&s, MW_SAVE, 0);
    f.pump(1);
    assert!(uncertain(&s));
    assert!(dirty(&s));
    act(&s, MW_SAVE, 0);
    assert_eq!(f.calls(MW_WRITE), 2);
    act(&s, MW_RETRY, 0);
    f.pump(3);
    assert!(!savable(&s));
    assert_eq!(rule_str(&s, 0, "subject").as_deref(), Some("draft"));
    close_form(&s);
    s = open_form(&mut f, "s", 3);
    act(&s, MW_ADD, 0);
    act(&s, MW_SAVE, 0);
    assert_eq!(f.calls(MW_WRITE), 2);
    close_form(&s);
}

#[test]
fn mail_wake_cancelled_write_finalizer_survives_teardown_and_blocks_reopened_writes() {
    let mut f = WakeFixture::new();
    let mut s = open_form(&mut f, "s", 3);
    act(&s, MW_ADD, 0);
    edit(&s, 4, "draft");
    {
        let mut w = f.state();
        w.block[MW_WRITE] = true;
        w.responses[MW_WRITE] = SAVED.into();
    }
    act(&s, MW_SAVE, 0);
    assert!(f.w.entered[MW_WRITE].wait(10000));
    close_form(&s);
    s = open_form(&mut f, "s", 2);
    assert!(entry(&s, MW_WRITE).get("pending").bool_is(true));
    act(&s, MW_SAVE, 0);
    assert_eq!(f.calls(MW_WRITE), 1);
    f.w.release[MW_WRITE].set();
    f.pump(1);
    assert!(uncertain(&s));
    assert!(!entry(&s, MW_WRITE).get("pending").bool_is(true));
    act(&s, MW_RETRY, 0);
    f.pump(3);
    assert!(st(&s, |s, _| s.fresh[MW_READ]));
    assert!(!savable(&s));
    close_form(&s);
}

#[test]
fn mail_wake_hidden_wrong_session_and_changed_device_reads_are_dropped() {
    let mut f = WakeFixture::new();
    {
        let mut w = f.state();
        w.block[MW_READ] = true;
        w.block[MW_ACCOUNTS] = true;
        w.block[MW_PROJECTS] = true;
    }
    let mut s = open_form(&mut f, "old", 0);
    for entered in &f.w.entered[..MW_WRITE] {
        assert!(entered.wait(10000));
    }
    s.with(|s, cx| s.visible(cx, false));
    for i in 0..MW_WRITE {
        f.state().block[i] = false;
        f.w.release[i].set();
    }
    f.pump(3);
    assert!(st(&s, |s, _| s.draft.rules.is_null() && s.accounts.accounts.is_empty() && s.tools == -1));
    close_form(&s);
    s = open_form(&mut f, "new", 3);
    assert!(st(&s, |s, _| s.fresh[MW_READ]));
    f.state().responses[MW_READ] = "{\"sessionId\":\"old\",\"rules\":[]}".into();
    s.with(|s, cx| s.refresh(cx));
    f.pump(3);
    assert!(!st(&s, |s, _| s.fresh[MW_READ]));
    assert!(st(&s, |s, _| s.errors[MW_READ].is_some()));
    {
        let mut w = f.state();
        w.responses[MW_READ] = EMPTY.into();
        w.block[MW_ACCOUNTS] = true;
    }
    f.w.entered[MW_ACCOUNTS].reset();
    f.w.release[MW_ACCOUNTS].reset();
    s.with(|s, cx| s.refresh(cx));
    assert!(f.w.entered[MW_ACCOUNTS].wait(10000));
    f.pump(2);
    f.f.set_permission("manage");
    f.w.release[MW_ACCOUNTS].set();
    f.pump(1);
    assert!(!st(&s, |s, _| s.current()));
    assert!(!savable(&s));
    close_form(&s);
}

#[test]
fn mail_wake_put_cooldown_and_cancelled_read_retry_after_survive_reopening() {
    let mut f = WakeFixture::new();
    let mut s = open_form(&mut f, "s", 3);
    act(&s, MW_ADD, 0);
    {
        let mut w = f.state();
        w.status[MW_WRITE] = 429;
        w.retry[MW_WRITE] = Some("120".into());
    }
    act(&s, MW_SAVE, 0);
    f.pump(1);
    let deadline = st(&s, |s, _| s.deadline(MW_WRITE));
    assert!(deadline > now());
    act(&s, MW_RETRY, 0);
    f.pump(3);
    act(&s, MW_SAVE, 0);
    assert_eq!(f.calls(MW_WRITE), 1);
    close_form(&s);
    s = open_form(&mut f, "s", 3);
    act(&s, MW_ADD, 0);
    act(&s, MW_SAVE, 0);
    assert_eq!(f.calls(MW_WRITE), 1);
    assert_eq!(st(&s, |s, _| s.deadline(MW_WRITE)), deadline);
    {
        let mut w = f.state();
        w.block[MW_ACCOUNTS] = true;
        w.status[MW_ACCOUNTS] = 429;
        w.retry[MW_ACCOUNTS] = Some("180".into());
    }
    act(&s, MW_RETRY, 0);
    assert!(f.w.entered[MW_ACCOUNTS].wait(10000));
    f.pump(2);
    close_form(&s);
    f.w.release[MW_ACCOUNTS].set();
    f.pump(1);
    s = open_form(&mut f, "s", 2);
    assert!(st(&s, |s, _| s.deadline(MW_ACCOUNTS)) > deadline);
    assert_eq!(f.calls(MW_ACCOUNTS), 4);
    close_form(&s);
}

#[test]
fn mail_wake_malformed_prerequisites_and_wrong_saved_contents_preserve_draft() {
    let mut f = WakeFixture::new();
    let s = open_form(&mut f, "s", 3);
    act(&s, MW_ADD, 0);
    edit(&s, 4, "keep");
    {
        let mut w = f.state();
        w.responses[MW_ACCOUNTS] = "{\"accounts\":[{\"id\":999}],\"providers\":[]}".into();
        w.responses[MW_PROJECTS] = "{\"projects\":[{\"repo\":\"other\",\"mailToolsEnabled\":true}]}".into();
    }
    act(&s, MW_RETRY, 0);
    f.pump(3);
    assert!(!st(&s, |s, _| s.fresh[MW_ACCOUNTS]));
    assert!(!st(&s, |s, _| s.fresh[MW_PROJECTS]));
    assert!(st(&s, |s, _| s.errors[MW_ACCOUNTS].is_some() && s.errors[MW_PROJECTS].is_some()));
    assert!(!savable(&s));
    assert_eq!(rule_str(&s, 0, "subject").as_deref(), Some("keep"));
    {
        let mut w = f.state();
        w.responses[MW_ACCOUNTS] = ACCOUNTS.into();
        w.responses[MW_PROJECTS] = "[{\"repo\":\"o/r\",\"mailToolsEnabled\":true}]".into();
    }
    act(&s, MW_RETRY, 0);
    f.pump(3);
    assert!(savable(&s));
    // A success with another record's contents is an uncertain outcome, even without an identity field.
    f.state().responses[MW_WRITE] = EMPTY.into();
    act(&s, MW_SAVE, 0);
    f.pump(1);
    assert!(dirty(&s));
    assert!(uncertain(&s));
    close_form(&s);
}

#[test]
fn mail_wake_late_old_server_401_cannot_invalidate_the_replacement_connection() {
    let mut f = WakeFixture::new();
    let s = open_form(&mut f, "s", 3);
    {
        let mut w = f.state();
        for i in 0..MW_WRITE {
            w.block[i] = true;
            w.status[i] = 401;
        }
    }
    act(&s, MW_RETRY, 0);
    for entered in &f.w.entered[..MW_WRITE] {
        assert!(entered.wait(10000));
    }
    let address = ServerAddress::parse("https://other.example.com").expect("parses");
    let other = Arc::new(ApiClient::new(&address, "brm_bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb").expect("a valid token"));
    let replacement = other.clone();
    with_store(|st| st.client = Some(replacement));
    for release in &f.w.release[..MW_WRITE] {
        release.set();
    }
    f.pump(3);
    assert!(with_store(|st| st.client.as_ref().is_some_and(|c| Arc::ptr_eq(c, &other))));
    assert!(with_store(|st| st.has_device));
    assert!(!st(&s, |s, _| s.current()));
    assert!(!savable(&s));
    close_form(&s);
    let fixture = f.f.client.clone();
    with_store(|st| st.client = Some(fixture));
}

#[test]
fn mail_wake_nested_close_preserves_the_original_confirmation_owner() {
    let mut f = WakeFixture::new();
    for answer in [IDCANCEL, IDOK] {
        for retire in [false, true] {
            let s = open_form(&mut f, "nested", 3);
            let pane = f.pane();
            pane.push(empty_root());
            pane.push(s.clone());
            f.pump(3);
            edit(&s, 0, "31");
            let control = field(&s, 0);
            let nav = popper(&pane);
            let (inner_pane, inner) = (pane.clone(), s.clone());
            let during = Box::new(move || {
                // Skipped: `CHECK(!pane_can_leave(pane))`, `CHECK(s->modal)` and the draft check. The editor is
                // running its guard, so the Rust pane answers for it (a busy screen is the one navigating) and its
                // state cannot be borrowed until the guard returns.
                assert!(is_window(control));
                if retire {
                    inner_pane.set_root(None);
                    // C `s->retired`: the destroy waits for the guard that opened the dialog.
                    assert!(!inner.is_live());
                    assert!(is_window(control));
                }
            });
            modal_answer(&nav, 0, 0, answer.0, Some(during));
            if retire {
                assert_eq!(pane.depth(), 0);
                assert!(!is_window(control));
            } else if answer == IDOK {
                assert_eq!(pane.depth(), 1);
                assert!(!is_window(control));
            } else {
                assert_eq!(pane.depth(), 2);
                assert!(dirty(&s));
                assert!(!st(&s, |s, _| s.modal));
                assert!(is_window(control));
                assert_eq!(st(&s, |s, _| s.draft.caps[0].clone()), "31");
            }
            pane.set_root(None);
        }
    }
}

#[test]
fn mail_wake_back_cancellation_and_explicit_discard_guard_stacked_navigation() {
    let mut f = WakeFixture::new();
    let s = open_form(&mut f, "s", 3);
    let pane = f.pane();
    pane.push(empty_root());
    pane.push(s.clone());
    f.pump(3);
    act(&s, MW_ADD, 0);
    edit(&s, 4, "draft");
    let nav = popper(&pane);
    modal_answer(&nav, 0, 0, IDCANCEL.0, None);
    assert_eq!(pane.depth(), 2);
    assert!(dirty(&s));
    modal_answer(&s, MW_DISCARD, 0, IDCANCEL.0, None);
    assert!(dirty(&s));
    modal_answer(&s, MW_DISCARD, 0, IDOK.0, None);
    assert!(!dirty(&s));
    assert_eq!(rules(&s), 0);
    act(&s, MW_ADD, 0);
    modal_answer(&nav, 0, 0, IDOK.0, None);
    assert_eq!(pane.depth(), 1);
    pane.set_root(None);
}

#[test]
fn mail_wake_explicit_reconciliation_and_modal_retirement_drop_later_completions() {
    let mut f = WakeFixture::new();
    let s = open_form(&mut f, "s", 3);
    act(&s, MW_ADD, 0);
    edit(&s, 4, "draft");
    f.state().responses[MW_WRITE] = "{\"sessionId\":\"other\",\"rules\":[]}".into();
    act(&s, MW_SAVE, 0);
    f.pump(1);
    assert!(dirty(&s));
    assert!(uncertain(&s));
    act(&s, MW_RETRY, 0);
    f.pump(3);
    modal_answer(&s, MW_RECONCILE, 0, IDCANCEL.0, None);
    assert!(dirty(&s));
    modal_answer(&s, MW_RECONCILE, 0, IDOK.0, None);
    assert!(!dirty(&s));
    assert!(!uncertain(&s));
    assert_eq!(f.calls(MW_WRITE), 1);
    act(&s, MW_ADD, 0);
    f.state().block[MW_ACCOUNTS] = true;
    act(&s, MW_RETRY, 0);
    assert!(f.w.entered[MW_ACCOUNTS].wait(10000));
    f.pump(2);
    let retiring = s.clone();
    modal_answer(&s, MW_DISCARD, 0, IDOK.0, Some(Box::new(move || close_form(&retiring))));
    assert!(!s.is_live());
    f.w.release[MW_ACCOUNTS].set();
    f.pump(1);
}

#[test]
fn main_window_pre_close_guard_includes_unsaved_detached_mail_wake_drafts() {
    let f = WakeFixture::new();
    let pane = detached::open(empty_root(), None, false).expect("a detached window");
    let s = mail_wake::new(&session("detached"));
    pane.push(s.clone());
    f.pump(3);
    act(&s, MW_ADD, 0);
    edit(&s, 4, "detached draft");
    let result = Rc::new(Cell::new(None));
    let got = result.clone();
    let nav = navigation(move || got.set(Some(detached::can_leave_all())));
    modal_answer(&nav, 0, 0, IDCANCEL.0, None);
    assert_eq!(result.get(), Some(false));
    assert!(dirty(&s));
    assert_eq!(pane.depth(), 2);
    modal_answer(&nav, 0, 0, IDOK.0, None);
    assert_eq!(result.get(), Some(true));
    assert!(!dirty(&s));
    detached::close_all();
}

#[test]
fn pane_back_mouse_action_survives_modal_owner_destruction() {
    let mut f = WakeFixture::new();
    let s = open_form(&mut f, "s", 3);
    let pane = f.pane();
    pane.push(empty_root());
    pane.push(s.clone());
    f.pump(3);
    act(&s, MW_ADD, 0);
    edit(&s, 4, "draft");
    let hwnd = pane.hwnd();
    // SAFETY: painting our own window now, so the header's back button has its place (C `UpdateWindow`).
    unsafe {
        let _ = RedrawWindow(Some(hwnd), None, None, RDW_INVALIDATE | RDW_UPDATENOW);
    }
    let clicked = pane.clone();
    let nav = navigation(move || {
        let content = clicked.content_rect();
        let at = LPARAM(((content.top / 2) << 16 | (px(34) & 0xffff)) as isize);
        // SAFETY: mouse messages to our own pane.
        unsafe {
            SendMessageW(hwnd, WM_LBUTTONDOWN, Some(WPARAM(0)), Some(at));
            SendMessageW(hwnd, WM_LBUTTONUP, Some(WPARAM(0)), Some(at));
        }
    });
    let retiring = pane.clone();
    modal_answer(&nav, 0, 0, IDOK.0, Some(Box::new(move || retiring.destroy())));
    assert!(!is_window(hwnd));
    f.f.pane = None;
}

#[test]
fn mail_wake_reconciliation_requires_a_read_after_another_editor_write() {
    let mut f = WakeFixture::new();
    let a = open_form(&mut f, "s", 3);
    let b = open_form(&mut f, "s", 3);
    edit(&a, 0, "31");
    edit(&b, 1, "11");
    assert!(st(&b, |s, _| s.read_current()));
    f.state().fail_write = true;
    act(&a, MW_SAVE, 0);
    f.pump(1);
    assert!(st(&b, |s, _| s.fresh[MW_READ]));
    assert!(!st(&b, |s, _| s.read_current()));
    act(&b, MW_RECONCILE, 0);
    assert!(uncertain(&b));
    assert!(dirty(&b));
    assert!(!savable(&b));
    f.state().responses[MW_READ] = "{\"rules\":[],\"perHour\":31,\"maxTurns\":10}".into();
    act(&b, MW_RETRY, 0);
    f.pump(3);
    assert!(st(&b, |s, _| s.read_current()));
    modal_answer(&b, MW_RECONCILE, 0, IDOK.0, None);
    assert!(!uncertain(&b));
    assert_eq!(st(&b, |s, _| s.draft.caps.clone()), ["31".to_string(), "10".to_string()]);
    assert!(!dirty(&b));
    assert_eq!(f.calls(MW_WRITE), 1);
    close_form(&a);
    close_form(&b);
}

#[test]
fn mail_wake_stale_drafts_cannot_save_after_another_editor_writes_or_reconciles() {
    let mut f = WakeFixture::new();
    let a = open_form(&mut f, "s", 3);
    let b = open_form(&mut f, "s", 3);
    let c = open_form(&mut f, "s", 3);
    edit(&a, 0, "31");
    edit(&b, 1, "11");
    edit(&c, 1, "12");
    f.state().responses[MW_WRITE] = "{\"rules\":[],\"perHour\":31,\"maxTurns\":10}".into();
    act(&a, MW_SAVE, 0);
    f.pump(1);
    assert!(!dirty(&a));
    assert!(!savable(&b));
    act(&b, MW_SAVE, 0);
    assert_eq!(f.calls(MW_WRITE), 1);
    {
        let mut w = f.state();
        w.responses[MW_READ] = w.responses[MW_WRITE].clone();
    }
    act(&b, MW_RETRY, 0);
    f.pump(3);
    assert!(st(&b, |s, _| s.read_current()));
    assert_eq!(st(&b, |s, _| s.draft.caps[0].clone()), "30");
    assert!(!savable(&b));
    act(&b, MW_SAVE, 0);
    assert_eq!(f.calls(MW_WRITE), 1);
    modal_answer(&b, MW_RECONCILE, 0, IDOK.0, None);
    assert_eq!(st(&b, |s, _| s.draft.caps[0].clone()), "31");
    edit(&b, 1, "11");
    assert!(savable(&b));
    f.state().fail_write = true;
    act(&b, MW_SAVE, 0);
    f.pump(1);
    f.state().responses[MW_READ] = "{\"rules\":[],\"perHour\":31,\"maxTurns\":11}".into();
    act(&a, MW_RETRY, 0);
    f.pump(3);
    modal_answer(&a, MW_RECONCILE, 0, IDOK.0, None);
    assert!(!uncertain(&c));
    assert!(!savable(&c));
    act(&c, MW_SAVE, 0);
    assert_eq!(f.calls(MW_WRITE), 2);
    close_form(&a);
    close_form(&b);
    close_form(&c);
}

/// C `discard_action`: the action of the pane's laid-out "Discard changes" button (0 while disabled).
fn discard_action(pane: &Pane) -> i32 {
    pane.with_doc(|d| d.items.iter().find(|i| i.text.as_deref() == Some("Discard changes")).map(|i| i.action))
        .expect("a Discard changes button")
}

#[test]
fn mail_wake_typing_and_reverting_update_the_retained_discard_action() {
    let mut f = WakeFixture::new();
    f.state().responses[MW_READ] = SAVED.into();
    let s = open_form(&mut f, "s", 3);
    let pane = f.pane();
    pane.push(s.clone());
    f.pump(3);
    pane.layout_now();
    assert_eq!(discard_action(&pane), 0);
    for (i, text, expected) in [(0, "31", MW_DISCARD), (0, "30", 0), (4, "changed", MW_DISCARD), (4, "Alert", 0)] {
        edit(&s, i, text);
        pane.layout_now();
        assert_eq!(discard_action(&pane), expected);
    }
    pane.set_root(None);
}

/// Twenty rules on a 900x500 pane: most fields are below the view.
fn tall_form(f: &mut WakeFixture) -> (ScreenRef, Pane) {
    let s = open_form(f, "s", 3);
    for _ in 0..MAIL_WAKE_LIMIT {
        act(&s, MW_ADD, 0);
    }
    let pane = f.pane();
    pane.push(s.clone());
    f.pump(3);
    pane.set_bounds(&RECT { left: 0, top: 0, right: 900, bottom: 500 });
    pane.layout_now();
    (s, pane)
}

#[test]
fn mail_wake_tab_reaches_hidden_fields_after_scrolling_during_save() {
    let mut f = WakeFixture::new();
    let (s, pane) = tall_form(&mut f);
    let body = st(&s, |s, _| s.draft.body(Some(&s.accounts), s.tools));
    let body = body.expect("a valid body");
    f.state().responses[MW_WRITE] = body.serialize(true);
    f.state().block[MW_WRITE] = true;
    act(&s, MW_SAVE, 0);
    assert!(f.w.entered[MW_WRITE].wait(10000));
    pane.layout_now();
    let (first, last) = (field(&s, 0), field(&s, MW_FIELDS - 1));
    // SAFETY: plain queries.
    assert!(!unsafe { IsWindowEnabled(first) }.as_bool());
    let top = st(&s, |s, _| s.rects[MW_FIELDS - 1].top);
    pane.scroll_to(top);
    pane.layout_now();
    assert!(!visible(first));
    f.w.release[MW_WRITE].set();
    f.pump(1);
    pane.layout_now();
    assert!(!dirty(&s));
    // SAFETY: as above.
    assert!(unsafe { IsWindowEnabled(first) }.as_bool());
    // SAFETY: focusing our own Edit.
    unsafe {
        let _ = SetFocus(Some(last));
    }
    send_tab(last);
    assert_eq!(focus(), first);
    assert!(visible(first));
    shift_tab(first);
    assert_eq!(focus(), last);
    assert!(visible(last));
    pane.set_root(None);
}

#[test]
fn mail_wake_tab_and_shift_tab_reveal_offscreen_fields_and_wrap() {
    let mut f = WakeFixture::new();
    let (s, pane) = tall_form(&mut f);
    let fields: Vec<HWND> = (0..MW_FIELDS).map(|i| field(&s, i)).collect();
    assert!(st(&s, |s, _| s.laid[MW_FIELDS - 1]));
    assert!(!visible(fields[MW_FIELDS - 1]));
    // SAFETY: focusing our own Edit.
    unsafe {
        let _ = SetFocus(Some(fields[0]));
    }
    for i in 1..MW_FIELDS {
        send_tab(fields[i - 1]);
        assert_eq!(focus(), fields[i], "field {i}");
        assert!(visible(fields[i]), "field {i}");
    }
    assert!(pane.scroll_y() > 0);
    send_tab(fields[MW_FIELDS - 1]);
    assert_eq!(focus(), fields[0]);
    assert!(visible(fields[0]));
    shift_tab(fields[0]);
    assert_eq!(focus(), fields[MW_FIELDS - 1]);
    assert!(visible(fields[MW_FIELDS - 1]));
    pane.set_root(None);
}
