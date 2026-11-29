//! Port of tests/app_webhook_tests.c: a session's webhook form loads, saves and reopens its caps, rejects invalid
//! ones, and its leave confirmation survives the stack being torn down while it is up.

use crate::doc::Doc;
use crate::screens::webhook::internal::{F_MAX_TURNS, F_PER_HOUR, ID_FIELD};
use crate::screens::webhook::{self, WebhookForm, edit_text};
use crate::screens::{Cx, Screen, ScreenRef};
use crate::testing::{ScreenFixture, modal_answer};
use briareus_core::json::Json;
use briareus_core::models::{Route, Session};
use std::cell::Cell;
use std::rc::Rc;
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::UI::WindowsAndMessaging::{EN_CHANGE, IDCANCEL, IDOK, IsWindow, SetWindowTextW};
use windows::core::PCWSTR;

const UNLIMITED: &str = "{\"armed\":true,\"perHour\":30,\"maxTurns\":0,\"instructions\":false,\"sshUnattended\":true}";

fn routes() -> Vec<Route> {
    vec![
        Route { method: "GET".into(), path: "/sessions/{sessionId}/webhook".into(), access: "admin".into() },
        Route { method: "PUT".into(), path: "/sessions/{sessionId}/webhook".into(), access: "admin".into() },
    ]
}

fn open_form(f: &mut ScreenFixture) -> ScreenRef {
    let session = Session { raw: Json::parse_str("{\"id\":\"hook-test\"}").unwrap() };
    let s = webhook::new(&session);
    match f.pane.clone() {
        None => {
            f.mount(&s);
        }
        Some(pane) => s.set_pane(Some(&pane)),
    }
    s.with(|s, cx| s.visible(cx, true)).unwrap();
    f.pump(1);
    s
}

fn form<R>(s: &ScreenRef, f: impl FnOnce(&mut WebhookForm, &Cx) -> R) -> R {
    s.with_as::<WebhookForm, _>(f).expect("the form is not busy")
}

fn edit(s: &ScreenRef, field: usize) -> HWND {
    form(s, |w, _| w.edits[field]).expect("the field exists")
}

fn set_text(hwnd: HWND, text: &str) {
    let w = briareus_core::strutil::utf8_to_wide(text);
    // SAFETY: `w` is NUL-terminated and lives for the call.
    unsafe {
        let _ = SetWindowTextW(hwnd, PCWSTR(w.as_ptr()));
    }
}

fn is_window(hwnd: HWND) -> bool {
    // SAFETY: a plain query.
    unsafe { IsWindow(Some(hwnd)) }.as_bool()
}

fn save(s: &ScreenRef) {
    form(s, |w, cx| w.save(cx));
}

#[test]
fn webhook_form_loads_saves_and_reopens_unlimited_turns() {
    let mut f = ScreenFixture::new(routes());
    f.state().read_response = Some(UNLIMITED.into());
    f.state().write_response = Some(UNLIMITED.into());
    let s = open_form(&mut f);
    let max = edit(&s, F_MAX_TURNS);
    assert_eq!(edit_text(Some(max)), "0");
    set_text(max, "1000");
    set_text(max, "0");
    s.with(|s, cx| s.command(cx, ID_FIELD + F_MAX_TURNS as i32, EN_CHANGE as i32, max)).unwrap();
    assert!(form(&s, |w, _| w.dirty));
    save(&s);
    f.pump(1);
    assert_eq!(f.writes(), 1);
    {
        let st = f.state();
        assert_eq!(st.method.as_deref(), Some("PUT"));
        assert_eq!(st.url.as_deref(), Some("https://example.com/api/v1/sessions/hook-test/webhook"));
        let body = st.body.as_ref().unwrap();
        assert_eq!(body.get("maxTurns").int_or(-1), 0);
        assert_eq!(body.get("perHour").int_or(-1), 30);
        assert!(body.get("sshUnattended").bool_is(true));
    }
    assert!(!form(&s, |w, _| w.dirty));
    assert!(!form(&s, |w, _| w.busy));
    assert_eq!(edit_text(Some(max)), "0");
    s.destroy();
    let s = open_form(&mut f);
    assert_eq!(edit_text(Some(edit(&s, F_MAX_TURNS))), "0");
    s.destroy();
}

#[test]
fn new_webhook_form_keeps_defaults_and_rejects_invalid_saves() {
    let mut f = ScreenFixture::new(routes());
    f.state().read_response = Some("{}".into());
    f.state().write_response = Some(UNLIMITED.into());
    let s = open_form(&mut f);
    assert_eq!(edit_text(Some(edit(&s, F_PER_HOUR))), "30");
    let max = edit(&s, F_MAX_TURNS);
    assert_eq!(edit_text(Some(max)), "10");
    set_text(max, "-1");
    save(&s);
    assert_eq!(f.writes(), 0);
    assert!(!form(&s, |w, _| w.busy));
    set_text(max, "bad");
    save(&s);
    assert_eq!(f.writes(), 0);
    set_text(max, "0");
    save(&s);
    f.pump(1);
    assert_eq!(f.writes(), 1);
    assert_eq!(f.state().body.as_ref().unwrap().get("maxTurns").int_or(-1), 0);
    s.destroy();
}

/// The screen that navigates: its action asks the form's leave guard, as `check_leave` does.
struct Navigation {
    form: ScreenRef,
    result: Rc<Cell<Option<bool>>>,
}
impl Screen for Navigation {
    fn layout(&mut self, _cx: &Cx, _doc: &mut Doc) {}
    fn action(&mut self, _cx: &Cx, _action: i32, _arg: isize, _pt: POINT) {
        self.result.set(self.form.with(|s, cx| s.can_leave(cx)));
    }
}

fn pushed_dirty_form(f: &mut ScreenFixture) -> ScreenRef {
    let s = open_form(f);
    f.pane.clone().unwrap().push(s.clone());
    f.pump(1);
    form(&s, |w, _| w.dirty = true);
    s
}

// Skipped from the C: `!pane_can_leave` while the confirmation is up. Here the form is busy inside its own guard, and
// the pane's guard treats a busy screen as the one navigating away; the C's `modal`/`retired` flags are the screen
// handle's deferred destroy, so they are not checked either, nor is the form's state while it is busy.
#[test]
fn webhook_nested_close_preserves_the_original_confirmation_owner() {
    let mut f = ScreenFixture::new(routes());
    f.state().read_response = Some(UNLIMITED.into());
    for answer in [IDCANCEL.0, IDOK.0] {
        for retire in [false, true] {
            let s = pushed_dirty_form(&mut f);
            let pane = f.pane.clone().unwrap();
            let edit = edit(&s, F_PER_HOUR);
            let result = Rc::new(Cell::new(None));
            let navigation = ScreenRef::new(None, Navigation { form: s.clone(), result: result.clone() });
            let during_pane = pane.clone();
            let during: Box<dyn FnOnce()> = Box::new(move || {
                assert!(is_window(edit));
                if retire {
                    during_pane.set_root(None);
                    assert!(is_window(edit));
                }
            });
            modal_answer(&navigation, 0, 0, answer, Some(during));
            if retire {
                assert_eq!(result.get(), Some(true));
                assert!(!is_window(edit));
            } else {
                assert_eq!(result.get(), Some(answer == IDOK.0));
                assert_eq!(form(&s, |w, _| w.dirty), answer == IDCANCEL.0);
                assert!(is_window(edit));
                pane.set_root(None);
            }
            assert!(pane.top().is_none());
        }
    }
}

#[test]
fn webhook_leave_confirmation_survives_stack_teardown() {
    let mut f = ScreenFixture::new(routes());
    f.state().read_response = Some(UNLIMITED.into());
    for answer in [IDCANCEL.0, IDOK.0] {
        let s = pushed_dirty_form(&mut f);
        let pane = f.pane.clone().unwrap();
        let result = Rc::new(Cell::new(None));
        let navigation = ScreenRef::new(None, Navigation { form: s.clone(), result: result.clone() });
        modal_answer(&navigation, 0, 0, IDCANCEL.0, None);
        assert_eq!(result.get(), Some(false));
        assert!(form(&s, |w, _| w.dirty));
        let edit = edit(&s, F_PER_HOUR);
        let during_pane = pane.clone();
        let retire: Box<dyn FnOnce()> = Box::new(move || {
            during_pane.set_root(None);
            assert!(is_window(edit));
        });
        modal_answer(&navigation, 0, 0, answer, Some(retire));
        assert_eq!(result.get(), Some(true));
        assert!(pane.top().is_none());
        assert!(!is_window(edit));
    }
}
