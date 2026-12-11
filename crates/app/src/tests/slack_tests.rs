use crate::doc::Doc;
use crate::screens::{ScreenRef, projects};
use crate::screens::settings::{self, slack as settings_slack};
use crate::testing::{self, ScreenFixture};
use briareus_core::json::Json;
use briareus_core::models::Route;
use windows::Win32::UI::WindowsAndMessaging::{GWL_STYLE, GetDlgItem, GetWindowLongW, IDCANCEL, IDOK};

const WORKSPACE_PATH: &str = "/settings/slack/workspaces";
const WORKSPACE_ITEM: &str = "/settings/slack/workspaces/{id}";
const SAVED: &str = r#"{"workspace":{"id":1791403200000,"label":"Team Slack","team":"Acme","user":"sam","hasToken":true,"hasSigningSecret":true,"token":"unexpected-token","signingSecret":"unexpected-secret"}}"#;
const WORKSPACES: &str = r#"{"workspaces":[{"id":1791403200000,"label":"Team Slack","user":"sam","hasToken":true,"token":"unexpected-token"}],"defaults":{"label":""}}"#;

fn route(method: &str, path: &str) -> Route {
    // Advertise read access to every stub route so local write permission checks are exercised independently.
    Route { method: method.into(), path: path.into(), access: "read".into() }
}

fn settings_routes() -> Vec<Route> {
    [("GET", WORKSPACE_PATH), ("POST", WORKSPACE_PATH), ("PUT", WORKSPACE_ITEM), ("DELETE", WORKSPACE_ITEM)]
        .into_iter().map(|(method, path)| route(method, path)).collect()
}

fn expect_write(f: &ScreenFixture, method: &str, path: &str, body: Option<&str>) {
    let state = f.state();
    assert_eq!(state.method.as_deref(), Some(method));
    assert_eq!(state.url.as_deref(), Some(format!("https://example.com/api/v1{path}").as_str()));
    assert_eq!(state.body, body.and_then(Json::parse_str));
}

fn listed_workspace() -> briareus_core::slack::Workspace {
    briareus_core::slack::Workspace::saved(&Json::parse_str(SAVED).unwrap()).unwrap()
}

fn show_form(f: &mut ScreenFixture, existing: bool) -> ScreenRef {
    let s = settings_slack::new(existing.then(listed_workspace));
    f.mount(&s);
    s.with(|s, cx| s.visible(cx, true));
    s
}

fn form_field(s: &ScreenRef, index: i32) -> windows::Win32::Foundation::HWND {
    let hwnd = s.with(|_, cx| cx.hwnd().unwrap()).unwrap();
    // SAFETY: a plain query for the form's child edit.
    unsafe { GetDlgItem(Some(hwnd), settings_slack::FIELD_ID + index) }.expect("workspace field")
}

fn type_field(s: &ScreenRef, index: i32, text: &str) {
    settings::internal::set_edit_text(form_field(s, index), text);
}

fn doc_excludes_secrets(doc: &Doc) {
    assert!(doc.items.iter().flat_map(|i| [&i.text, &i.tip]).flatten().all(|s| {
        ["test-user-token", "test-signing-secret", "unexpected-token", "unexpected-secret"].iter().all(|secret| !s.contains(secret))
    }));
}

#[test]
fn settings_creates_updates_and_confirms_before_deleting_a_workspace() {
    let mut f = ScreenFixture::new(settings_routes());
    f.state().write_response = Some(SAVED.into());
    let s = show_form(&mut f, false);
    type_field(&s, 0, "Team Slack");
    type_field(&s, 1, "test-user-token");
    type_field(&s, 2, "test-signing-secret");
    for index in [1, 2] {
        // SAFETY: reads the style of the form's child edit.
        let style = unsafe { GetWindowLongW(form_field(&s, index), GWL_STYLE) };
        assert_ne!(style as u32 & settings::github_internal::ES_PASSWORD, 0);
    }
    doc_excludes_secrets(&testing::draw(&s));
    testing::click(&s, "Save workspace");
    f.pump(1);
    expect_write(&f, "POST", WORKSPACE_PATH, Some(r#"{"label":"Team Slack","token":"test-user-token","signingSecret":"test-signing-secret"}"#));
    assert!(s.has_id("settings-slack:1791403200000"));
    assert!(settings::internal::edit_text(form_field(&s, 1)).is_empty());
    assert!(settings::internal::edit_text(form_field(&s, 2)).is_empty());
    doc_excludes_secrets(&testing::draw(&s));
    type_field(&s, 0, "New label");
    testing::click(&s, "Save workspace");
    f.pump(1);
    let path = "/settings/slack/workspaces/1791403200000";
    expect_write(&f, "PUT", path, Some(r#"{"label":"New label"}"#));
    testing::modal_answer(&s, settings_slack::DELETE, 0, IDCANCEL.0, None);
    assert_eq!(f.writes(), 2);
    f.state().write_response = Some(r#"{"ok":true}"#.into());
    testing::modal_answer(&s, settings_slack::DELETE, 0, IDOK.0, None);
    f.pump(1);
    expect_write(&f, "DELETE", path, None);
    assert_eq!(f.writes(), 3);
    s.destroy();
}

#[test]
fn settings_lists_public_workspaces_for_admins_and_gates_the_add_control() {
    for (permission, read, create) in [("admin", true, true), ("admin", true, false), ("admin", false, true), ("manage", true, true)] {
        let mut routes = settings_routes();
        routes.retain(|r| match r.method.as_str() { "GET" => read, "POST" => create, _ => true });
        let f = ScreenFixture::new(routes);
        f.set_permission(permission);
        f.state().read_response = Some(WORKSPACES.into());
        let s = settings::new();
        s.with(|s, cx| s.visible(cx, true));
        let offered = permission == "admin" && read;
        if offered {
            f.pump(1);
        }
        let doc = testing::draw(&s);
        assert_eq!(testing::find(&doc, "Team Slack\nsam").is_some(), offered);
        assert_eq!(doc.items.iter().any(|i| i.action == settings_slack::ADD), offered && create);
        assert_eq!(f.reads(), usize::from(offered));
        doc_excludes_secrets(&doc);
        s.destroy();
    }
}

#[test]
fn settings_hides_and_blocks_save_and_delete_controls_independently() {
    for (permission, existing, missing) in [("manage", false, ""), ("manage", true, ""), ("admin", false, "POST"), ("admin", true, "PUT"), ("admin", true, "DELETE")] {
        let mut routes = settings_routes();
        routes.retain(|r| r.method != missing);
        let mut f = ScreenFixture::new(routes);
        f.set_permission(permission);
        let s = show_form(&mut f, existing);
        let doc = testing::draw(&s);
        let save = permission == "admin" && !matches!(missing, "POST" | "PUT");
        let delete = existing && permission == "admin" && missing != "DELETE";
        assert_eq!(testing::find(&doc, "Save workspace").is_some(), save);
        assert_eq!(testing::find(&doc, "Delete workspace").is_some(), delete);
        if !save {
            testing::action(&s, settings_slack::SAVE, 0);
        }
        if !delete {
            testing::action(&s, settings_slack::DELETE, 0);
        }
        assert_eq!(f.writes(), 0);
        s.destroy();
    }
}

#[test]
fn sidebar_offers_findings_for_slack_approvals_without_a_slack_inbox() {
    let f = ScreenFixture::new(vec![Route { method: "GET".into(), path: "/slack/requests".into(), access: "manage".into() }]);
    let sidebar = projects::new();
    let doc = testing::draw(&sidebar);
    assert!(testing::find(&doc, "Slack").is_none());
    assert!(doc.items.iter().any(|i| i.action == projects::ACT_FINDINGS));
    f.set_permission("read");
    let doc = testing::draw(&sidebar);
    assert!(!doc.items.iter().any(|i| i.action == projects::ACT_FINDINGS));
}
