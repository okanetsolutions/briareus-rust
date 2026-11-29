//! Port of tests/app_mail_tests.c: mail settings gating, result currency, cancellation, the status poll's backoff and
//! the disconnect confirmation's lifetime.

use crate::screens::mail::internal::*;
use crate::screens::mail::{mail_settings_offered, mail_settings_result_current, mail_settings_retry_ms, mail_settings_screen_open};
use crate::store::{self, RequestOptions, with_store};
use crate::testing::{FIXTURE_TOKEN, ScreenFixture, modal_answer};
use briareus_core::api::{ApiClient, ServerAddress};
use briareus_core::json::Json;
use briareus_core::models::Route;
use briareus_core::strutil::utf8_to_wide;
use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{EN_CHANGE, IDCANCEL, IDOK, IsWindow, SetWindowTextW};
use windows::core::PCWSTR;

pub(super) fn routes(count: usize) -> Vec<Route> {
    let r = |m: &str, p: &str| Route { method: m.into(), path: p.into(), access: "admin".into() };
    let all = vec![
        r("GET", "/settings/mail/accounts"),
        r("POST", "/settings/mail/accounts/connect"),
        r("POST", "/settings/mail/accounts/connect/finish"),
        r("PUT", "/settings/mail/accounts/{id}"),
        r("DELETE", "/settings/mail/accounts/{id}"),
        r("POST", "/settings/mail/accounts/{id}/sync"),
    ];
    all.into_iter().take(count).collect()
}

fn setup(permission: &str, count: usize) {
    with_store(|s| {
        *s = store::Store::default();
        s.has_device = true;
        s.device.permission = permission.to_string();
        s.routes = routes(count);
    });
}

fn is_window(h: HWND) -> bool {
    // SAFETY: a plain query; a stale handle reads as false.
    unsafe { IsWindow(Some(h)) }.as_bool()
}

fn client(token: &str) -> Arc<ApiClient> {
    let address = ServerAddress::parse("https://example.com").expect("the address parses");
    Arc::new(ApiClient::new(&address, token).expect("the token is valid"))
}

#[test]
fn mail_navigation_and_each_write_require_deployed_routes_and_admin_permission() {
    let ops = ["settings_mail_accounts", "connect_mail_account", "finish_mail_account", "update_mail_account", "delete_mail_account", "sync_mail_account"];
    let permissions = ["read", "manage", "unknown", "admin"];
    for (p, permission) in permissions.iter().enumerate() {
        setup(permission, 6);
        assert_eq!(mail_settings_offered(), p == 3, "{permission}");
        for op in ops {
            assert_eq!(store::supports(op), p == 3, "{permission} {op}");
        }
    }
    setup("admin", 0);
    assert!(!mail_settings_offered()); // Older server.
    setup("admin", 1);
    assert!(mail_settings_offered());
    for op in &ops[1..] {
        assert!(!store::supports(op));
    }
    with_store(|s| *s = store::Store::default());
}

#[test]
fn mail_results_are_discarded_on_screen_connection_or_permission_changes() {
    setup("admin", 6);
    let (one, two) = (client(FIXTURE_TOKEN), client("brm_bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"));
    with_store(|s| s.client = Some(one.clone()));
    assert!(mail_settings_result_current(true, Some(&one)));
    // `r.cancelled` is not checked: cancelled requests are never delivered in Rust.
    assert!(!mail_settings_result_current(false, Some(&one))); // Screen left during sign-in/sync.
    with_store(|s| s.client = Some(two.clone()));
    assert!(!mail_settings_result_current(true, Some(&one))); // Pairing/server/account changed.
    with_store(|s| {
        s.client = Some(one.clone());
        s.device.permission = "manage".into();
    });
    assert!(!mail_settings_result_current(true, Some(&one)));
    with_store(|s| {
        s.device.permission = "admin".into();
        s.routes.clear();
    });
    assert!(!mail_settings_result_current(true, Some(&one)));
    assert!(!mail_settings_result_current(true, None));
    // The C's request_cancel slot bookkeeping is the RequestHandle's own; see the cancellation test.
    with_store(|s| *s = store::Store::default());
}

#[test]
fn cancelled_and_superseded_mail_requests_never_reach_the_retired_owner() {
    // No connection: refusals are posted to this thread, exercising real delivery/cancellation.
    let f = ScreenFixture::new(routes(6));
    with_store(|s| s.client = None);
    let (retired, replacement, tag) = (Rc::new(Cell::new(0)), Rc::new(Cell::new(0)), Rc::new(Cell::new(0)));
    let answered = |calls: &Rc<Cell<i32>>| {
        let (calls, tag) = (calls.clone(), tag.clone());
        move |r: store::Request| {
            calls.set(calls.get() + 1);
            tag.set(r.tag);
        }
    };
    let options = |tag| RequestOptions { tag, ..Default::default() };
    let first = store::call_with("settings_mail_accounts", Json::object(), 1000, options(7), answered(&retired));
    let second = store::call_with("finish_mail_account", Json::object(), 1000, options(7), answered(&retired));
    first.cancel();
    second.cancel();
    drop((first, second));
    let new_slot = Some(store::call_with("sync_mail_account", Json::object(), 1000, options(8), answered(&replacement)));
    f.pump(3);
    assert_eq!(retired.get(), 0);
    assert_eq!(replacement.get(), 1);
    assert_eq!(tag.get(), 8);
    assert!(!store::is_pending(&new_slot));
}

#[test]
fn mail_status_polling_is_conservative_and_respects_rate_limit_delays() {
    assert_eq!(mail_settings_retry_ms(0, -1.0), 10000);
    assert_eq!(mail_settings_retry_ms(1, -1.0), 10000);
    assert_eq!(mail_settings_retry_ms(2, -1.0), 20000);
    assert_eq!(mail_settings_retry_ms(3, -1.0), 40000);
    assert_eq!(mail_settings_retry_ms(4, -1.0), 60000);
    assert_eq!(mail_settings_retry_ms(100000, -1.0), 60000);
    assert_eq!(mail_settings_retry_ms(1, 90.5), 90500);
    assert_eq!(mail_settings_retry_ms(1, 0.1), 10000);
    assert_eq!(mail_settings_retry_ms(1, f64::NAN), 10000);
    assert_eq!(mail_settings_retry_ms(1, 1e100), i32::MAX);
}

#[test]
fn mail_disconnect_keeps_its_owner_through_nested_close_and_teardown() {
    for dirty in [false, true] {
        for answer in [IDCANCEL, IDOK] {
            for retire in [false, true] {
                let mut f = ScreenFixture::new(routes(6));
                f.state().read_response = Some("{\"accounts\":[{\"id\":7,\"provider\":\"gmail\",\"email\":\"one@example.com\",\"label\":\"Original\",\"status\":\"connected\"}],\"providers\":[\"gmail\"]}".into());
                let base = mail_settings_screen_open(7);
                let pane = f.mount(&base);
                pane.push(base.clone());
                f.pump(1);
                let state = |base: &crate::screens::ScreenRef| {
                    base.with_as(|s: &mut MailScreen, _| (s.loaded, s.accounts.accounts.len(), s.label_edit, s.dirty, s.modal)).unwrap()
                };
                let (loaded, count, edit, _, _) = state(&base);
                assert!(loaded);
                assert_eq!(count, 1);
                let edit = edit.expect("the label edit exists");
                assert!(is_window(edit));
                if dirty {
                    let text = utf8_to_wide("Draft");
                    // SAFETY: our fixture's own Edit; the text is NUL-terminated.
                    unsafe {
                        let _ = SetWindowTextW(edit, PCWSTR(text.as_ptr()));
                    }
                    base.with(|s, cx| s.command(cx, ID_MAIL_LABEL, EN_CHANGE as i32, edit));
                }
                assert_eq!(state(&base).3, dirty);
                let during_pane = pane.clone();
                let during: Box<dyn FnOnce()> = Box::new(move || {
                    // `!pane_can_leave(pane)` and `s->modal` are not checked: the screen is busy in its own dialog,
                    // so the pane cannot ask it and its state cannot be read until the action returns.
                    assert!(is_window(edit));
                    if retire {
                        during_pane.set_root(None);
                        assert!(during_pane.top().is_none());
                        assert!(is_window(edit));
                    }
                });
                modal_answer(&base, ACT_DELETE, 7, answer.0, Some(during));
                if retire {
                    assert!(pane.top().is_none());
                    assert!(!is_window(edit));
                    assert_eq!(f.writes(), 0);
                } else {
                    if answer == IDOK {
                        f.pump(2);
                        assert_eq!(f.writes(), 1);
                        assert_eq!(f.state().method.as_deref(), Some("DELETE"));
                        assert_eq!(f.state().url.as_deref(), Some("https://example.com/api/v1/settings/mail/accounts/7"));
                    } else {
                        assert_eq!(f.writes(), 0);
                        assert_eq!(state(&base).3, dirty);
                        assert_eq!(crate::screens::mail::view_edit_text(edit), if dirty { "Draft" } else { "Original" });
                    }
                    assert!(!state(&base).4);
                    assert!(is_window(edit));
                    pane.set_root(None);
                }
            }
        }
    }
}
