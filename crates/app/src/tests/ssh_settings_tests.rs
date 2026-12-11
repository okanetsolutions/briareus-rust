//! Port of tests/app_ssh_settings_tests.c: the SSH server form's write-only passwords and database login across saves,
//! refusals, edits made while a save is in flight, connection changes and the discard confirmation.

use crate::doc::{ACTION_COPY_CODE, Doc};
use crate::screens::settings::internal::*;
use crate::screens::settings::ssh::{EN_CHANGE, ES_PASSWORD, SshForm, ssh_settings_screen_new};
use crate::screens::settings::{self, SettingsScreen, set_g_ssh_tab};
use crate::screens::{Cx, Screen, ScreenRef};
use crate::store::with_store;
use crate::testing::{self, ScreenFixture, modal_answer};
use briareus_core::json::Json;
use briareus_core::models::Route;
use briareus_core::ssh_settings::SshSecrets;
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::UI::WindowsAndMessaging::{GWL_STYLE, GetWindowLongPtrW, IDCANCEL, IDOK};

const ROW: &str = r#"{"id":7,"repo":"o/r","host":"fixture.invalid","username":"fixture","port":22,"hasPassword":true,"hasSudoPassword":false}"#;
const SAVED: &str = r#"{"server":{"id":7,"repo":"o/r","host":"fixture.invalid","username":"fixture","port":22,"hasPassword":true,"hasSudoPassword":true}}"#;

fn routes() -> Vec<Route> {
    [
        ("GET", "/settings/ssh/servers"),
        ("POST", "/settings/ssh/servers"),
        ("PUT", "/settings/ssh/servers/{id}"),
        ("GET", "/settings/ssh/servers/{id}/db-credentials"),
    ]
    .iter()
    .map(|(m, p)| Route { method: m.to_string(), path: p.to_string(), access: "admin".to_string() })
    .collect()
}

fn setup(text: &str) -> (ScreenFixture, ScreenRef) {
    let mut f = ScreenFixture::new(routes());
    let row = Json::parse_str(text).expect("the row parses");
    let form = ssh_settings_screen_new(Some(&row), None);
    f.mount(&form);
    form.with(|s, cx| s.visible(cx, true));
    set_g_ssh_tab(ST_SERVER);
    (f, form)
}

pub(crate) fn with_form<R>(form: &ScreenRef, f: impl FnOnce(&mut SshForm, &Cx) -> R) -> R {
    form.with_as(f).expect("the form is idle")
}

pub(crate) fn edit(form: &ScreenRef, field: usize) -> HWND {
    with_form(form, |s, _| s.edits[field].expect("the box exists"))
}

/// C `type`: the box's text, and its change notice.
pub(crate) fn type_text(form: &ScreenRef, field: usize, text: &str) {
    let e = edit(form, field);
    set_edit_text(e, text);
    form.with(|s, cx| s.command(cx, ID_SSH_FIELD + field as i32, EN_CHANGE, e)).expect("the form is idle");
}

#[track_caller]
fn assert_text(form: &ScreenRef, field: usize, expected: &str) {
    assert_eq!(edit_text(edit(form, field)), expected);
}

fn save(form: &ScreenRef) {
    with_form(form, |s, cx| s.save(cx));
}

fn dirty(form: &ScreenRef) -> bool {
    with_form(form, |s, _| s.dirty)
}

#[test]
fn ssh_create_capability_inference_from_current_loaded_list() {
    for mode in 0..3 {
        let mut f = ScreenFixture::new(routes());
        let sidebar = settings::new();
        let client = f.client.clone();
        sidebar
            .with_as(|s: &mut SettingsScreen, _| {
                s.ssh_account = Some(client);
                s.ssh_loaded = true;
                s.ssh = Json::parse_str(match mode {
                    0 => r#"{"list":[]}"#,
                    1 => r#"{"list":[{"hasPassword":false}]}"#,
                    _ => "{}",
                })
                .unwrap();
            })
            .unwrap();
        let defaults = Json::parse_str(r#"{"repo":"o/r","host":"fixture.invalid","username":"fixture","port":22}"#).unwrap();
        let form = ssh_settings_screen_new(None, Some(&defaults));
        with_form(&form, |s, _| {
            assert_eq!(s.secrets.fields[0].offered, mode < 2, "mode {mode}");
            assert_eq!(s.secrets.fields[1].offered, mode == 0, "mode {mode}");
        });
        sidebar.destroy();
        f.mount(&form);
        form.with(|s, cx| s.visible(cx, true));
        if mode < 2 {
            type_text(&form, S_PASSWORD, "fixture login");
        }
        f.state().write_response =
            Some(r#"{"server":{"id":8,"repo":"o/r","host":"fixture.invalid","username":"fixture","port":22,"hasPassword":true}}"#.into());
        save(&form);
        f.pump(1);
        {
            let st = f.state();
            assert_eq!(st.method.as_deref(), Some("POST"));
            assert_eq!(st.url.as_deref(), Some("https://example.com/api/v1/settings/ssh/servers"));
            assert!(st.body.as_ref().unwrap().get("sudoPassword").is_null());
        }
        with_form(&form, |s, _| {
            assert_eq!(s.id, 8.0);
            assert!(!s.secrets.changed());
        });
        assert!(form.has_id("settings-ssh:8"));
        form.destroy();
    }
}

#[test]
fn ssh_masked_controls_keep_replace_and_refill() {
    let (f, form) = setup(ROW);
    assert!(!dirty(&form));
    for field in [S_PASSWORD, S_SUDO_PASSWORD] {
        // SAFETY: reads the style of the form's own box.
        let style = unsafe { GetWindowLongPtrW(edit(&form, field), GWL_STYLE) } as u32;
        assert_ne!(style & ES_PASSWORD, 0);
    }
    type_text(&form, S_LABEL, "Changed");
    f.state().write_response = Some(SAVED.into());
    save(&form);
    f.pump(1);
    {
        let st = f.state();
        assert_eq!(st.method.as_deref(), Some("PUT"));
        assert_eq!(st.url.as_deref(), Some("https://example.com/api/v1/settings/ssh/servers/7"));
        let body = st.body.as_ref().unwrap();
        assert!(body.get("password").is_null());
        assert!(body.get("sudoPassword").is_null());
    }
    type_text(&form, S_PASSWORD, "fixture login");
    type_text(&form, S_SUDO_PASSWORD, "fixture sudo");
    save(&form);
    f.pump(1);
    {
        let st = f.state();
        let body = st.body.as_ref().unwrap();
        assert_eq!(body.get("password").str(), Some("fixture login"));
        assert_eq!(body.get("sudoPassword").str(), Some("fixture sudo"));
    }
    assert_text(&form, S_PASSWORD, "");
    assert_text(&form, S_SUDO_PASSWORD, "");
    with_form(&form, |s, _| {
        assert!(!s.dirty);
        assert!(s.secrets.fields[0].stored);
        assert!(s.secrets.fields[1].stored);
        assert!(s.row.get("password").is_null());
    });
    let doc: Doc = testing::draw(&form);
    assert!(doc.items.iter().all(|i| !i.text.as_deref().unwrap_or("").to_lowercase().contains("fixture login")));
    form.destroy();
}

#[test]
fn ssh_independently_offered_controls_and_removal() {
    for mask in 0..4 {
        let (_f, form) = setup(ROW);
        with_form(&form, |s, _| {
            if mask & 1 == 0 {
                s.row.remove("hasPassword");
            }
            if mask & 2 == 0 {
                s.row.remove("hasSudoPassword");
            }
            s.secrets = SshSecrets::new(&s.row, &Json::Null, false);
        });
        testing::draw(&form);
        with_form(&form, |s, _| {
            assert_eq!(s.laid[S_PASSWORD], mask & 1 != 0);
            assert_eq!(s.laid[S_SUDO_PASSWORD], mask & 2 != 0);
        });
        type_text(&form, S_PASSWORD, "fixture login");
        type_text(&form, S_SUDO_PASSWORD, "fixture sudo");
        let body = with_form(&form, |s, _| s.body()).expect("the body is sent");
        assert_eq!(body.get("password").str().is_some(), mask & 1 != 0);
        assert_eq!(body.get("sudoPassword").str().is_some(), mask & 2 != 0);
        form.destroy();
    }
    let (f, form) = setup(ROW);
    testing::action(&form, ACT_SSH_SECRET, 0);
    assert!(with_form(&form, |s, _| s.secrets.fields[0].remove));
    type_text(&form, S_PASSWORD, "fixture replacement");
    assert!(!with_form(&form, |s, _| s.secrets.fields[0].remove));
    testing::action(&form, ACT_SSH_SECRET, 0);
    assert_text(&form, S_PASSWORD, "");
    f.state().write_response = Some(r#"{"server":{"id":7,"hasPassword":false,"hasSudoPassword":false}}"#.into());
    save(&form);
    f.pump(1);
    assert_eq!(f.state().body.as_ref().unwrap().get("password").str(), Some(""));
    with_form(&form, |s, _| {
        assert!(!s.secrets.fields[0].stored);
        assert!(!s.secrets.fields[0].remove);
    });
    form.destroy();
}

#[test]
fn ssh_refusal_uncertain_and_unconfirmed_saves_retain_drafts() {
    for mode in 0..5 {
        let (f, form) = setup(ROW);
        type_text(&form, S_PASSWORD, "fixture login");
        {
            let mut st = f.state();
            st.write_status = if mode == 0 { 400 } else { 200 };
            st.fail_write = mode == 1;
            st.write_response = Some(
                match mode {
                    2 => r#"{"server":{"id":7}}"#,
                    3 => "{}",
                    4 => r#"{"server":{"id":99,"hasPassword":true}}"#,
                    _ => SAVED,
                }
                .into(),
            );
        }
        save(&form);
        f.pump(1);
        assert_text(&form, S_PASSWORD, "fixture login");
        with_form(&form, |s, _| {
            assert!(s.dirty, "mode {mode}");
            let error = s.error.as_deref().expect("the form says why");
            assert!(!error.to_lowercase().contains("fixture login"));
        });
        assert_eq!(f.writes(), 1);
        form.destroy();
    }
}

#[test]
fn ssh_completion_preserves_newer_secret_and_unrelated_edits() {
    let (f, form) = setup(ROW);
    type_text(&form, S_PASSWORD, "fixture login");
    type_text(&form, S_SUDO_PASSWORD, "fixture sudo");
    {
        let mut st = f.state();
        st.write_response = Some(SAVED.into());
        st.block_write = true;
    }
    save(&form);
    assert!(f.entered().wait(10000));
    type_text(&form, S_PASSWORD, "newer draft");
    type_text(&form, S_LABEL, "New label");
    f.resume().set();
    f.pump(1);
    assert_text(&form, S_PASSWORD, "newer draft");
    assert_text(&form, S_SUDO_PASSWORD, "");
    assert_text(&form, S_LABEL, "New label");
    assert!(dirty(&form));
    form.destroy();
}

#[test]
fn ssh_database_password_acknowledgement_preserves_newer_edits() {
    for mode in 0..3 {
        let (f, form) = setup(ROW);
        type_text(&form, S_DBUSER, "fixture-db");
        type_text(&form, S_DBPASS, "submitted password");
        {
            let mut st = f.state();
            st.write_response = Some(r#"{"server":{"id":7,"repo":"o/r","host":"fixture.invalid","username":"fixture","port":22,"hasDbCredentials":true,"hasPassword":true,"hasSudoPassword":false}}"#.into());
            st.block_write = true;
        }
        save(&form);
        assert!(f.entered().wait(10000));
        type_text(&form, S_LABEL, "New label");
        if mode != 0 {
            type_text(&form, S_DBPASS, "newer password");
        }
        if mode == 2 {
            type_text(&form, S_DBPASS, "submitted password");
        }
        f.resume().set();
        f.pump(1);
        let expected = match mode {
            0 => "",
            1 => "newer password",
            _ => "submitted password",
        };
        assert_text(&form, S_DBPASS, expected);
        assert_text(&form, S_LABEL, "New label");
        assert!(dirty(&form));
        let body = with_form(&form, |s, _| s.body()).expect("the body is sent");
        if mode == 0 {
            assert!(body.get("dbPassword").is_null());
        } else {
            assert_eq!(body.get("dbPassword").str(), Some(expected));
        }
        form.destroy();
    }
}

#[test]
fn ssh_save_scope_and_cancellation_on_navigation() {
    for mode in 0..3 {
        let (f, form) = setup(ROW);
        type_text(&form, S_PASSWORD, "fixture login");
        {
            let mut st = f.state();
            st.write_response = Some(SAVED.into());
            st.block_write = true;
        }
        save(&form);
        assert!(f.entered().wait(10000));
        let mut next = None;
        match mode {
            0 => {
                form.destroy();
                next = Some(ssh_settings_screen_new(Some(&Json::parse_str(ROW).unwrap()), None));
            }
            1 => with_store(|s| s.client = None),
            _ => with_store(|s| s.device.id = "different-device".to_string()),
        }
        f.resume().set();
        f.pump(1);
        if let Some(next) = next {
            with_form(&next, |s, _| {
                assert!(!s.dirty);
                assert_eq!(s.secrets.fields[0].bytes(), 0);
            });
            next.destroy();
        } else {
            assert_text(&form, S_PASSWORD, "fixture login");
            assert!(dirty(&form));
            let client = f.client.clone();
            with_store(|s| {
                s.client = Some(client);
                s.device.id = String::new();
            });
            form.destroy();
        }
    }
}

/// Not in the C suite: with the form shown in a pane, the change notices its own fills send arrive after the callback
/// that filled (the pane defers them), and must not count as edits.
#[test]
fn ssh_deferred_fill_notices_are_no_edits() {
    let mut f = ScreenFixture::new(routes());
    let form = ssh_settings_screen_new(Some(&Json::parse_str(ROW).unwrap()), None);
    let pane = f.mount(&form);
    pane.push(form.clone());
    assert!(with_form(&form, |s, _| s.edits[S_LABEL].is_some()));
    assert!(!dirty(&form));
    type_text(&form, S_LABEL, "Changed");
    assert!(dirty(&form));
    f.state().write_response = Some(r#"{"server":{"id":7,"label":"Saved label","repo":"o/r","host":"fixture.invalid","username":"fixture","port":22,"hasPassword":true,"hasSudoPassword":false}}"#.into());
    save(&form);
    f.pump(1);
    assert_text(&form, S_LABEL, "Saved label");
    assert!(!dirty(&form));
    pane.set_root(None);
}

/// What navigates away: its action asks the form's leave guard, as the pane does.
struct Navigation {
    form: ScreenRef,
    leave: std::rc::Rc<std::cell::Cell<Option<bool>>>,
}
impl Screen for Navigation {
    fn layout(&mut self, _cx: &Cx, _doc: &mut Doc) {}
    fn action(&mut self, _cx: &Cx, _action: i32, _arg: isize, _pt: POINT) {
        self.leave.set(self.form.with(|s, cx| s.can_leave(cx)));
    }
}

#[test]
fn ssh_draft_discard_confirmation() {
    let (_f, form) = setup(ROW);
    type_text(&form, S_PASSWORD, "fixture login");
    let leave = std::rc::Rc::new(std::cell::Cell::new(None));
    let navigation = ScreenRef::new(None, Navigation { form: form.clone(), leave: leave.clone() });
    for (i, answer) in [IDCANCEL, IDOK].into_iter().enumerate() {
        modal_answer(&navigation, 1, 0, answer.0, None);
        assert_eq!(leave.get(), Some(i != 0));
        if i == 0 {
            assert_text(&form, S_PASSWORD, "fixture login");
        }
    }
    assert_text(&form, S_PASSWORD, "");
    assert!(!with_form(&form, |s, _| s.secrets.changed()));
    form.destroy();
}

const MONITOR_PATH: &str = "/settings/ssh/servers/{id}/monitor-token";
const MONITOR_URL: &str = "https://example.com/api/v1/settings/ssh/servers/7/monitor-token";
const MONITOR_CONFIG: &str = r#"{"serverId":7,"endpoint":"https://example.com/api/v1/telemetry/ssh/7/samples","token":"fixture-monitor-token","intervalSeconds":60,"retentionHours":24}"#;

fn monitor_route(method: &str) -> Route {
    Route { method: method.into(), path: MONITOR_PATH.into(), access: "admin".into() }
}

fn copyable_config(form: &ScreenRef) -> Option<Json> {
    testing::draw(form).items.iter().find_map(|item| {
        (item.action == ACTION_COPY_CODE).then_some(item.copy.as_deref()).flatten().and_then(Json::parse_str)
    })
}

#[test]
fn ssh_monitor_actions_require_confirmation_and_send_only_the_server_id_in_the_path() {
    let (f, form) = setup(ROW);
    with_store(|s| s.routes.extend([monitor_route("POST"), monitor_route("DELETE")]));
    for (i, (action, method, answer)) in [
        (ACT_SSH_MONITOR_ISSUE, "POST", MONITOR_CONFIG),
        (ACT_SSH_MONITOR_REVOKE, "DELETE", r#"{"ok":true}"#),
    ].into_iter().enumerate() {
        f.state().write_response = Some(answer.into());
        let doc = testing::draw(&form);
        let arg = doc.items.iter().find(|item| item.action == action && item.hand).expect("the enabled control").arg;
        modal_answer(&form, action, arg, IDCANCEL.0, None);
        assert!(!with_form(&form, |s, _| s.write_pending()));
        assert_eq!(f.writes(), i);
        modal_answer(&form, action, arg, IDOK.0, None);
        f.pump(1);
        assert_eq!(f.writes(), i + 1);
        {
            let st = f.state();
            assert_eq!(st.method.as_deref(), Some(method));
            assert_eq!(st.url.as_deref(), Some(MONITOR_URL));
            assert_eq!(st.body, (method == "POST").then(Json::object));
        }
        assert_eq!(with_form(&form, |s, _| s.row.get("monitoringEnabled").bool_is(true)), i == 0);
        assert_eq!(copyable_config(&form), (i == 0).then(|| Json::parse_str(MONITOR_CONFIG).unwrap()));
    }
    form.destroy();
}

#[test]
fn ssh_monitor_config_disappears_after_leaving_the_form() {
    let (f, form) = setup(ROW);
    with_store(|s| s.routes.push(monitor_route("POST")));
    f.state().write_response = Some(MONITOR_CONFIG.into());
    let pane = form.pane().unwrap();
    pane.set_root(Some(form.clone()));
    modal_answer(&form, ACT_SSH_MONITOR_ISSUE, 0, IDOK.0, None);
    f.pump(1);
    assert!(testing::draw(&form).items.iter().any(|i| i.text.as_deref().is_some_and(|t| t.contains("fixture-monitor-token"))));
    assert_eq!(copyable_config(&form).unwrap()["token"].str(), Some("fixture-monitor-token"));
    let body = with_form(&form, |s, _| s.body().unwrap());
    assert!(!body.serialize(false).contains("fixture-monitor-token"));
    assert!(!body.has_key("monitoringEnabled"));
    pane.push(crate::screens::placeholder_screen_new());
    pane.pop();
    assert!(copyable_config(&form).is_none());
    let saved = Json::parse_str(ROW).unwrap();
    let reopened = ssh_settings_screen_new(Some(&saved), None);
    pane.set_root(Some(reopened.clone()));
    assert!(copyable_config(&reopened).is_none());
    assert!(testing::draw(&reopened).items.iter().all(|i| !i.text.as_deref().is_some_and(|t| t.contains("fixture-monitor-token"))));
    pane.set_root(None);
}

#[test]
fn ssh_monitor_issue_survives_covering_the_form_and_blocks_leaving_until_done() {
    let (f, form) = setup(ROW);
    with_store(|s| s.routes.push(monitor_route("POST")));
    {
        let mut st = f.state();
        st.write_response = Some(MONITOR_CONFIG.into());
        st.block_write = true;
    }
    let pane = form.pane().unwrap();
    pane.set_root(Some(form.clone()));
    modal_answer(&form, ACT_SSH_MONITOR_ISSUE, 0, IDOK.0, None);
    assert!(f.entered().wait(10000));
    assert!(!pane.can_leave());

    pane.push(crate::screens::placeholder_screen_new());
    f.resume().set();
    f.pump(1);
    pane.pop();
    assert_eq!(pane.top().as_ref(), Some(&form));
    assert_eq!(copyable_config(&form), Json::parse_str(MONITOR_CONFIG));
    assert!(pane.can_leave());
    assert_eq!(f.writes(), 1);
    pane.set_root(None);
}

#[test]
fn ssh_monitor_issue_refusal_shows_the_error_and_keeps_unsaved_edits() {
    let (f, form) = setup(ROW);
    with_store(|s| s.routes.push(monitor_route("POST")));
    type_text(&form, S_LABEL, "Unsaved label");
    {
        let mut st = f.state();
        st.write_status = 400;
        st.write_response = Some(r#"{"error":"Set PUBLIC_BASE_URL to the core's public HTTPS address first"}"#.into());
    }
    modal_answer(&form, ACT_SSH_MONITOR_ISSUE, 0, IDOK.0, None);
    f.pump(1);
    assert!(testing::draw(&form).items.iter().any(|i| i.text.as_deref().is_some_and(|t| t.contains("PUBLIC_BASE_URL"))));
    assert!(copyable_config(&form).is_none());
    assert_text(&form, S_LABEL, "Unsaved label");
    assert!(dirty(&form));
    form.destroy();
}

#[test]
fn ssh_monitor_controls_need_an_existing_server_admin_permission_and_each_route() {
    for (permission, existing, issue, revoke) in [
        ("admin", true, true, false), ("admin", true, false, true),
        ("admin", false, true, true), ("manage", true, true, true), ("read", true, true, true),
    ] {
        let row = Json::parse_str(ROW).unwrap();
        let mut catalog = routes();
        // A permissive catalog still cannot expose monitoring writes to a non-admin.
        for route in &mut catalog {
            route.access = "read".into();
        }
        for (present, method) in [(issue, "POST"), (revoke, "DELETE")] {
            if present {
                catalog.push(Route { access: "read".into(), ..monitor_route(method) });
            }
        }
        let mut f = ScreenFixture::new(catalog);
        f.set_permission(permission);
        let form = ssh_settings_screen_new(existing.then_some(&row), None);
        f.mount(&form);
        form.with(|s, cx| s.visible(cx, true));
        set_g_ssh_tab(ST_SERVER);
        let doc = testing::draw(&form);
        for (action, present) in [(ACT_SSH_MONITOR_ISSUE, issue), (ACT_SSH_MONITOR_REVOKE, revoke)] {
            assert_eq!(doc.items.iter().any(|item| item.action == action), permission == "admin" && existing && present);
        }
        form.destroy();
    }
}
