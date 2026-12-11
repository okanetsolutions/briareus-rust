//! The settings sidebar (screens/settings/{mod,loading,rows,sidebar_view}.rs): the selection case of
//! tests/app_common_tests.c (`test_settings_selection_follows_registered_owner`), and the sidebar's lists, gating and
//! project order as screen_settings_sidebar_view.c and screen_settings_loading.c lay them out.

use crate::pane::Pane;
use crate::screens::settings::internal::{ACT_MOVE_DOWN, ACT_MOVE_UP, ACT_NEW_PROJECT, ACT_OPEN_PROJECT};
use crate::screens::settings::{self, SettingsScreen, forge_form_id, form_id, is_form_id, settings_select_id, ssh_form_id};
use crate::testing::{self, ScreenFixture};
use briareus_core::models::Route;

fn routes(access: &str) -> Vec<Route> {
    [("GET", "/settings/projects"), ("POST", "/settings/projects"), ("PUT", "/settings/projects/order"), ("GET", "/settings/ssh/servers")]
        .iter()
        .map(|(m, p)| Route { method: m.to_string(), path: p.to_string(), access: access.to_string() })
        .collect()
}

const PROJECTS: &str = r#"{"projects":[{"id":3,"repo":"o/a","label":"Alpha"},{"id":5,"repo":"o/b","enabled":false},{"id":9,"repo":"o/c"}],"defaults":{"enabled":true}}"#;

fn loaded(f: &mut ScreenFixture) -> crate::screens::ScreenRef {
    f.state().read_response = Some(PROJECTS.to_string());
    let s = settings::new();
    f.mount(&s);
    s.with(|s, cx| s.visible(cx, true));
    f.pump(2);
    s
}

#[test]
fn settings_selection_follows_registered_owner() {
    let f = ScreenFixture::new(routes("admin"));
    settings_select_id(Some("before-settings"));
    let sidebar = Pane::create(f.dispatcher, true);
    let s = settings::new();
    s.set_pane(Some(&sidebar));
    settings_select_id(Some("settings-mcp:456"));
    assert_eq!(sidebar.selected_id().as_deref(), Some("settings-mcp:456"));
    settings_select_id(None);
    assert_eq!(sidebar.selected_id(), None);
    settings_select_id(Some("settings-project:9"));
    s.destroy();
    settings_select_id(Some("after-settings"));
    assert_eq!(sidebar.selected_id().as_deref(), Some("settings-project:9"));
    sidebar.destroy();
}

#[test]
fn settings_form_ids() {
    assert_eq!(form_id(0), "settings-project:new");
    assert_eq!(form_id(4), "settings-project:4");
    assert_eq!(ssh_form_id(1791403200000.0), "settings-ssh:1791403200000");
    assert_eq!(forge_form_id(0.0), "settings-forge:new");
    for id in [
        "settings-project:1", "settings-provider:new", "settings-github:2", "settings-envoyer:1791403200000",
        "settings-mcp:3", "settings-home", "settings-personal-connections", "settings-slack:new", "settings-slack:8",
        "mail-settings", "mail-settings:4",
    ] {
        assert!(is_form_id(Some(id)), "{id}");
    }
    assert!(!is_form_id(Some("settings")) && !is_form_id(Some("ssh-servers")) && !is_form_id(None));
}

#[test]
fn settings_sidebar_lists_the_projects_with_their_arrows() {
    let mut f = ScreenFixture::new(routes("admin"));
    let s = loaded(&mut f);
    let doc = testing::draw(&s);
    assert!(testing::find(&doc, "\u{2190} Back to sessions").is_some());
    assert!(testing::find(&doc, "Alpha\no/a").is_some());
    // A row without a label shows its repository twice: as the label and under it.
    assert!(testing::find(&doc, "o/b\no/b").is_some());
    assert_eq!(doc.items.iter().filter(|i| i.action == ACT_OPEN_PROJECT).count(), 3);
    assert!(doc.items.iter().any(|i| i.action == ACT_NEW_PROJECT));
    // The first row cannot go up and the last cannot go down; their arrows still take the click.
    let ups: Vec<_> = doc.items.iter().filter(|i| i.tip.as_deref() == Some("Move up")).collect();
    assert_eq!(ups.len(), 3);
    assert_ne!(ups[0].action, ACT_MOVE_UP);
    assert_eq!(ups[1].action, ACT_MOVE_UP);
    assert!(testing::find(&doc, "Loading projects\u{2026}").is_none());
    let rows = settings::settings_project_rows().expect("the sidebar is up");
    assert_eq!(rows.count(), 3);
    s.destroy();
    assert!(settings::settings_project_rows().is_none());
}

#[test]
fn settings_sidebar_moves_a_project_down_the_list() {
    let mut f = ScreenFixture::new(routes("admin"));
    let s = loaded(&mut f);
    f.state().write_response = Some(r#"{"projects":[{"id":5,"repo":"o/b"},{"id":3,"repo":"o/a"},{"id":9,"repo":"o/c"}]}"#.to_string());
    testing::action(&s, ACT_MOVE_DOWN, 0);
    // The arrows are off until the server answers, so a second move is not sent.
    testing::action(&s, ACT_MOVE_DOWN, 1);
    f.pump(1);
    assert_eq!(f.writes(), 1);
    assert_eq!(f.state().method.as_deref(), Some("PUT"));
    assert_eq!(f.state().url.as_deref(), Some("https://example.com/api/v1/settings/projects/order"));
    let ids: Vec<f64> = f.state().body.as_ref().expect("a body").get("ids").items().iter().filter_map(|v| v.num()).collect();
    assert_eq!(ids, [5.0, 3.0, 9.0]);
    let first = s.with_as(|s: &mut SettingsScreen, _| s.projects.get("list").at(0).get("id").int_or(0)).unwrap();
    assert_eq!(first, 5);
    // The end of the list goes no further.
    testing::action(&s, ACT_MOVE_DOWN, 2);
    testing::action(&s, ACT_MOVE_UP, 0);
    assert_eq!(f.writes(), 1);
}

#[test]
fn settings_sidebar_explains_a_token_without_admin_access() {
    let mut f = ScreenFixture::new(routes("admin"));
    f.set_permission("manage");
    let s = settings::new();
    f.mount(&s);
    s.with(|s, cx| s.visible(cx, true));
    let doc = testing::draw(&s);
    for section in ["Project settings", "SSH servers"] {
        assert!(doc.items.iter().any(|i| i.text.as_deref().is_some_and(|t| {
            t.starts_with(section) && t.contains("token is manage")
                && t.contains("npm run create-token -- --label Desktop --permission admin")
        })));
    }
    assert!(doc.items.iter().all(|i| [&i.text, &i.tip].into_iter().flatten().all(|t| !t.contains("web dashboard"))));
    assert!(!doc.items.iter().any(|i| i.action == ACT_NEW_PROJECT));
    assert_eq!(f.reads(), 0);
}

#[test]
fn settings_sidebar_says_when_the_server_has_no_projects() {
    let mut f = ScreenFixture::new(routes("admin"));
    f.state().read_response = Some(r#"{"projects":[],"defaults":{}}"#.to_string());
    let s = settings::new();
    f.mount(&s);
    s.with(|s, cx| s.visible(cx, true));
    assert!(testing::find(&testing::draw(&s), "Loading projects\u{2026}").is_some());
    f.pump(2);
    let doc = testing::draw(&s);
    assert!(testing::find(&doc, "No projects yet. \u{FF0B} New adds a repository sessions can be started against.").is_some());
    assert!(testing::find(&doc, "No SSH servers registered. \u{FF0B} New lets a project's sessions run commands on one, with approval.").is_some());
}

const ENVOYER_ACCOUNT: &str = r#"{"id":1791403200000,"label":"Production","repo":"o/a","token":"fixture-response-secret"}"#;

fn envoyer_routes() -> Vec<Route> {
    [
        ("GET", "/settings/envoyer/accounts"), ("POST", "/settings/envoyer/accounts"),
        ("PUT", "/settings/envoyer/accounts/{id}"), ("DELETE", "/settings/envoyer/accounts/{id}"),
    ].into_iter().map(|(method, path)| Route { method: method.into(), path: path.into(), access: "admin".into() }).collect()
}

fn envoyer_sidebar_routes() -> Vec<Route> {
    let mut routes = envoyer_routes();
    // Keep the Projects section available while testing Envoyer's own permission checks.
    routes.push(Route { method: "GET".into(), path: "/settings/projects".into(), access: "read".into() });
    routes
}

fn envoyer_edit(form: &crate::screens::ScreenRef, field: usize, value: &str) -> windows::Win32::Foundation::HWND {
    use crate::screens::settings::envoyer::{EnvoyerForm, FIELD_ID};
    use crate::screens::settings::github_internal::{EN_CHANGE, FieldForm};
    use crate::screens::settings::internal::set_edit_text;

    let edit = form.with_as(|s: &mut EnvoyerForm, _| s.field_edit(field).expect("edit control exists")).unwrap();
    set_edit_text(edit, value);
    form.with(|s, cx| s.command(cx, FIELD_ID + field as i32, EN_CHANGE, edit)).unwrap();
    edit
}

#[test]
fn envoyer_create_and_update_send_only_editable_values() {
    use crate::screens::settings::envoyer::{self, SAVE};
    use crate::screens::settings::github_internal::{ES_PASSWORD, FieldForm};
    use crate::screens::settings::internal::edit_text;
    use briareus_core::json::Json;
    use windows::Win32::UI::WindowsAndMessaging::{GWL_STYLE, GetWindowLongPtrW};

    let mut f = ScreenFixture::new(envoyer_routes());
    let form = envoyer::new(None);
    f.mount(&form);
    form.with(|s, cx| s.visible(cx, true)).unwrap();
    envoyer_edit(&form, 0, " Production ");
    envoyer_edit(&form, 1, "o/a");
    testing::action(&form, SAVE, 0);
    assert_eq!(f.writes(), 0);
    let token = envoyer_edit(&form, 2, "fixture-write-only");
    // SAFETY: this is the form's live native edit.
    assert_ne!(unsafe { GetWindowLongPtrW(token, GWL_STYLE) } & ES_PASSWORD as isize, 0);
    f.state().write_response = Some(format!(r#"{{"account":{ENVOYER_ACCOUNT}}}"#));
    testing::action(&form, SAVE, 0);
    f.pump(1);
    {
        let state = f.state();
        assert_eq!(state.method.as_deref(), Some("POST"));
        assert_eq!(state.url.as_deref(), Some("https://example.com/api/v1/settings/envoyer/accounts"));
        let expected = Json::parse_str(r#"{"label":"Production","repo":"o/a","token":"fixture-write-only"}"#);
        assert_eq!(state.body.as_ref(), expected.as_ref());
    }
    assert_eq!(form.current_id().as_deref(), Some("settings-envoyer:1791403200000"));
    assert!(edit_text(token).is_empty());
    let doc = testing::draw(&form);
    assert!(doc.items.iter().flat_map(|i| [&i.text, &i.tip]).flatten().all(|t| !t.contains("fixture-response-secret")));

    envoyer_edit(&form, 0, "Updated");
    let updated = ENVOYER_ACCOUNT.replace("Production", "Updated");
    f.state().write_response = Some(format!(r#"{{"account":{updated}}}"#));
    testing::action(&form, SAVE, 0);
    f.pump(1);
    {
        let state = f.state();
        assert_eq!(state.method.as_deref(), Some("PUT"));
        assert_eq!(state.url.as_deref(), Some("https://example.com/api/v1/settings/envoyer/accounts/1791403200000"));
        let expected = Json::parse_str(r#"{"label":"Updated","repo":"o/a"}"#);
        assert_eq!(state.body.as_ref(), expected.as_ref());
    }
    let token = form.with_as(|s: &mut envoyer::EnvoyerForm, _| s.field_edit(2).unwrap()).unwrap();
    assert!(edit_text(token).is_empty());
    form.destroy();
}

#[test]
fn envoyer_account_delete_requires_confirmation() {
    use crate::screens::settings::envoyer::{self, DELETE};
    use briareus_core::{envoyer::Account, json::Json};
    use windows::Win32::UI::WindowsAndMessaging::{IDCANCEL, IDOK};

    let mut f = ScreenFixture::new(envoyer_routes());
    let row = Account::parse(&Json::parse_str(ENVOYER_ACCOUNT).unwrap()).unwrap();
    let form = envoyer::new(Some(row));
    f.mount(&form);
    f.state().write_response = Some(r#"{"ok":true}"#.into());
    testing::modal_answer(&form, DELETE, 0, IDCANCEL.0, None);
    assert_eq!(form.with(|s, cx| s.can_leave(cx)), Some(true));
    assert_eq!(f.writes(), 0);
    testing::modal_answer(&form, DELETE, 0, IDOK.0, None);
    f.pump(1);
    {
        let state = f.state();
        assert_eq!(state.writes, 1);
        assert_eq!(state.method.as_deref(), Some("DELETE"));
        assert_eq!(state.url.as_deref(), Some("https://example.com/api/v1/settings/envoyer/accounts/1791403200000"));
        assert!(state.body.is_none());
    }
    form.destroy();
}

#[test]
fn envoyer_account_section_and_form_controls_are_admin_route_gated() {
    use crate::screens::HeaderInfo;
    use crate::screens::settings::envoyer::{self, DELETE, SAVE};
    use crate::screens::settings::internal::ACT_NEW_ENVOYER;
    use crate::store::with_store;
    use briareus_core::{envoyer::Account, json::Json};

    let mut f = ScreenFixture::new(envoyer_sidebar_routes());
    let sidebar = settings::new();
    f.mount(&sidebar);
    f.state().read_response = Some(format!(r#"{{"projects":[],"accounts":[{ENVOYER_ACCOUNT}]}}"#));
    sidebar.with(|s, cx| s.visible(cx, true)).unwrap();
    f.pump(2);
    let doc = testing::draw(&sidebar);
    assert!(testing::find(&doc, "Production\no/a").is_some());
    assert!(doc.items.iter().flat_map(|i| [&i.text, &i.tip]).flatten().all(|t| !t.contains("fixture-response-secret")));
    let has_new = || testing::draw(&sidebar).items.iter().any(|i| i.action == ACT_NEW_ENVOYER);
    assert!(has_new());

    let form = envoyer::new(Account::parse(&Json::parse_str(ENVOYER_ACCOUNT).unwrap()));
    let buttons = || {
        let mut header = HeaderInfo::default();
        form.with(|s, cx| s.header(cx, &mut header)).unwrap();
        header.buttons.into_iter().map(|b| b.action).collect::<Vec<_>>()
    };
    assert!(buttons().contains(&SAVE) && buttons().contains(&DELETE));
    with_store(|s| s.routes.retain(|r| r.method != "POST" && r.method != "DELETE"));
    assert!(!has_new());
    assert!(buttons().contains(&SAVE) && !buttons().contains(&DELETE));
    with_store(|s| s.routes.retain(|r| r.method != "PUT"));
    assert!(!buttons().contains(&SAVE));
    with_store(|s| {
        s.routes = envoyer_sidebar_routes();
        for route in s.routes.iter_mut().filter(|r| r.path.starts_with("/settings/envoyer/")) {
            route.access = "manage".into();
        }
    });
    for permission in ["manage", "read"] {
        f.set_permission(permission);
        assert!(testing::find(&testing::draw(&sidebar), "Envoyer accounts").is_none());
        f.pump(1); // Changing permission reloads Projects.
        assert!(buttons().is_empty());
    }
    f.set_permission("admin");
    with_store(|s| s.routes.retain(|r| r.method != "GET" || r.path != "/settings/envoyer/accounts"));
    assert!(testing::find(&testing::draw(&sidebar), "Envoyer accounts").is_none());
    f.pump(1);
    assert!(buttons().is_empty());
    form.destroy();
    sidebar.destroy();
}

#[test]
fn envoyer_accounts_reload_when_the_client_or_device_changes() {
    use crate::store::with_store;
    use briareus_core::api::{ApiClient, ServerAddress};
    use std::sync::Arc;

    let mut f = ScreenFixture::new(envoyer_sidebar_routes());
    let sidebar = settings::new();
    f.mount(&sidebar);
    let switch_rows = |label: &str, repo: &str| {
        f.state().read_response = Some(format!(
            r#"{{"projects":[],"accounts":[{{"id":1791403200000,"label":"{label}","repo":"{repo}"}}]}}"#
        ));
    };
    let show = |shown| sidebar.with(|s, cx| s.visible(cx, shown)).unwrap();
    let row_is_visible = |text| testing::find(&testing::draw(&sidebar), text).is_some();

    switch_rows("Server A", "o/a");
    show(true);
    f.pump(2);
    assert!(row_is_visible("Server A\no/a"));

    show(false);
    let address = ServerAddress::parse("https://other.example.com").unwrap();
    let client = Arc::new(ApiClient::new(&address, testing::FIXTURE_TOKEN).unwrap());
    client.set_transport(f.transport.clone());
    with_store(|s| s.client = Some(client));
    switch_rows("Server B", "o/b");
    show(true);
    assert!(!row_is_visible("Server A\no/a"));
    f.pump(2);
    assert!(row_is_visible("Server B\no/b"));
    assert!(!row_is_visible("Server A\no/a"));

    show(false);
    with_store(|s| s.device.id = "another-device".into());
    switch_rows("Other device", "o/c");
    show(true);
    assert!(!row_is_visible("Server B\no/b"));
    f.pump(2);
    assert!(row_is_visible("Other device\no/c"));
    assert!(!row_is_visible("Server B\no/b"));
    assert_eq!(f.reads(), 6);
    sidebar.destroy();
}
