//! The screen harness's store-only parts (crate::testing): the fixture transport, its counters and blocking, pump and
//! the permission switch. The pane and document helpers wait on pane.rs and doc.rs.

use crate::doc::Doc;
use crate::screens::{Cx, Screen, ScreenKind, ScreenRef, placeholder};
use crate::store::{self, Request, with_store};
use crate::testing::{Event, ScreenFixture, draw, find, modal_answer};
use briareus_core::json::Json;
use briareus_core::models::Route;
use std::cell::RefCell;
use std::rc::Rc;
use windows::Win32::Foundation::POINT;
use windows::Win32::UI::WindowsAndMessaging::{IDCANCEL, IDOK, MB_OKCANCEL, MessageBoxW};
use windows::core::w;

fn routes() -> Vec<Route> {
    let r = |m: &str, p: &str, a: &str| Route { method: m.into(), path: p.into(), access: a.into() };
    vec![r("GET", "/sessions", "read"), r("POST", "/sessions", "manage")]
}

fn collect(into: &Rc<RefCell<Vec<Request>>>) -> impl FnOnce(Request) + 'static {
    let into = into.clone();
    move |req| into.borrow_mut().push(req)
}

#[test]
fn the_fixture_is_a_paired_admin_on_example_com() {
    let f = ScreenFixture::new(routes());
    assert!(store::connected());
    assert!(store::can_manage());
    assert!(store::supports("sessions") && store::supports("start_session"));
    assert!(with_store(|s| s.active && s.has_device && !s.hwnd.is_invalid()));
    f.set_permission("read");
    assert!(!store::supports("start_session"));
    drop(f);
    assert!(!store::connected());
}

#[test]
fn reads_and_writes_are_answered_counted_and_recorded() {
    let f = ScreenFixture::new(routes());
    let got = Rc::new(RefCell::new(Vec::new()));
    {
        let mut s = f.state();
        s.read_response = Some("{\"sessions\":[]}".into());
        s.write_status = 201;
        s.write_response = Some("{\"session\":{\"id\":\"s1\"}}".into());
    }
    let _read = store::call("sessions", Json::object(), 0, collect(&got));
    let mut body = Json::object();
    body.set_str("repo", Some("o/r"));
    body.set_str("prompt", Some("hi"));
    let _write = store::call("start_session", body, 0, collect(&got));
    f.pump(2);
    assert_eq!((f.reads(), f.writes()), (1, 1));
    let got = got.borrow();
    assert!(got.iter().all(|r| r.ok));
    let state = f.state();
    assert_eq!(state.method.as_deref(), Some("POST"));
    assert_eq!(state.url.as_deref(), Some("https://example.com/api/v1/sessions"));
    assert_eq!(state.body.as_ref().map(|b| b.get("prompt").str()), Some(Some("hi")));
}

#[test]
fn a_blocked_write_waits_for_resume_and_a_failed_write_is_uncertain() {
    let f = ScreenFixture::new(routes());
    let got = Rc::new(RefCell::new(Vec::new()));
    {
        let mut s = f.state();
        s.block_write = true;
        s.fail_write = true;
    }
    let mut body = Json::object();
    body.set_str("repo", Some("o/r"));
    let slot = Some(store::call("start_session", body, 0, collect(&got)));
    assert!(f.entered().wait(5000));
    assert_eq!(store::dispatch(), 0);
    assert!(store::is_pending(&slot));
    f.resume().set();
    f.pump(1);
    assert!(!store::is_pending(&slot));
    let got = got.borrow();
    assert!(!got[0].ok);
    assert!(got[0].outcome_unknown());
    assert_eq!(got[0].error_text(), "Fixture transport timeout");
    assert_eq!(f.writes(), 1);
}

#[test]
fn a_wrapped_transport_can_answer_per_url() {
    let f = ScreenFixture::new(routes());
    f.wrap_transport(|t, r| {
        if r.url.contains("/sessions") {
            t.state().read_status = 503;
        }
        t.round_trip(r)
    });
    let got = Rc::new(RefCell::new(Vec::new()));
    store::call("sessions", Json::object(), 0, collect(&got)).detach();
    f.pump(1);
    assert_eq!(got.borrow()[0].error.as_ref().map(|e| e.status), Some(503));
    assert_eq!(f.reads(), 1);
}

#[test]
fn events_are_manual_reset() {
    let e = Event::new();
    assert!(!e.wait(1));
    e.set();
    assert!(e.wait(1) && e.wait(1));
    e.reset();
    assert!(!e.is_set());
}

/// A screen whose action asks with a standard message box, as app_confirm does in tests.
struct Asks {
    answer: Rc<RefCell<i32>>,
}

impl Screen for Asks {
    fn layout(&mut self, _cx: &Cx, _doc: &mut Doc) {}
    fn action(&mut self, _cx: &Cx, _action: i32, _arg: isize, _pt: POINT) {
        // SAFETY: an ownerless message box with static strings.
        let id = unsafe { MessageBoxW(None, w!("Continue?"), w!("Harness"), MB_OKCANCEL) };
        *self.answer.borrow_mut() = id.0;
    }
}

#[test]
fn the_modal_driver_answers_a_dialog_and_runs_during_it() {
    for (answer, during) in [(IDCANCEL, false), (IDOK, true)] {
        let got = Rc::new(RefCell::new(0));
        let screen = ScreenRef::new(Some("asks"), Asks { answer: got.clone() });
        let ran = Rc::new(RefCell::new(false));
        let flag = ran.clone();
        let hook: Option<Box<dyn FnOnce()>> = during.then(|| Box::new(move || *flag.borrow_mut() = true) as Box<dyn FnOnce()>);
        modal_answer(&screen, 1, 0, answer.0, hook);
        assert_eq!(*got.borrow(), answer.0);
        assert_eq!(*ran.borrow(), during);
    }
}

#[test]
fn a_mounted_placeholder_draws_its_title() {
    let mut f = ScreenFixture::new(routes());
    let screen = placeholder(ScreenKind::Status, None);
    let _pane = f.mount(&screen);
    assert!(find(&draw(&screen), "Status").is_some());
}

#[test]
fn test_threads_run_on_a_desktop_of_their_own() {
    if std::env::var("BRIAREUS_TEST_DESKTOP").is_ok_and(|v| v == "0") {
        return;
    }
    assert!(crate::testing::headless(), "the tests' desktop could not be made");
    // This test thread was moved there before it made a window, and so are the threads it starts.
    use windows::Win32::System::Threading::GetCurrentThreadId;
    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetThreadDesktop(thread: u32) -> isize;
        fn OpenInputDesktop(flags: u32, inherit: i32, access: u32) -> isize;
        fn CloseDesktop(desktop: isize) -> i32;
    }
    // SAFETY: plain queries; the input desktop handle is closed below.
    unsafe {
        let mine = GetThreadDesktop(GetCurrentThreadId());
        let worker = std::thread::spawn(|| GetThreadDesktop(GetCurrentThreadId())).join().unwrap();
        assert_ne!(mine, 0);
        assert_eq!(mine, worker);
        let input = OpenInputDesktop(0, 0, 0x0001);
        if input != 0 {
            // Handles differ even for one desktop, so compare by name.
            assert_ne!(desktop_name(input), desktop_name(mine));
            CloseDesktop(input);
        }
    }
}

fn desktop_name(desktop: isize) -> String {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetUserObjectInformationW(object: isize, index: i32, info: *mut u16, length: u32, needed: *mut u32) -> i32;
    }
    let mut name = [0u16; 256];
    let mut needed = 0u32;
    // SAFETY: the buffer is valid for its byte length; UOI_NAME is 2.
    unsafe { GetUserObjectInformationW(desktop, 2, name.as_mut_ptr(), 512, &mut needed) };
    let end = name.iter().position(|&c| c == 0).unwrap_or(0);
    String::from_utf16_lossy(&name[..end])
}
