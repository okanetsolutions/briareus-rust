//! Port of tests/app_github_settings_tests.c: the GitHub account form's write-only token, saves, refusals and
//! unknown outcomes, deletes, connection changes and confirmations, the sidebar's list, and the Projects tick list it
//! shares with the Forge account form. Also the Forge site's leave confirmation from tests/app_leave_tests.c
//! (`forge_site_leave_lifetime`), which tests code of this port.

use crate::doc::Doc;
use crate::forge_site::internal::{ED_ENV, ED_SCRIPT};
use crate::forge_site::{ForgeSite, forge_site_new};
use crate::pane::Pane;
use crate::screens::settings::forge::{ForgeForm, forge_settings_screen_new};
use crate::screens::settings::github::github_settings_screen_new;
use crate::screens::settings::github_internal::*;
use crate::screens::settings::github_list::{github_load, github_offered, github_section};
use crate::screens::settings::internal::*;
use crate::screens::settings::loading::settings_projects_changed;
use crate::screens::settings::repos::{repos_choices, repos_same};
use crate::screens::settings::{self, SettingsScreen, is_form_id, publish_project_rows};
use crate::screens::{Cx, Screen, ScreenRef};
use crate::store::{self, with_store};
use crate::testing::{self, ScreenFixture, modal_answer};
use briareus_core::json::Json;
use briareus_core::models::Route;
use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled;
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GWL_STYLE, GetWindowLongPtrW, IDCANCEL, IDOK, IsWindow, MSG, PM_REMOVE, PeekMessageW,
};

const ACCOUNT: &str = r#"{"id":7,"label":"Production","login":"fixture-bot","githubId":42,"scopes":null,"hasToken":true,"repos":["o/r"]}"#;

fn routes() -> Vec<Route> {
    [
        ("GET", "/settings/github/accounts"),
        ("POST", "/settings/github/accounts"),
        ("PUT", "/settings/github/accounts/{id}"),
        ("DELETE", "/settings/github/accounts/{id}"),
    ]
    .iter()
    .map(|(m, p)| Route { method: m.to_string(), path: p.to_string(), access: "admin".to_string() })
    .collect()
}

fn json(text: &str) -> Json {
    Json::parse_str(text).expect("the fixture JSON parses")
}

fn setup(create: bool) -> (ScreenFixture, ScreenRef) {
    let mut f = ScreenFixture::new(routes());
    let row = (!create).then(|| json(ACCOUNT));
    let form = github_settings_screen_new(row.as_ref(), None);
    f.mount(&form);
    form.with(|s, cx| s.visible(cx, true));
    (f, form)
}

fn with_form<R>(form: &ScreenRef, f: impl FnOnce(&mut GithubForm, &Cx) -> R) -> R {
    form.with_as(f).expect("the form is idle")
}

fn with_forge<R>(form: &ScreenRef, f: impl FnOnce(&mut ForgeForm, &Cx) -> R) -> R {
    form.with_as(f).expect("the form is idle")
}

fn with_sidebar<R>(sidebar: &ScreenRef, f: impl FnOnce(&mut SettingsScreen, &Cx) -> R) -> R {
    sidebar.with_as(f).expect("the sidebar is idle")
}

fn edit_of(form: &ScreenRef, field: usize) -> HWND {
    with_form(form, |s, _| s.edits[field].expect("the box exists"))
}

/// C `edit`: the box's text, and its change notice.
fn edit(form: &ScreenRef, field: usize, value: &str) {
    let e = edit_of(form, field);
    set_edit_text(e, value);
    form.with(|s, cx| s.command(cx, ID_GITHUB_FIELD + field as i32, EN_CHANGE, e)).expect("the form is idle");
}

fn text(form: &ScreenRef, field: usize) -> String {
    edit_text(edit_of(form, field))
}

fn save_now(form: &ScreenRef) {
    with_form(form, |s, cx| s.save(cx));
}

fn save(f: &ScreenFixture, form: &ScreenRef) {
    save_now(form);
    f.pump(1);
}

fn saved_response() -> String {
    format!(r#"{{"account":{ACCOUNT}}}"#)
}

fn body(f: &ScreenFixture) -> Json {
    f.state().body.clone().unwrap_or_default()
}

#[track_caller]
fn check_no_metadata(body: &Json) {
    for key in ["id", "login", "githubId", "scopes", "hasToken"] {
        assert!(body.get(key).is_null(), "{key} is not sent");
    }
}

fn error(form: &ScreenRef) -> String {
    with_form(form, |s, _| s.error.clone()).unwrap_or_default()
}

fn dirty(form: &ScreenRef) -> bool {
    with_form(form, |s, _| s.dirty)
}

fn toggle(form: &ScreenRef, index: usize) {
    with_form(form, |s, cx| s.toggle_repo(cx, index));
}

fn forge_toggle(form: &ScreenRef, index: usize) {
    with_forge(form, |s, cx| s.toggle_repo(cx, index));
}

fn repos(form: &ScreenRef) -> Json {
    with_form(form, |s, _| s.repos.clone())
}

fn forge_repos(form: &ScreenRef) -> Json {
    with_forge(form, |s, _| s.repos.clone())
}

/// The sidebar with these project rows, as the forms read them.
fn sidebar_with_projects(list: &str) -> ScreenRef {
    let sidebar = settings::new();
    with_sidebar(&sidebar, |s, _| {
        s.projects.set("list", json(list));
        publish_project_rows(s);
    });
    sidebar
}

fn section(sidebar: &ScreenRef) -> Doc {
    with_sidebar(sidebar, |s, _| {
        let mut doc = Doc::new();
        doc.begin(500);
        github_section(s, &mut doc, 500, None);
        doc.end();
        doc
    })
}

/// A test screen whose action runs `f` (C's driver screens with only an action).
struct Driver(Box<dyn FnMut()>);
impl Screen for Driver {
    fn layout(&mut self, _cx: &Cx, _doc: &mut Doc) {}
    fn action(&mut self, _cx: &Cx, _action: i32, _arg: isize, _pt: POINT) {
        (self.0)();
    }
}

fn driver(f: impl FnMut() + 'static) -> ScreenRef {
    ScreenRef::new(None, Driver(Box::new(f)))
}

#[test]
fn github_account_create_update_rotation_and_blank_token_omission() {
    let (f, form) = setup(true);
    // SAFETY: reads the style of the form's own box.
    let style = unsafe { GetWindowLongPtrW(edit_of(&form, GH_TOKEN), GWL_STYLE) } as u32;
    assert_ne!(style & ES_PASSWORD, 0);
    save_now(&form);
    assert!(!with_form(&form, |s, _| store::is_pending(&s.req_save)));
    assert!(!error(&form).is_empty());
    edit(&form, GH_LABEL, "Production");
    edit(&form, GH_TOKEN, "fixture-secret");
    let sidebar = sidebar_with_projects(r#"[{"repo":"o/r"},{"repo":"o/second"}]"#);
    toggle(&form, 0);
    assert_eq!(repos(&form).count(), 1);
    assert!(with_form(&form, |s, _| s.form_changed()));
    // Refreshing the sidebar is tested separately, keep this lifecycle's request count deterministic.
    sidebar.destroy();
    drop(sidebar);
    f.state().write_response = Some(saved_response());
    save(&f, &form);
    {
        let st = f.state();
        assert_eq!(st.method.as_deref(), Some("POST"));
        assert_eq!(st.url.as_deref(), Some("https://example.com/api/v1/settings/github/accounts"));
    }
    let b = body(&f);
    assert_eq!(b.count(), 3);
    check_no_metadata(&b);
    assert_eq!(b.get("token").str(), Some("fixture-secret"));
    assert_eq!(b.get("repos").at(0).str(), Some("o/r"));
    with_form(&form, |s, _| {
        assert_eq!(s.id, 7.0);
        assert!(!s.dirty);
        // The ScreenRef's own id is fixed; the C's renamed `base.id` is `form_id` (TODO(settings): set_id).
        assert_eq!(s.form_id, "settings-github:7");
        assert!(is_form_id(Some(&s.form_id)));
        assert!(s.row.get("token").is_null());
    });
    assert_eq!(text(&form, GH_TOKEN), "");
    edit(&form, GH_LABEL, "Renamed");
    edit(&form, GH_TOKEN, "   ");
    // Unassign o/r using the same picker.
    toggle(&form, 0);
    save(&f, &form);
    {
        let st = f.state();
        assert_eq!(st.method.as_deref(), Some("PUT"));
        assert_eq!(st.url.as_deref(), Some("https://example.com/api/v1/settings/github/accounts/7"));
    }
    let b = body(&f);
    assert_eq!(b.get("label").str(), Some("Renamed"));
    assert_eq!(b.count(), 2);
    assert!(b.get("token").is_null());
    check_no_metadata(&b);
    assert_eq!(b.get("repos").count(), 0);
    edit(&form, GH_TOKEN, "rotated-fixture");
    save(&f, &form);
    assert_eq!(body(&f).get("token").str(), Some("rotated-fixture"));
    assert_eq!(text(&form, GH_TOKEN), "");
    assert_eq!(with_form(&form, |s, _| s.row.get("login").str().map(str::to_string)).as_deref(), Some("fixture-bot"));
    form.destroy();
}

/// Runs the window messages and completions that arrive for `ms` milliseconds (C's Retry-After wait).
fn pump_for(ms: u64) {
    let end = Instant::now() + Duration::from_millis(ms);
    while Instant::now() < end {
        store::dispatch();
        let mut msg = MSG::default();
        // SAFETY: plain message pumping on the test thread.
        unsafe {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&msg);
            }
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn github_account_server_failures_preserve_edits_and_never_retry_writes() {
    for status in [400, 404, 409, 500, 502, 503] {
        let (f, form) = setup(false);
        edit(&form, GH_LABEL, "Unsaved label");
        edit(&form, GH_TOKEN, "unsaved-fixture");
        toggle(&form, 0);
        {
            let mut st = f.state();
            st.write_status = status;
            st.write_response = Some(r#"{"error":"Server explains assignment or verification failure"}"#.into());
            st.write_retry = Some("1".into());
        }
        save(&f, &form);
        let e = error(&form);
        assert!(e.contains("Server explains assignment or verification failure"), "{status}: {e}");
        assert_eq!(e.contains("It may still have been saved"), status == 500, "{status}: {e}");
        assert!(dirty(&form));
        assert!(!with_form(&form, |s, _| store::is_pending(&s.req_save)));
        assert_eq!(f.writes(), 1);
        assert_eq!(text(&form, GH_LABEL), "Unsaved label");
        assert_eq!(text(&form, GH_TOKEN), "unsaved-fixture");
        assert_eq!(repos(&form).count(), 0);
        assert_eq!(with_form(&form, |s, _| s.row.get("label").str().map(str::to_string)).as_deref(), Some("Production"));
        // Pump beyond Retry-After so any scheduled write retry would reach the transport.
        testing::draw(&form);
        pump_for(1200);
        assert_eq!(f.writes(), 1);
        form.destroy();
    }
    let (f, form) = setup(false);
    edit(&form, GH_LABEL, "Unknown outcome");
    f.state().fail_write = true;
    save(&f, &form);
    assert!(dirty(&form));
    assert_eq!(f.writes(), 1);
    assert!(error(&form).contains("It may still have been saved"));
    form.destroy();
}

#[test]
fn github_create_verification_failures_are_definite_refusals() {
    for status in [502, 503] {
        let (f, form) = setup(true);
        edit(&form, GH_TOKEN, "unsaved-fixture");
        {
            let mut st = f.state();
            st.write_status = status;
            st.write_response = Some(r#"{"error":"Verification refused"}"#.into());
        }
        save(&f, &form);
        let e = error(&form);
        assert!(e.contains("Verification refused"), "{e}");
        assert!(!e.contains("It may still have been saved"), "{e}");
        assert!(dirty(&form));
        assert_eq!(f.writes(), 1);
        form.destroy();
    }
}

#[test]
fn github_gateway_and_tokenless_failures_retain_unknown_outcomes() {
    let cases = [(true, true, 502, "<html>Bad gateway</html>"), (false, true, 502, "{}"), (false, false, 503, "{}"), (false, false, 503, r#"{"error":"Service unavailable"}"#)];
    for (create, token, status, response) in cases {
        let (f, form) = setup(create);
        edit(&form, GH_LABEL, "Unconfirmed draft");
        if token {
            edit(&form, GH_TOKEN, "unsaved-fixture");
        }
        {
            let mut st = f.state();
            st.write_status = status;
            st.write_response = Some(response.into());
        }
        save(&f, &form);
        assert_eq!(f.state().method.as_deref(), Some(if create { "POST" } else { "PUT" }));
        assert_eq!(body(&f).get("token").str_nonempty().is_some(), token);
        assert!(error(&form).contains("It may still have been saved"), "{}", error(&form));
        assert!(dirty(&form));
        assert_eq!(f.writes(), 1);
        assert_eq!(text(&form, GH_LABEL), "Unconfirmed draft");
        assert_eq!(text(&form, GH_TOKEN), if token { "unsaved-fixture" } else { "" });
        form.destroy();
    }
}

#[test]
fn github_account_delete_confirms_cancellation_and_preserves_failed_edits() {
    let (f, form) = setup(false);
    let pane = f.pane.clone().expect("mounted");
    pane.push(form.clone());
    modal_answer(&form, ACT_GITHUB_DELETE, 0, IDCANCEL.0, None);
    assert!(!with_form(&form, |s, _| store::is_pending(&s.req_delete)));
    assert_eq!(f.writes(), 0);
    edit(&form, GH_LABEL, "Retain on failed delete");
    {
        let mut st = f.state();
        st.write_status = 404;
        st.write_response = Some(r#"{"error":"Account no longer exists"}"#.into());
    }
    modal_answer(&form, ACT_GITHUB_DELETE, 0, IDOK.0, None);
    f.pump(1);
    {
        let st = f.state();
        assert_eq!(st.method.as_deref(), Some("DELETE"));
        assert_eq!(st.url.as_deref(), Some("https://example.com/api/v1/settings/github/accounts/7"));
        assert!(st.body.is_none());
    }
    assert!(error(&form).contains("Account no longer exists"));
    assert_eq!(text(&form, GH_LABEL), "Retain on failed delete");
    {
        let mut st = f.state();
        st.write_status = 200;
        st.write_response = Some(r#"{"ok":true}"#.into());
    }
    modal_answer(&form, ACT_GITHUB_DELETE, 0, IDOK.0, None);
    f.pump(1);
    assert_eq!(f.writes(), 2);
    assert!(pane.root().is_none());
}

#[test]
fn github_account_section_hidden_for_older_servers_and_non_admin_tokens() {
    let mut f = ScreenFixture::new(routes());
    let sidebar = settings::new();
    f.mount(&sidebar);
    f.state().read_response = Some(r#"{"accounts":[]}"#.into());
    sidebar.with(|s, cx| s.visible(cx, true));
    f.pump(1);
    assert!(with_sidebar(&sidebar, |s, _| s.github_loaded));
    assert!(github_offered());
    let doc = section(&sidebar);
    assert!(doc.items.iter().any(|i| i.action == ACT_NEW_GITHUB));
    for (i, permission) in ["read", "manage", "admin"].into_iter().enumerate() {
        f.set_permission(permission);
        if i == 2 {
            with_store(|s| s.routes.clear());
        }
        assert!(!github_offered());
        sidebar.with(|s, cx| s.visible(cx, true));
        assert!(!with_sidebar(&sidebar, |s, _| store::is_pending(&s.req_github)));
        assert_eq!(section(&sidebar).items.len(), 0);
    }
    assert_eq!(f.reads(), 1);
    sidebar.destroy();
}

#[test]
fn github_account_writes_ignore_changed_connections_and_cancel_on_teardown() {
    for destroy in [false, true] {
        let (f, form) = setup(false);
        edit(&form, GH_LABEL, "Draft");
        {
            let mut st = f.state();
            st.block_write = true;
            st.write_response = Some(saved_response());
        }
        save_now(&form);
        assert!(f.entered().wait(10000));
        if destroy {
            form.destroy();
        } else {
            with_store(|s| {
                s.has_device = true;
                s.device.id = "another-device".to_string();
            });
        }
        f.resume().set();
        f.pump(1);
        if !destroy {
            assert_eq!(text(&form, GH_LABEL), "Draft");
            save_now(&form);
            assert!(!with_form(&form, |s, _| store::is_pending(&s.req_save)));
            assert_eq!(f.writes(), 1);
            form.destroy();
        }
    }
}

#[test]
fn shared_forge_project_picker_retains_removed_projects_and_order_independence() {
    let mut f = ScreenFixture::new(routes());
    let sidebar = sidebar_with_projects(r#"[{"repo":"o/r"},{"repo":"o/second"},{"repo":"o/r"}]"#);
    f.mount(&sidebar);
    let row = json(r#"{"id":8,"organization":"fixture","hasToken":true,"repos":["o/gone","o/r"]}"#);
    let forge = forge_settings_screen_new(Some(&row), None);
    forge.set_pane(f.pane.as_ref());
    let choices = repos_choices(&forge_repos(&forge), ReposMatch::Exact);
    assert_eq!(choices.count(), 3);
    assert_eq!(choices.at(0).str(), Some("o/r"));
    assert_eq!(choices.at(1).str(), Some("o/second"));
    assert_eq!(choices.at(2).str(), Some("o/gone"));
    forge_toggle(&forge, 1);
    assert_eq!(forge_repos(&forge).count(), 3);
    assert!(with_forge(&forge, |s, _| s.dirty));
    forge_toggle(&forge, 2);
    assert!(repos_same(&forge_repos(&forge), &json(r#"["o/second","o/r"]"#), ReposMatch::Exact));
    forge_toggle(&forge, 50);
    assert_eq!(forge_repos(&forge).count(), 2);
    forge.destroy();
    sidebar.destroy();
}

#[test]
fn github_account_list_surfaces_errors_and_cancels_reads_on_teardown() {
    let mut f = ScreenFixture::new(routes());
    let sidebar = settings::new();
    f.mount(&sidebar);
    f.state().read_response = Some(format!(r#"{{"accounts":[{ACCOUNT}]}}"#));
    with_sidebar(&sidebar, github_load);
    f.pump(1);
    assert_eq!(with_sidebar(&sidebar, |s, _| s.github.get("accounts").count()), 1);
    {
        let mut st = f.state();
        st.read_status = 503;
        st.read_response = Some(r#"{"error":"Registry unavailable"}"#.into());
    }
    with_sidebar(&sidebar, github_load);
    f.pump(1);
    with_sidebar(&sidebar, |s, _| {
        assert!(s.github_error.as_deref().unwrap_or("").contains("Registry unavailable"));
        assert!(!store::is_pending(&s.req_github));
    });
    f.state().block_read = true;
    with_sidebar(&sidebar, github_load);
    assert!(f.entered().wait(10000));
    sidebar.destroy();
    f.resume().set();
    f.pump(1);
}

#[test]
fn github_account_unchanged_automatic_labels_follow_token_rotation() {
    let (f, form) = setup(false);
    with_form(&form, |s, _| {
        s.row.set("label", "fixture-bot");
        s.fill();
    });
    edit(&form, GH_TOKEN, "rotated-fixture");
    f.state().write_response =
        Some(r#"{"account":{"id":7,"label":"next-bot","login":"next-bot","githubId":84,"hasToken":true,"scopes":[],"repos":["o/r"]}}"#.into());
    save(&f, &form);
    let b = body(&f);
    assert!(b.get("label").is_null());
    assert_eq!(b.get("token").str(), Some("rotated-fixture"));
    assert_eq!(text(&form, GH_LABEL), "next-bot");
    edit(&form, GH_LABEL, "");
    save(&f, &form);
    let b = body(&f);
    assert_eq!(b.get("label").str(), Some(""));
    assert!(b.get("token").is_null());
    form.destroy();
}

#[test]
fn github_account_pending_writes_disable_edits_and_project_actions() {
    for status in [200, 409] {
        let (f, form) = setup(false);
        edit(&form, GH_LABEL, "Submitted label");
        {
            let mut st = f.state();
            st.block_write = true;
            st.write_status = status;
            st.write_response = Some(if status == 200 { saved_response() } else { r#"{"error":"Assignment conflict"}"#.into() });
        }
        save_now(&form);
        assert!(f.entered().wait(10000));
        let edits: Vec<HWND> = (0..GH_COUNT).map(|field| edit_of(&form, field)).collect();
        // SAFETY: reads the state of the form's own boxes.
        assert!(edits.iter().all(|&e| !unsafe { IsWindowEnabled(e) }.as_bool()));
        toggle(&form, 0);
        assert_eq!(repos(&form).count(), 1);
        save_now(&form);
        assert_eq!(f.writes(), 1);
        let doc = testing::draw(&form);
        assert!(doc.items.iter().all(|i| i.action != ACT_GITHUB_REPO));
        f.resume().set();
        f.pump(1);
        // SAFETY: as above.
        assert!(edits.iter().all(|&e| unsafe { IsWindowEnabled(e) }.as_bool()));
        edit(&form, GH_LABEL, "New draft after completion");
        assert!(dirty(&form));
        form.destroy();
    }
}

#[test]
fn github_project_delete_and_rename_reload_account_assignments() {
    for repos_text in ["[]", r#"["o/renamed"]"#] {
        let mut f = ScreenFixture::new(routes());
        let sidebar = settings::new();
        f.mount(&sidebar);
        f.state().read_response = Some(format!(r#"{{"accounts":[{ACCOUNT}]}}"#));
        with_sidebar(&sidebar, github_load);
        f.pump(1);
        assert_eq!(with_sidebar(&sidebar, |s, _| s.github.get("accounts").at(0).get("repos").count()), 1);
        {
            let mut st = f.state();
            st.read_response = Some(format!(r#"{{"accounts":[{{"id":7,"repos":{repos_text}}}]}}"#));
            st.block_read = true;
        }
        settings_projects_changed(0);
        if with_sidebar(&sidebar, |s, _| store::is_pending(&s.req_github)) {
            assert!(f.entered().wait(10000));
            with_sidebar(&sidebar, |s, _| {
                assert!(!s.github_loaded);
                assert!(s.github.is_null());
            });
            assert!(section(&sidebar).items.iter().all(|i| i.action != ACT_OPEN_GITHUB));
            f.state().read_status = 503;
            f.resume().set();
            f.pump(1);
            with_sidebar(&sidebar, |s, _| {
                assert!(s.github_error.is_some());
                assert!(s.github.is_null());
            });
            {
                let mut st = f.state();
                st.block_read = false;
                st.read_status = 200;
            }
            with_sidebar(&sidebar, github_load);
            f.pump(1);
        }
        assert_eq!(f.reads(), 3);
        let row = with_sidebar(&sidebar, |s, _| s.github.get("accounts").at(0).clone());
        let form = github_settings_screen_new(Some(&row), None);
        let b = with_form(&form, |s, _| s.body()).expect("the form can be sent");
        assert!(b.get("repos").equal(&json(repos_text)));
        form.destroy();
        sidebar.destroy();
    }
}

#[test]
fn github_modals_tolerate_destruction_and_connection_changes() {
    for discard in [false, true] {
        for during in 0..3 {
            let (f, form) = setup(false);
            edit(&form, GH_LABEL, "Unsaved modal draft");
            let leave = Rc::new(Cell::new(false));
            let hook: Box<dyn FnOnce()> = match during {
                0 => {
                    let form = form.clone();
                    Box::new(move || {
                        // C checks that the form refuses to leave or save while its own confirmation is up; a busy
                        // Rust screen cannot be reached at all.
                        assert!(form.with(|_, _| ()).is_none());
                        form.destroy();
                    })
                }
                1 => Box::new(|| with_store(|s| s.client = None)),
                _ => Box::new(|| {
                    with_store(|s| {
                        s.has_device = true;
                        s.device.id = "another-device".to_string();
                    })
                }),
            };
            if discard {
                let (target, out) = (form.clone(), leave.clone());
                let d = driver(move || out.set(target.with(|s, cx| s.can_leave(cx)).unwrap_or(false)));
                modal_answer(&d, 0, 0, IDOK.0, Some(hook));
            } else {
                modal_answer(&form, ACT_GITHUB_DELETE, 0, IDOK.0, Some(hook));
            }
            assert_eq!(f.writes(), 0);
            if discard {
                assert!(leave.get());
            }
            if form.is_live() {
                with_form(&form, |s, cx| {
                    assert!(!store::is_pending(&s.req_delete));
                    assert!(!s.current());
                    s.save(cx);
                    assert!(!store::is_pending(&s.req_save));
                });
                form.destroy();
            }
        }
    }
}

#[test]
fn github_discard_cancellation_preserves_the_draft() {
    let (f, form) = setup(false);
    edit(&form, GH_TOKEN, "unsaved-fixture");
    let leave = Rc::new(Cell::new(false));
    let (target, out) = (form.clone(), leave.clone());
    let d = driver(move || out.set(target.with(|s, cx| s.can_leave(cx)).unwrap_or(false)));
    modal_answer(&d, 0, 0, IDCANCEL.0, None);
    assert!(!leave.get());
    assert!(dirty(&form));
    assert_eq!(text(&form, GH_TOKEN), "unsaved-fixture");
    modal_answer(&d, 0, 0, IDOK.0, None);
    assert!(leave.get());
    assert!(!dirty(&form));
    assert_eq!(f.writes(), 0);
    form.destroy();
}

/// A screen that never lets itself be left (C `underlying_vt`).
struct Underlying;
impl Screen for Underlying {
    fn layout(&mut self, _cx: &Cx, _doc: &mut Doc) {}
    fn can_leave(&mut self, _cx: &Cx) -> bool {
        false
    }
}

#[test]
fn github_delete_preserves_the_underlying_unsaved_editor() {
    let (f, form) = setup(false);
    let pane = f.pane.clone().expect("mounted");
    let underlying = ScreenRef::new(None, Underlying);
    pane.push(underlying.clone());
    pane.push(form.clone());
    f.state().write_response = Some(r#"{"ok":true}"#.into());
    modal_answer(&form, ACT_GITHUB_DELETE, 0, IDOK.0, None);
    f.pump(1);
    assert_eq!(pane.root().as_ref(), Some(&underlying));
    assert_eq!(pane.top().as_ref(), Some(&underlying));
    assert!(!pane.can_leave());
}

#[test]
fn shared_picker_ignores_case_only_for_github_and_marks_forge_spelling_changes() {
    let mut f = ScreenFixture::new(routes());
    let sidebar = sidebar_with_projects(r#"[{"repo":"owner/repo"},{"repo":"OWNER/REPO"}]"#);
    f.mount(&sidebar);
    let row = json(r#"{"id":8,"repos":["Owner/Repo"]}"#);
    let github = github_settings_screen_new(Some(&row), None);
    let forge = forge_settings_screen_new(Some(&row), None);
    github.set_pane(f.pane.as_ref());
    forge.set_pane(f.pane.as_ref());
    let expected = json(r#"["owner/repo"]"#);
    assert!(repos_same(&repos(&github), &expected, ReposMatch::IgnoreCase));
    assert!(!repos_same(&forge_repos(&forge), &expected, ReposMatch::Exact));
    assert!(repos_choices(&repos(&github), ReposMatch::IgnoreCase).equal(&expected));
    let choices = repos_choices(&forge_repos(&forge), ReposMatch::Exact);
    assert_eq!(choices.count(), 3);
    assert_eq!(choices.at(0).str(), Some("owner/repo"));
    assert_eq!(choices.at(1).str(), Some("OWNER/REPO"));
    assert_eq!(choices.at(2).str(), Some("Owner/Repo"));
    assert!(!with_form(&github, |s, _| s.tab_dot));
    assert!(!with_forge(&forge, |s, _| s.tab_dot));
    toggle(&github, 0);
    assert_eq!(repos(&github).count(), 0);
    assert!(with_form(&github, |s, _| s.tab_dot));
    toggle(&github, 0);
    assert!(repos(&github).equal(&expected));
    assert!(!with_form(&github, |s, _| s.form_changed()));
    assert!(!with_form(&github, |s, _| s.tab_dot));
    // Selecting the renamed Forge project must leave the old, missing assignment ticked.
    forge_toggle(&forge, 0);
    let now = forge_repos(&forge);
    assert_eq!(now.count(), 2);
    assert_eq!(now.at(0).str(), Some("Owner/Repo"));
    assert_eq!(now.at(1).str(), Some("owner/repo"));
    assert!(with_forge(&forge, |s, _| s.tab_dot));
    forge_toggle(&forge, 0);
    assert!(with_forge(&forge, |s, _| s.repos.equal(s.row.get("repos"))));
    assert!(!with_forge(&forge, |s, _| s.tab_dot));
    // Untick the missing project and tick its new spelling: this is an unsaved Forge change.
    forge_toggle(&forge, 2);
    assert_eq!(forge_repos(&forge).count(), 0);
    forge_toggle(&forge, 0);
    assert!(forge_repos(&forge).equal(&expected));
    assert!(with_forge(&forge, |s, _| s.form_changed()));
    assert!(with_forge(&forge, |s, _| s.tab_dot));
    github.destroy();
    forge.destroy();
    sidebar.destroy();
}

/// Not in the C suite: the Forge site overview's field names, values and masked trigger URLs.
#[test]
fn forge_site_overview_labels_values_and_masked_urls() {
    use crate::forge_site::overview::{field_label, field_text, masked_url};
    assert_eq!(field_label("deployment_status"), "Deployment status");
    assert_eq!(field_label("php_version"), "PHP version");
    assert_eq!(field_label("deployment_url"), "Deployment URL");
    assert_eq!(field_text(&json("42")).as_deref(), Some("42"));
    assert_eq!(field_text(&json("1.5")).as_deref(), Some("1.5"));
    assert_eq!(field_text(&json("true")).as_deref(), Some("Yes"));
    assert_eq!(field_text(&json(r#"["a",1,null]"#)).as_deref(), Some("a, 1"));
    assert_eq!(field_text(&json(r#""""#)), None);
    assert_eq!(masked_url("https://forge.example/deploy?token=abc&x=1"), "https://forge.example/deploy?token=\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}&x=1");
    assert_eq!(masked_url("https://forge.example/"), "https://forge.example/");
}

// MARK: - The Forge site's leave confirmation (tests/app_leave_tests.c `forge_site_leave_lifetime`)

/// A host embedding one site, as project_forge does (C `host_vt`).
struct SiteHost {
    site: Option<ForgeSite>,
}
impl Screen for SiteHost {
    fn layout(&mut self, _cx: &Cx, _doc: &mut Doc) {}
    fn can_leave(&mut self, _cx: &Cx) -> bool {
        self.site.as_ref().is_none_or(ForgeSite::can_leave)
    }
    fn destroy(&mut self, _cx: &Cx) {
        self.site = None;
    }
}

fn with_site<R>(host: &ScreenRef, f: impl FnOnce(&ForgeSite) -> R) -> R {
    host.with_as(|h: &mut SiteHost, _| f(h.site.as_ref().expect("the site is up"))).expect("the host is idle")
}

#[test]
fn forge_site_leave_confirmation_survives_host_teardown() {
    for (i, answer) in [IDCANCEL.0, IDOK.0].into_iter().enumerate() {
        let mut f = ScreenFixture::new(Vec::new());
        let host = ScreenRef::new(None, SiteHost { site: None });
        let pane = f.mount(&host);
        pane.push(host.clone());
        let row = json(r#"{"id":1}"#);
        let h = host.clone();
        host.with_as(|s: &mut SiteHost, _| s.site = Some(forge_site_new(&h, 3000, 1.0, &row, &row))).expect("the host is idle");
        let edit = with_site(&host, |s| s.state().edits[ED_SCRIPT]).expect("the editor exists");
        with_site(&host, |s| s.state().changed[ED_SCRIPT] = true);
        let result = Rc::new(Cell::new(false));
        let (p, out) = (pane.clone(), result.clone());
        let navigation = driver(move || out.set(p.can_leave()));
        modal_answer(&navigation, 0, 0, IDCANCEL.0, None);
        assert!(!result.get());
        assert!(with_site(&host, |s| s.state().changed[ED_SCRIPT]));
        modal_answer(&navigation, 0, 0, IDOK.0, None);
        assert!(result.get());
        assert!(!with_site(&host, |s| s.state().changed[ED_SCRIPT]));
        with_site(&host, |s| s.state().changed[ED_ENV] = true);
        let destroy_pane = i != 0;
        let p: Pane = pane.clone();
        let retire: Box<dyn FnOnce()> = Box::new(move || {
            // Connection rebuilding clears the stack; detached-window teardown also destroys the pane.
            if destroy_pane {
                p.destroy();
            } else {
                p.set_root(None);
                assert!(p.top().is_none());
                // With a surviving pane, the owner and its controls live until confirmation returns.
                // SAFETY: a handle query.
                assert!(unsafe { IsWindow(Some(edit)) }.as_bool());
            }
        });
        modal_answer(&navigation, 0, 0, answer, Some(retire));
        assert!(!result.get());
        // SAFETY: a handle query.
        assert!(!unsafe { IsWindow(Some(edit)) }.as_bool());
        if destroy_pane {
            f.pane = None;
        }
    }
}
