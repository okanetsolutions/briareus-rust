use crate::app;
use crate::dialogs::ids::IDC_TITLE;
use crate::screens::settings::internal::ACT_PERSONAL_CONNECTIONS;
use crate::screens::{ScreenRef, home_assistant, settings};
use crate::store::{self, with_store};
use crate::testing::{ScreenFixture, action, click, draw, find, modal_answer};
use briareus_core::json::Json;
use briareus_core::models::Route;
use windows::Win32::UI::Input::KeyboardAndMouse::GetActiveWindow;
use windows::Win32::UI::WindowsAndMessaging::{GetDlgItem, GetWindowTextLengthW, IDCANCEL, IDOK, SendMessageW, SetDlgItemTextW};
use windows::core::PCWSTR;

const TOKEN: &str = "fixture-write-only-token";
const ADDRESS: &str = "http://homeassistant.local:8123";

fn route(method: &str, path: &str, access: &str) -> Route {
    Route { method: method.into(), path: path.into(), access: access.into() }
}

fn routes(path: &str) -> Vec<Route> {
    vec![route("GET", path, "read"), route("PUT", path, "manage"), route("DELETE", path, "manage")]
}

fn show(f: &mut ScreenFixture, screen: &ScreenRef) {
    f.mount(screen);
    screen.with(|s, cx| s.visible(cx, true)).unwrap();
}

fn button(screen: &ScreenRef, label: &str) -> (i32, isize) {
    let doc = draw(screen);
    let item = &doc.items[find(&doc, label).unwrap_or_else(|| panic!("missing {label}"))];
    assert_ne!(item.action, 0, "{label} is disabled");
    (item.action, item.arg)
}

fn answer_text(screen: &ScreenRef, label: &str, text: &str, secret: bool) {
    let (action, arg) = button(screen, label);
    let wide = text.encode_utf16().chain(std::iter::once(0)).collect::<Vec<_>>();
    modal_answer(screen, action, arg, IDOK.0, Some(Box::new(move || {
        // SAFETY: these calls address the active dialog's own edit and the UTF-16 buffer is NUL-terminated.
        unsafe {
            let dialog = GetActiveWindow();
            let edit = GetDlgItem(Some(dialog), IDC_TITLE).expect("the input field");
            if secret {
                assert_eq!(GetWindowTextLengthW(edit), 0, "the token field opens empty");
                assert_ne!(SendMessageW(edit, 0x00D2, None, None).0, 0, "the token field is masked"); // EM_GETPASSWORDCHAR
            }
            SetDlgItemTextW(dialog, IDC_TITLE, PCWSTR(wide.as_ptr())).unwrap();
        }
    })));
}

fn assert_no_token(screen: &ScreenRef) {
    assert!(draw(screen).items.iter().all(|i| {
        [i.text.as_deref(), i.tip.as_deref()].into_iter().flatten().all(|text| !text.contains(TOKEN))
    }));
}

#[test]
fn personal_connections_save_and_disconnect_on_the_user_routes() {
    for (path, service, field, detail, state_label) in [
        ("/me/github", "GitHub", "login", "octocat", "Connected as @octocat".to_string()),
        ("/me/home-assistant", "Home Assistant", "url", ADDRESS, format!("Connected to {ADDRESS}")),
    ] {
        let mut f = ScreenFixture::new(routes(path));
        f.set_permission("manage");
        let disconnected = format!(r#"{{"connected":false,"{field}":null}}"#);
        f.state().read_response = Some(disconnected.clone());
        let screen = settings::personal_connections::new();
        show(&mut f, &screen);
        f.pump(1);
        assert_eq!(f.reads(), 1);
        assert!(find(&draw(&screen), "Not connected").is_some());
        assert!(find(&draw(&screen), &format!("Disconnect {service}")).is_none());

        if field == "url" {
            answer_text(&screen, "Enter address", ADDRESS, false);
        }
        f.state().write_response = Some(format!(r#"{{"connected":true,"{field}":"{detail}","token":"{TOKEN}"}}"#));
        answer_text(&screen, &format!("Connect {service}"), TOKEN, true);
        f.pump(1);
        let endpoint = format!("https://example.com/api/v1{path}");
        {
            let st = f.state();
            assert_eq!(st.method.as_deref(), Some("PUT"));
            assert_eq!(st.url.as_deref(), Some(endpoint.as_str()));
            let body = st.body.as_ref().expect("PUT body");
            assert_eq!(body.get("token").str(), Some(TOKEN));
            assert_eq!(body.get("url").str(), (field == "url").then_some(ADDRESS));
            assert_eq!(body.count(), if field == "url" { 2 } else { 1 });
        }
        assert!(find(&draw(&screen), &state_label).is_some());
        assert_no_token(&screen);

        let (action, arg) = button(&screen, &format!("Disconnect {service}"));
        modal_answer(&screen, action, arg, IDCANCEL.0, None);
        assert_eq!(f.writes(), 1);
        assert!(find(&draw(&screen), &state_label).is_some());
        f.state().write_response = Some(disconnected);
        modal_answer(&screen, action, arg, IDOK.0, None);
        f.pump(1);
        let st = f.state();
        assert_eq!(st.writes, 2);
        assert_eq!(st.method.as_deref(), Some("DELETE"));
        assert_eq!(st.url.as_deref(), Some(endpoint.as_str()));
        assert!(st.body.is_none());
        assert!(find(&draw(&screen), "Not connected").is_some());
        assert!(find(&draw(&screen), &state_label).is_none());
    }
}

#[test]
fn settings_offers_personal_connections_when_one_service_can_be_read_or_connected() {
    let f = ScreenFixture::new(Vec::new());
    f.set_permission("manage");
    let sidebar = settings::new();
    assert!(find(&draw(&sidebar), "Personal connections").is_none());

    app::open_test_window(900, 600);
    let detail = app::detail_pane().expect("the detail pane");
    let previous = detail.root();
    action(&sidebar, ACT_PERSONAL_CONNECTIONS, 0);
    assert!(detail.root() == previous);

    with_store(|s| s.routes = vec![route("GET", "/me/github", "read")]);
    button(&sidebar, "Personal connections");
    with_store(|s| s.routes = vec![route("PUT", "/me/home-assistant", "manage")]);
    click(&sidebar, "Personal connections");
    assert!(detail.root().is_some_and(|screen| screen.has_id("settings-personal-connections")));
    app::close_test_window();
}

#[test]
fn personal_connections_hide_controls_without_manage_permission_or_the_individual_route() {
    for (path, service, field, detail) in [
        ("/me/github", "GitHub", "login", "octocat"),
        ("/me/home-assistant", "Home Assistant", "url", ADDRESS),
    ] {
        let f = ScreenFixture::new(routes(path));
        f.set_permission("manage");
        assert!(find(&draw(&settings::new()), "Personal connections").is_some());
        f.state().read_response = Some(format!(r#"{{"connected":true,"{field}":"{detail}"}}"#));
        let screen = settings::personal_connections::new();
        screen.with(|s, cx| s.visible(cx, true)).unwrap();
        f.pump(1);
        let update = format!("Update {service}");
        let disconnect = format!("Disconnect {service}");
        button(&screen, &update);
        button(&screen, &disconnect);

        // The PUT and DELETE controls depend on their own routes.
        with_store(|s| s.routes.retain(|r| r.method != "PUT"));
        assert!(find(&draw(&screen), &update).is_none());
        button(&screen, &disconnect);
        with_store(|s| s.routes = routes(path).into_iter().filter(|r| r.method != "DELETE").collect());
        assert!(find(&draw(&screen), &disconnect).is_none());
        button(&screen, &update);

        f.set_permission("read");
        with_store(|s| {
            s.routes = routes(path);
            for route in &mut s.routes {
                route.access = "read".into();
            }
        });
        let read_only = settings::personal_connections::new();
        read_only.with(|s, cx| s.visible(cx, true)).unwrap();
        f.pump(1);
        assert_eq!(f.reads(), 2);
        let doc = draw(&read_only);
        assert!(doc.items.iter().any(|i| i.text.as_deref().is_some_and(|t| t.contains(detail))));
        assert!(find(&doc, &update).is_none());
        assert!(find(&doc, &disconnect).is_none());
        if field == "url" {
            assert!(find(&doc, "Home Assistant address").is_none());
        }
        assert_eq!(f.writes(), 0);
    }
}

#[test]
fn personal_connection_errors_keep_the_token_out_of_the_document() {
    let mut f = ScreenFixture::new(routes("/me/github"));
    f.set_permission("manage");
    f.state().read_response = Some(r#"{"connected":false,"login":null}"#.into());
    let screen = settings::personal_connections::new();
    show(&mut f, &screen);
    f.pump(1);
    {
        let mut st = f.state();
        st.write_status = 400;
        st.write_response = Some(format!(r#"{{"error":"Credential rejected: {TOKEN}"}}"#));
    }
    answer_text(&screen, "Connect GitHub", TOKEN, true);
    f.pump(1);
    let doc = draw(&screen);
    assert!(find(&doc, "Not connected").is_some());
    assert!(doc.items.iter().any(|i| i.text.as_deref().is_some_and(|t| t.contains("Credential rejected"))));
    assert_no_token(&screen);
    let (action, arg) = button(&screen, "Connect GitHub");
    modal_answer(&screen, action, arg, IDCANCEL.0, None);
    assert_eq!(f.writes(), 1);
}

#[test]
fn personal_token_is_removed_from_the_completed_request() {
    let f = ScreenFixture::new(routes("/me/github"));
    for permission in ["manage", "read"] {
        f.set_permission(permission);
        let mut args = Json::object();
        args.set("token", TOKEN);
        let _request = store::call("set_me_github", args, 0, move |req| {
            assert_eq!(req.ok, permission == "manage");
            assert!(req.args.get("token").is_null());
        });
        f.pump(1);
    }
    assert_eq!(f.writes(), 1);
}

#[test]
fn unconfigured_smart_home_offers_personal_setup_then_reads_the_new_connection() {
    let mut f = ScreenFixture::new(vec![route("GET", "/home-assistant", "read"), route("PUT", "/me/home-assistant", "manage")]);
    f.set_permission("manage");
    f.state().read_response = Some(r#"{"configured":false,"connected":false}"#.into());
    let screen = home_assistant::new();
    show(&mut f, &screen);
    f.pump(1);
    let fallback = |screen: &ScreenRef| draw(screen).items.iter().any(|i| i.text.as_deref().is_some_and(|t| t.contains("HOME_ASSISTANT_TOKEN")));
    assert!(!fallback(&screen));
    assert!(find(&draw(&screen), "Connect Home Assistant").is_some());
    f.set_permission("read");
    with_store(|s| s.routes[1].access = "read".into());
    assert!(find(&draw(&screen), "Connect Home Assistant").is_none());
    f.set_permission("manage");
    with_store(|s| s.routes.retain(|r| r.method != "PUT"));
    assert!(find(&draw(&screen), "Connect Home Assistant").is_none());
    assert!(fallback(&screen));
    with_store(|s| s.routes.push(route("PUT", "/me/home-assistant", "manage")));

    answer_text(&screen, "Enter address", ADDRESS, false);
    {
        let mut st = f.state();
        st.write_response = Some(format!(r#"{{"connected":true,"url":"{ADDRESS}","token":"{TOKEN}"}}"#));
        st.read_response = Some(r#"{"configured":true,"connected":true}"#.into());
    }
    answer_text(&screen, "Connect Home Assistant", TOKEN, true);
    f.pump(2);
    {
        let st = f.state();
        assert_eq!(st.method.as_deref(), Some("PUT"));
        assert_eq!(st.url.as_deref(), Some("https://example.com/api/v1/me/home-assistant"));
        let body = st.body.as_ref().expect("PUT body");
        assert_eq!(body.get("url").str(), Some(ADDRESS));
        assert_eq!(body.get("token").str(), Some(TOKEN));
        assert_eq!(st.reads, 2);
    }
    assert!(find(&draw(&screen), "Connected to Home Assistant").is_some());
    assert!(find(&draw(&screen), "Connect Home Assistant").is_none());
    assert_no_token(&screen);
    screen.destroy();
}
