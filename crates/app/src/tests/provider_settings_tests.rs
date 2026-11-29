//! Port of tests/app_provider_settings_tests.c.

use crate::pane::Pane;
use crate::screens::provider_settings::binary::{BINARIES, binary_title, mode_offered};
use crate::screens::provider_settings::fields::set_edit_text;
use crate::screens::provider_settings::internal::*;
use crate::screens::provider_settings::{self, FormScreen};
use crate::screens::{Cx, ScreenRef};
use crate::testing::ScreenFixture;
use briareus_core::json::Json;
use briareus_core::models::Route;
use briareus_core::strutil::wide_to_utf8;
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyMenu, GetMenuItemCount, GetMenuItemID, GetMenuState, GetMenuStringW, MF_BYPOSITION, MF_CHECKED,
};

fn routes() -> Vec<Route> {
    [
        ("GET", "/settings/providers", "admin"),
        ("GET", "/openapi.json", "read"),
        ("GET", "/settings/providers/{id}/status", "admin"),
        ("POST", "/settings/providers/{id}/login", "admin"),
        ("POST", "/settings/providers/test", "admin"),
        ("POST", "/settings/providers", "admin"),
        ("PUT", "/settings/providers/{id}", "admin"),
    ]
    .iter()
    .map(|(m, p, a)| Route { method: m.to_string(), path: p.to_string(), access: a.to_string() })
    .collect()
}

const CONNECTED: &str = r#"{"status":{"auth":{"loggedIn":true,"email":"one@example.com","checkedAt":"earlier"}}}"#;
const REREAD: &str = r#"{"status":{"auth":{"loggedIn":true,"email":"one@example.com","checkedAt":"later"}}}"#;
const OTHER: &str = r#"{"status":{"auth":{"loggedIn":true,"email":"two@example.com"}}}"#;
const LOGGED_OUT: &str = r#"{"status":{"auth":{"loggedIn":false}}}"#;
const IDS: [&str; 6] = ["claude", "codex", "grok", "opencode", "dsh", "qwen"];

struct Form {
    form: ScreenRef,
    _pane: Pane,
    fixture: ScreenFixture,
}

impl Form {
    fn with<R>(&self, f: impl FnOnce(&mut FormScreen, &Cx) -> R) -> R {
        self.form.with_as::<FormScreen, _>(f).expect("the form is not busy")
    }
    fn set_read(&self, body: &str) {
        self.fixture.state().read_response = Some(body.to_string());
    }
    /// Starts holding requests of one kind in the transport.
    fn block(&self, read: bool) {
        self.fixture.entered().reset();
        self.fixture.resume().reset();
        let mut st = self.fixture.state();
        if read {
            st.block_read = true;
        } else {
            st.block_write = true;
        }
    }
    #[track_caller]
    fn wait_entered(&self) {
        assert!(self.fixture.entered().wait(10000), "a held request entered the transport");
    }
    fn release(&self) {
        self.fixture.resume().set();
    }
    fn unblock(&self) {
        let mut st = self.fixture.state();
        st.block_read = false;
        st.block_write = false;
    }
}

fn setup(status: &str) -> Form {
    let mut fixture = ScreenFixture::new(routes());
    fixture.state().read_response = Some(status.to_string());
    // An unsupported scheme avoids launching a real browser in the linked harness.
    fixture.state().write_response = Some(r#"{"url":"fixture://device-login","deviceCode":"FIXTURE-CODE"}"#.to_string());
    let row = Json::parse_str(r#"{"id":7,"binary":"codex","label":"Fixture"}"#).unwrap();
    let form = provider_settings::new(Some(&row), None);
    let pane = fixture.mount(&form);
    let f = Form { form, _pane: pane, fixture };
    f.with(|s, cx| s.load_status(cx, false));
    f
}

fn cleanup(f: Form) {
    f.form.destroy();
    drop(f);
}

#[track_caller]
fn start(f: &Form) {
    f.with(|s, cx| s.login_start(cx));
    f.fixture.pump(1);
    assert_eq!(f.with(|s, _| s.device_code.clone()).as_deref(), Some("FIXTURE-CODE"));
}

#[track_caller]
fn poll(f: &Form, status: &str) {
    f.set_read(status);
    f.with(|s, cx| s.load_status(cx, false));
    f.fixture.pump(1);
}

fn device_code(f: &Form) -> Option<String> {
    f.with(|s, _| s.device_code.clone())
}

fn email(f: &Form) -> Option<String> {
    f.with(|s, _| s.status.as_ref().and_then(|st| st.get("auth").get("email").dup_str()))
}

#[test]
fn provider_re_login_retains_code_until_account_changes() {
    let f = setup(CONNECTED);
    f.fixture.pump(1);
    start(&f);
    poll(&f, REREAD);
    assert_eq!(device_code(&f).as_deref(), Some("FIXTURE-CODE"));
    poll(&f, OTHER);
    assert!(device_code(&f).is_none());
    cleanup(f);
}

#[test]
fn provider_first_login_clears_code_after_connection() {
    let f = setup(LOGGED_OUT);
    f.fixture.pump(1);
    start(&f);
    poll(&f, LOGGED_OUT);
    assert!(device_code(&f).is_some());
    poll(&f, CONNECTED);
    assert!(device_code(&f).is_none());
    cleanup(f);
}

#[test]
fn provider_initial_and_previous_reads_gate_new_login() {
    let f = setup(CONNECTED);
    f.with(|s, cx| s.login_start(cx));
    assert!(!f.with(|s, _| crate::store::is_pending(&s.req_login)));
    f.fixture.pump(1);
    assert_eq!(f.fixture.writes(), 0);
    start(&f);
    // A previous attempt's in-flight poll gates another login until its response is consumed.
    f.block(true);
    f.with(|s, cx| s.load_status(cx, false));
    f.wait_entered();
    f.with(|s, cx| s.login_start(cx));
    assert!(!f.with(|s, _| crate::store::is_pending(&s.req_login)));
    f.release();
    f.fixture.pump(1);
    f.unblock();
    start(&f);
    poll(&f, REREAD);
    assert!(device_code(&f).is_some());
    cleanup(f);
}

#[test]
fn provider_pending_login_suppresses_reads_and_handles_errors() {
    let f = setup(CONNECTED);
    f.fixture.pump(1);
    f.block(false);
    f.with(|s, cx| s.login_start(cx));
    f.wait_entered();
    f.with(|s, cx| s.load_status(cx, false));
    assert!(!f.with(|s, _| crate::store::is_pending(&s.req_status)));
    f.with(|s, cx| s.login_start(cx));
    assert_eq!(f.fixture.writes(), 1);
    f.release();
    f.fixture.pump(1);
    f.unblock();
    f.fixture.state().read_status = 503;
    poll(&f, "{}");
    assert!(device_code(&f).is_some());
    assert!(f.with(|s, _| s.status_error.is_some()));
    f.fixture.state().read_status = 200;
    poll(&f, REREAD);
    assert!(device_code(&f).is_some());
    f.fixture.state().write_status = 503;
    f.with(|s, cx| s.login_start(cx));
    f.fixture.pump(1);
    assert!(f.with(|s, _| s.error.is_some()));
    assert!(!f.with(|s, _| crate::store::is_pending(&s.req_login)));
    cleanup(f);
}

#[test]
fn provider_picker_cancellation_preserves_initial_status_read() {
    let f = setup(CONNECTED);
    assert!(f.with(|s, _| crate::store::is_pending(&s.req_status)));
    // Both pickers cancel login activity on the way away and back.
    f.with(|s, cx| s.cancel_login(cx));
    f.with(|s, cx| s.cancel_login(cx));
    // C compared the request pointer; the same handle is still the pending one.
    assert!(f.with(|s, _| crate::store::is_pending(&s.req_status)));
    f.with(|s, cx| s.login_start(cx));
    assert!(!f.with(|s, _| crate::store::is_pending(&s.req_login)));
    f.fixture.pump(1);
    assert_eq!(email(&f).as_deref(), Some("one@example.com"));
    assert_eq!(f.fixture.reads(), 1);
    start(&f);
    cleanup(f);
}

#[test]
fn provider_cancelled_old_attempt_cannot_clear_current_code() {
    let f = setup(CONNECTED);
    f.fixture.pump(1);
    start(&f);
    f.block(true);
    f.with(|s, cx| s.load_status(cx, false));
    f.wait_entered();
    f.with(|s, cx| s.cancel_login(cx));
    assert!(!f.with(|s, _| crate::store::is_pending(&s.req_status)));
    assert!(device_code(&f).is_none());
    // The cancelled old read will report another account after the new code has arrived.
    start(&f);
    f.set_read(OTHER);
    f.release();
    f.fixture.pump(1);
    f.unblock();
    assert_eq!(device_code(&f).as_deref(), Some("FIXTURE-CODE"));
    assert_eq!(email(&f).as_deref(), Some("one@example.com"));
    poll(&f, REREAD);
    assert!(device_code(&f).is_some());
    cleanup(f);
}

#[test]
fn provider_teardown_cancels_pending_status_and_login() {
    for login in [false, true] {
        let f = setup(CONNECTED);
        f.fixture.pump(1);
        f.block(!login);
        if login {
            f.with(|s, cx| s.login_start(cx));
        } else {
            f.with(|s, cx| s.load_status(cx, false));
        }
        f.wait_entered();
        f.form.destroy();
        f.release();
        f.fixture.pump(1);
        drop(f);
    }
}

#[test]
fn provider_native_binary_menu_exposes_all_supported_ids() {
    let f = setup(CONNECTED);
    f.fixture.pump(1);
    let menu = f.with(|s, _| s.binary_menu());
    // SAFETY: the menu the form built, destroyed below.
    unsafe {
        assert_eq!(GetMenuItemCount(Some(menu)), 6);
        assert_eq!(BINARY_COUNT, 6);
        for (i, id) in IDS.iter().enumerate() {
            assert_eq!(BINARIES[i].id, *id);
            assert_eq!(GetMenuItemID(menu, i as i32), i as u32 + 1);
            let mut title = [0u16; 128];
            let n = GetMenuStringW(menu, i as u32, Some(&mut title), MF_BYPOSITION);
            assert!(n > 0);
            assert!(wide_to_utf8(&title[..n as usize]).contains(id));
        }
        assert_ne!(GetMenuState(menu, 1, MF_BYPOSITION) & MF_CHECKED.0, 0);
        let _ = DestroyMenu(menu);
    }
    assert_eq!(binary_title(Some("future-cli")), "future-cli");
    assert_eq!(binary_title(None), "Pick a binary");
    cleanup(f);
}

#[test]
fn provider_binary_authentication_modes_match_backend() {
    let f = setup(CONNECTED);
    f.fixture.pump(1);
    for (i, id) in IDS.iter().enumerate() {
        f.with(|s, cx| s.select_binary(cx, id));
        let (choice, key) = (i < 2, i >= 3);
        assert_eq!(mode_offered(id), choice);
        f.with(|s, cx| {
            s.token = false;
            assert_eq!(s.uses_token(), key);
            assert_eq!(s.field_shown(F_API_KEY), key);
            assert_eq!(s.can_log_in(), i == 1);
            s.token = true;
            assert_eq!(s.uses_token(), i != 2);
            assert!(!s.can_log_in());
            if key {
                s.login_start(cx);
                assert!(!crate::store::is_pending(&s.req_login));
                s.select_mode(cx, false);
                assert!(s.token);
            }
        });
    }
    // Login is safe again only for the saved binary, with its mode set to Login.
    f.with(|s, cx| {
        s.select_binary(cx, "codex");
        s.select_mode(cx, false);
        assert!(s.can_log_in());
    });
    cleanup(f);
}

fn fill_unsaved(f: &Form, key: &str) {
    f.with(|s, cx| {
        s.form_ensure_controls(cx);
        let edit = |f: usize| s.edits[f].expect("the edit exists");
        set_edit_text(edit(F_LABEL), "Unsaved label");
        set_edit_text(edit(F_BASE_URL), "https://gateway.example/v1");
        set_edit_text(edit(F_API_KEY), key);
        set_edit_text(edit(F_MODELS), "proxy-a\nproxy-b");
        set_edit_text(edit(F_EFFORTS), "low\nhigh");
        set_edit_text(edit(F_DEFAULT_MODEL), "proxy-b");
        set_edit_text(edit(F_DEFAULT_EFFORT), "high");
    });
}

#[track_caller]
fn check_fields(body: &Json, binary: &str, key: &str) {
    assert_eq!(body.get("binary").str(), Some(binary));
    assert_eq!(body.get("baseUrl").str(), Some("https://gateway.example/v1"));
    assert_eq!(body.get("apiKey").str(), Some(key));
    assert_eq!(body.get("defaultModel").str(), Some("proxy-b"));
    assert_eq!(body.get("models").at(0).str(), Some("proxy-a"));
    assert_eq!(body.get("models").at(1).str(), Some("proxy-b"));
}

fn last_body(f: &Form) -> Json {
    f.fixture.state().body.clone().expect("the write had a JSON body")
}

fn body_now(f: &Form) -> Json {
    f.with(|s, _| s.form_body(false)).expect("the unchecked body")
}

#[test]
fn provider_saves_and_probes_serialize_all_binary_contracts() {
    for (i, id) in IDS.iter().enumerate() {
        let f = setup(CONNECTED);
        f.fixture.pump(1);
        let key = if i == 5 { "" } else { "fixture-key" };
        fill_unsaved(&f, key);
        f.with(|s, cx| {
            s.select_binary(cx, id);
            if i < 2 {
                s.select_mode(cx, true);
            }
        });
        if i != 2 {
            f.fixture.state().write_response = Some(r#"{"models":[],"probedModel":"proxy-b"}"#.to_string());
            f.with(|s, cx| s.test_endpoint(cx));
            f.fixture.pump(1);
            assert_eq!(f.fixture.state().method.as_deref(), Some("POST"));
            assert_eq!(f.fixture.state().url.as_deref(), Some("https://example.com/api/v1/settings/providers/test"));
            let body = last_body(&f);
            check_fields(&body, id, key);
            assert_eq!(body.get("id").int_or(0), 7);
        }
        {
            let mut st = f.fixture.state();
            st.write_status = 400;
            st.write_response = Some(r#"{"error":"fixture refuses save"}"#.to_string());
        }
        f.with(|s, cx| s.form_save(cx));
        f.fixture.pump(1);
        assert_eq!(f.fixture.state().method.as_deref(), Some("PUT"));
        assert_eq!(f.fixture.state().url.as_deref(), Some("https://example.com/api/v1/settings/providers/7"));
        let body = last_body(&f);
        if i != 2 {
            check_fields(&body, id, key);
        } else {
            assert_eq!(body.get("binary").str(), Some("grok"));
            assert_eq!(body.get("apiKey").str(), Some(""));
            assert_eq!(body.get("baseUrl").str(), Some(""));
        }
        assert_eq!(body.get("label").str(), Some("Unsaved label"));
        assert_eq!(body.get("defaultEffort").str(), Some("high"));
        assert_eq!(body.get("efforts").count(), 2);
        assert!(f.with(|s, _| s.dirty));
        cleanup(f);
    }
}

#[test]
fn provider_unknown_ids_and_unsaved_clone_values_survive_switches() {
    let f = setup(CONNECTED);
    f.fixture.pump(1);
    f.with(|s, _| {
        s.row.set_str("binary", Some("future-cli"));
        s.row.set_str("apiKey", Some("fixture-kept"));
        s.row.set_str("baseUrl", Some("https://future.example"));
        s.form_fill();
        assert!(!s.dirty);
        assert!(!s.tab_changed(T_PROVIDER));
        assert!(!s.can_log_in());
    });
    // No controls yet: saved unknown IDs and their authentication still round-trip.
    let body = body_now(&f);
    assert_eq!(body.get("binary").str(), Some("future-cli"));
    assert_eq!(body.get("apiKey").str(), Some("fixture-kept"));
    assert_eq!(body.get("baseUrl").str(), Some("https://future.example"));
    fill_unsaved(&f, "fixture-unsaved");
    f.with(|s, cx| {
        s.select_binary(cx, "dsh");
        s.select_binary(cx, "qwen");
        s.select_binary(cx, "future-cli");
    });
    let body = body_now(&f);
    check_fields(&body, "future-cli", "fixture-unsaved");
    // Clone path uses this same body, stripped of server identity, as a new form.
    let clone = provider_settings::new(Some(&body), None);
    let copy = clone
        .with_as::<FormScreen, _>(|c, _| {
            assert_eq!(c.id, 0);
            assert_eq!(c.binary, "future-cli");
            c.form_body(false)
        })
        .expect("the clone is a form")
        .expect("the unchecked body");
    check_fields(&copy, "future-cli", "fixture-unsaved");
    clone.destroy();
    cleanup(f);
}

#[test]
fn provider_new_dsh_and_qwen_defer_empty_model_effort_defaults() {
    for id in &IDS[4..6] {
        let f = setup(CONNECTED);
        f.fixture.pump(1);
        f.with(|s, cx| {
            s.id = 0;
            s.form_ensure_controls(cx);
            s.select_binary(cx, id);
            set_edit_text(s.edits[F_LABEL].unwrap(), "New fixture");
        });
        f.fixture.state().write_response = Some(r#"{"probedModel":"fixture-default"}"#.to_string());
        f.with(|s, cx| s.test_endpoint(cx));
        f.fixture.pump(1);
        let body = last_body(&f);
        assert_eq!(body.get("binary").str(), Some(*id));
        assert_eq!(body.get("apiKey").str(), Some(""));
        assert_eq!(body.get("baseUrl").str(), Some(""));
        assert_eq!(body.get("defaultModel").str(), Some(""));
        assert_eq!(body.get("models").count(), 0);
        assert!(body.get("id").is_null());
        {
            let mut st = f.fixture.state();
            st.write_status = 400;
            st.write_response = Some("{}".to_string());
        }
        f.with(|s, cx| s.form_save(cx));
        f.fixture.pump(1);
        assert_eq!(f.fixture.state().method.as_deref(), Some("POST"));
        assert_eq!(f.fixture.state().url.as_deref(), Some("https://example.com/api/v1/settings/providers"));
        let body = last_body(&f);
        assert_eq!(body.get("binary").str(), Some(*id));
        assert_eq!(body.get("models").count(), 0);
        assert_eq!(body.get("efforts").count(), 0);
        assert_eq!(body.get("defaultModel").str(), Some(""));
        assert_eq!(body.get("defaultEffort").str(), Some(""));
        cleanup(f);
    }
}

#[test]
fn provider_switching_cancels_stale_endpoint_probe() {
    let f = setup(CONNECTED);
    f.fixture.pump(1);
    fill_unsaved(&f, "fixture-key");
    f.with(|s, cx| s.select_binary(cx, "dsh"));
    f.block(false);
    f.fixture.state().write_response = Some(r#"{"models":["stale-model"]}"#.to_string());
    f.with(|s, cx| s.test_endpoint(cx));
    f.wait_entered();
    f.with(|s, cx| {
        s.select_binary(cx, "qwen");
        assert!(!crate::store::is_pending(&s.req_test));
        assert!(s.test_result.is_none());
    });
    f.release();
    f.fixture.pump(1);
    f.with(|s, _| {
        assert_eq!(s.binary, "qwen");
        assert_eq!(s.field_now(F_MODELS), "proxy-a\nproxy-b");
        assert!(s.test_result.is_none());
        assert!(s.dirty);
    });
    // Returning to the original binary/mode restores all edits and does not use the old verdict.
    f.with(|s, cx| {
        s.select_binary(cx, "codex");
        s.select_mode(cx, true);
        s.select_mode(cx, false);
        s.select_mode(cx, true);
    });
    check_fields(&body_now(&f), "codex", "fixture-key");
    cleanup(f);
}

#[test]
fn provider_metadata_overrides_fallback_without_changing_form() {
    let responses = [
        r#"{"components":{"schemas":{"Provider":{"properties":{"binary":{"enum":["future-cli","qwen"]}}}}}}"#,
        r#"{"providers":[{"binary":"claude"}]}"#,
        "{}",
    ];
    for (scenario, response) in responses.iter().enumerate() {
        let f = setup(CONNECTED);
        f.fixture.pump(1);
        fill_unsaved(&f, "fixture-key");
        f.with(|s, cx| s.select_binary(cx, "dsh"));
        f.set_read(response);
        if scenario == 2 {
            f.fixture.state().read_status = 503;
        }
        f.with(|s, cx| s.load_binaries(cx));
        f.fixture.pump(1);
        f.with(|s, _| {
            assert_eq!(s.binary, "dsh");
            assert!(s.dirty);
        });
        check_fields(&body_now(&f), "dsh", "fixture-key");
        let menu = f.with(|s, _| s.binary_menu());
        // SAFETY: the menu the form built, destroyed here.
        unsafe {
            assert_eq!(GetMenuItemCount(Some(menu)), if scenario == 0 { 2 } else { 6 });
            let _ = DestroyMenu(menu);
        }
        let first = f.with(|s, _| s.binary_id(0).map(str::to_string));
        assert_eq!(first.as_deref(), Some(if scenario == 0 { "future-cli" } else { "claude" }));
        if scenario == 0 {
            f.with(|s, cx| {
                s.select_binary(cx, "future-cli");
                assert_eq!(s.binary, "future-cli");
                assert!(!s.can_log_in());
            });
        }
        f.with(|s, cx| {
            s.load_binaries(cx);
            assert!(!crate::store::is_pending(&s.req_binaries));
        });
        cleanup(f);
    }
}

/// Not in the C suite: every tab lays out, with the controls the form offers there.
#[test]
fn provider_tabs_lay_out() {
    use crate::screens::provider_settings::set_g_tab;
    use crate::testing::{draw, find};
    let f = setup(CONNECTED);
    f.fixture.pump(1);
    f.with(|s, cx| s.form_ensure_controls(cx));
    set_g_tab(T_PROVIDER);
    let doc = draw(&f.form);
    assert!(find(&doc, "Log in").is_some());
    assert!(find(&doc, "Label").is_some());
    set_g_tab(T_MODELS);
    assert!(find(&draw(&f.form), "Default model").is_some());
    set_g_tab(T_STATUS);
    assert!(find(&draw(&f.form), "Check usage").is_some());
    set_g_tab(T_PROVIDER);
    cleanup(f);
}

#[test]
fn provider_teardown_cancels_pending_catalog_and_probe() {
    for catalog in [false, true] {
        let f = setup(CONNECTED);
        f.fixture.pump(1);
        fill_unsaved(&f, "fixture-key");
        f.with(|s, cx| s.select_binary(cx, "dsh"));
        f.block(catalog);
        if catalog {
            f.with(|s, cx| s.load_binaries(cx));
        } else {
            f.with(|s, cx| s.test_endpoint(cx));
        }
        f.wait_entered();
        f.form.destroy();
        f.release();
        f.fixture.pump(1);
        drop(f);
    }
}
