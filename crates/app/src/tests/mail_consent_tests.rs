//! Port of tests/app_mail_consent_tests.c: "Enable mail actions" asks the server for management access to the
//! selected account only, ordinary sign-in asks for nothing more, and both need an Admin token and the route.

use super::mail_tests::routes;
use crate::screens::ScreenRef;
use crate::screens::mail::{mail_settings_screen_new, mail_settings_screen_open};
use crate::store::with_store;
use crate::testing::{ScreenFixture, action, click, draw, find};

const ACCOUNTS: &str = "{\"accounts\":[{\"id\":7,\"provider\":\"gmail\",\"email\":\"one@example.com\",\"status\":\"connected\"}],\"providers\":[\"gmail\"]}";

fn setup(account: i32) -> (ScreenFixture, ScreenRef) {
    let mut f = ScreenFixture::new(routes(2));
    {
        let mut st = f.state();
        st.read_response = Some(ACCOUNTS.into());
        // A rejected exchange lets us inspect consent without launching a browser.
        st.write_status = 409;
    }
    let s = if account != 0 { mail_settings_screen_open(account) } else { mail_settings_screen_new() };
    f.mount(&s);
    s.with(|s, cx| s.visible(cx, true));
    f.pump(1);
    (f, s)
}

#[test]
fn mail_management_consent_sends_the_selected_account_and_cancels_hidden_results() {
    let (f, s) = setup(7);
    f.state().block_write = true;
    let doc = draw(&s);
    let i = find(&doc, "Enable mail actions").expect("the button is shown");
    let (act, arg) = (doc.items[i].action, doc.items[i].arg);
    assert_ne!(act, 0);
    action(&s, act, arg);
    assert!(f.entered().wait(10000));
    {
        let st = f.state();
        assert_eq!(st.writes, 1);
        assert_eq!(st.method.as_deref(), Some("POST"));
        assert_eq!(st.url.as_deref(), Some("https://example.com/api/v1/settings/mail/accounts/connect"));
        let body = st.body.as_ref().expect("a JSON body");
        assert_eq!(body.get("provider").str(), Some("gmail"));
        assert_eq!(body.get("accountId").int_or(0), 7);
        assert_eq!(body.get("access").str(), Some("manage"));
    }
    action(&s, act, arg);
    assert_eq!(f.writes(), 1);
    s.with(|s, cx| s.visible(cx, false));
    f.resume().set();
    f.pump(1);
    assert!(find(&draw(&s), "one@example.com").is_none());
    s.destroy();
}

#[test]
fn ordinary_mail_sign_in_does_not_request_additional_permissions() {
    for (i, label) in ["Sign in again", "Connect Gmail"].into_iter().enumerate() {
        let (f, s) = setup(if i == 0 { 7 } else { 0 });
        click(&s, label);
        f.pump(1);
        let st = f.state();
        assert_eq!(st.writes, 1);
        let body = st.body.as_ref().expect("a JSON body");
        assert_eq!(body.get("provider").str(), Some("gmail"));
        if i == 0 {
            assert_eq!(body.get("accountId").int_or(0), 7);
        } else {
            assert!(body.get("accountId").is_null());
        }
        assert!(body.get("access").is_null());
        drop(st);
        s.destroy();
    }
}

#[test]
fn mail_management_consent_requires_admin_permission_and_the_connect_route() {
    for missing_route in [false, true] {
        let (f, s) = setup(7);
        let doc = draw(&s);
        let i = find(&doc, "Enable mail actions").expect("the button is shown");
        let (act, arg) = (doc.items[i].action, doc.items[i].arg);
        if missing_route {
            with_store(|st| st.routes.truncate(1));
        } else {
            f.set_permission("read");
        }
        action(&s, act, arg);
        assert_eq!(f.writes(), 0);
        s.destroy();
    }
}
