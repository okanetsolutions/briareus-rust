use crate::doc::Doc;
use crate::screens::{Cx, Screen, ScreenRef};
use crate::screens::settings::{self, internal::*, repos::ForgeCheck, server_admin::{self, Section, ServerAdmin}};
use crate::testing::{self, ScreenFixture};
use briareus_core::json::Json;
use briareus_core::models::Route;
use std::cell::Cell;
use std::rc::Rc;
use windows::Win32::Foundation::POINT;
use windows::Win32::UI::WindowsAndMessaging::{IDCANCEL, IDOK};

const READS: [(Section, &str, &str); 5] = [
    (Section::Sharing, "Sharing", "/settings/shares"),
    (Section::Maintenance, "Maintenance", "/maintenance"),
    (Section::Templates, "Prompt templates", "/settings/templates"),
    (Section::CiRates, "CI rates", "/settings/ci-rates"),
    (Section::Workspaces, "Workspaces", "/settings/workspaces"),
];

fn routes() -> Vec<Route> {
    [
        ("GET", "/settings/projects"),
        ("GET", "/settings/ssh/servers"),
        ("GET", "/users"),
        ("GET", "/settings/shares"),
        ("PUT", "/settings/shares"),
        ("GET", "/maintenance"),
        ("POST", "/maintenance"),
        ("GET", "/settings/templates"),
        ("PUT", "/settings/templates"),
        ("GET", "/settings/ci-rates"),
        ("PUT", "/settings/ci-rates"),
        ("GET", "/settings/workspaces"),
        ("POST", "/settings/workspaces/{slot}/clean"),
        ("POST", "/settings/workspaces/{slot}/reset-setup"),
    ].into_iter().map(|(method, path)| Route { method: method.into(), path: path.into(), access: "admin".into() })
        .chain([Route { method: "GET".into(), path: "/stats/ci".into(), access: "read".into() }]).collect()
}

fn open(f: &mut ScreenFixture, section: Section) -> ScreenRef {
    let screen = server_admin::new(section);
    f.mount(&screen);
    screen.with(|s, cx| s.visible(cx, true)).expect("screen is idle");
    screen
}

fn assert_write(f: &ScreenFixture, method: &str, path: &str, body: &str) {
    let state = f.state();
    assert_eq!(state.method.as_deref(), Some(method));
    assert_eq!(state.url.as_deref(), Some(format!("https://example.com/api/v1{path}").as_str()));
    assert!(state.body.as_ref().expect("JSON body").equal(&Json::parse_str(body).unwrap()), "{:?}", state.body);
}

fn answer(screen: &ScreenRef, label: &str, arg: isize, id: i32) {
    let doc = testing::draw(screen);
    let item = doc.items.iter().find(|it| it.text.as_deref() == Some(label) && it.arg == arg && it.action != 0).expect("action is offered");
    testing::modal_answer(screen, item.action, item.arg, id, None);
}

fn edit(screen: &ScreenRef, index: usize) -> windows::Win32::Foundation::HWND {
    screen.with_as(|s: &mut ServerAdmin, _| s.edit(index)).expect("screen is idle")
}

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

fn leave_with_answer(form: &ScreenRef, answer: i32) -> bool {
    let result = Rc::new(Cell::new(None));
    let navigation = ScreenRef::new(None, Navigation { form: form.clone(), result: result.clone() });
    testing::modal_answer(&navigation, 0, 0, answer, None);
    result.get().expect("the guard ran")
}

#[test]
fn sidebar_gates_administration_on_its_reads_and_admin_permission() {
    {
        let _f = ScreenFixture::new(routes());
        let sidebar = settings::new();
        let doc = testing::draw(&sidebar);
        let entries: Vec<_> = doc.items.iter().filter_map(|item| item.text.as_deref())
            .filter(|label| READS.iter().any(|(_, title, _)| title == label)).collect();
        assert_eq!(entries, READS.map(|(_, title, _)| title));
        for (section, _, _) in READS {
            let page = server_admin::new(section);
            assert!(settings::is_form_id(page.id()));
            page.destroy();
        }
        sidebar.destroy();
    }
    for (_, title, path) in READS {
        let mut catalog = routes();
        catalog.retain(|r| r.method != "GET" || r.path != path);
        let _f = ScreenFixture::new(catalog);
        let sidebar = settings::new();
        assert!(testing::find(&testing::draw(&sidebar), title).is_none(), "{title}");
        sidebar.destroy();
    }
    for missing in ["/users", "/settings/projects"] {
        let mut catalog = routes();
        catalog.retain(|r| r.path != missing && (missing != "/settings/projects" || r.path != "/settings/ssh/servers"));
        let _f = ScreenFixture::new(catalog);
        let sidebar = settings::new();
        assert!(testing::find(&testing::draw(&sidebar), "Sharing").is_none());
        sidebar.destroy();
    }

    let mut catalog = routes();
    for route in &mut catalog {
        route.access = "manage".to_string();
    }
    let f = ScreenFixture::new(catalog);
    f.set_permission("manage");
    let sidebar = settings::new();
    let doc = testing::draw(&sidebar);
    for (_, title, _) in READS {
        assert!(testing::find(&doc, title).is_none());
    }
    sidebar.destroy();
}

#[test]
fn sharing_loads_both_resource_kinds_and_replaces_only_the_chosen_resource_users() {
    let mut f = ScreenFixture::new(routes());
    f.wrap_transport(|t, req| {
        let mut response = t.round_trip(req)?;
        if req.method == "GET" {
            response.body = match req.url.strip_prefix("https://example.com/api/v1").unwrap() {
                "/settings/projects" => r#"{"projects":[{"id":4,"label":"Example","repo":"o/r"}]}"#,
                "/settings/ssh/servers" => r#"{"servers":[{"id":1791403200000,"label":"Build machine"}]}"#,
                "/users" => r#"{"users":[{"id":2,"name":"Lee","role":"member","disabled":false},{"id":6,"name":"Pat","role":"member","disabled":false}]}"#,
                "/settings/shares?kind=project&id=4" => r#"{"shares":[{"kind":"project","id":"4","userId":2}]}"#,
                "/settings/shares?kind=sshServer&id=1791403200000" => r#"{"shares":[{"kind":"sshServer","id":"1791403200000","userId":6}]}"#,
                path => panic!("unexpected read {path}"),
            }.as_bytes().to_vec();
        }
        Ok(response)
    });
    let screen = open(&mut f, Section::Sharing);
    f.pump(3);
    for (i, (label, checked, body)) in [
        ("Project · Example", "Lee", r#"{"kind":"project","id":"4","userIds":[]}"#),
        ("SSH server · Build machine", "Pat", r#"{"kind":"sshServer","id":"1791403200000","userIds":[6,2]}"#),
    ].into_iter().enumerate() {
        testing::click(&screen, label);
        f.pump(1);
        let doc = testing::draw(&screen);
        for user in ["Lee", "Pat"] {
            let item = &doc.items[testing::find(&doc, user).unwrap()];
            let check = item.data.as_ref().unwrap().downcast_ref::<ForgeCheck>().unwrap();
            assert_eq!(check.on, user == checked);
        }
        testing::click(&screen, "Lee");
        if i == 0 {
            answer(&screen, "SSH server · Build machine", 1, IDCANCEL.0);
            assert_eq!(f.reads(), 4);
            assert_eq!(f.writes(), 0);
        }
        f.state().write_response = Some(body.into());
        testing::click(&screen, "Save");
        f.pump(1);
        assert_eq!(f.writes(), i + 1);
        assert_write(&f, "PUT", "/settings/shares", body);
    }
    screen.destroy();
}

#[test]
fn maintenance_renders_active_work_and_confirms_drain_and_resume() {
    let mut f = ScreenFixture::new(routes());
    f.state().read_response = Some(r#"{"draining":false,"ready":false,"active":[{"id":"a","title":"Current build","status":"running"}],"sshRunning":2}"#.into());
    let screen = open(&mut f, Section::Maintenance);
    f.pump(1);
    let doc = testing::draw(&screen);
    for (label, value) in [("Current build", "running"), ("Running SSH commands", "2")] {
        assert!(doc.items.iter().any(|item| item.text.as_ref().is_some_and(|text| text.contains(label) && text.contains(value))));
    }
    for (i, (button, draining, reply)) in [
        ("Drain", true, r#"{"draining":true,"ready":true,"active":[],"sshRunning":0}"#),
        ("Resume", false, r#"{"draining":false,"ready":false,"active":[],"sshRunning":0}"#),
    ].into_iter().enumerate() {
        answer(&screen, button, 0, IDCANCEL.0);
        assert_eq!(f.writes(), i);
        f.state().write_response = Some(reply.into());
        answer(&screen, button, 0, IDOK.0);
        f.pump(1);
        assert_eq!(f.writes(), i + 1);
        assert_write(&f, "POST", "/maintenance", if draining { r#"{"draining":true}"# } else { r#"{"draining":false}"# });
        assert!(testing::find(&testing::draw(&screen), if draining { "Drained" } else { "Accepting work" }).is_some());
    }
    screen.destroy();
}

#[test]
fn templates_edit_multiline_text_and_keep_other_overrides() {
    let mut f = ScreenFixture::new(routes());
    f.state().read_response = Some(r#"{"templates":[{"id":1,"values":{"review":"Keep this"}}],"catalog":[
        {"id":"review","label":"Review","hint":"Review prompt","builtIn":"Review default"},
        {"id":"test","label":"Test","hint":"Test prompt","builtIn":"First line\nSecond line"}
    ]}"#.into());
    let screen = open(&mut f, Section::Templates);
    f.pump(1);
    assert_eq!(edit_text(edit(&screen, 0)), "Keep this");
    testing::click(&screen, "Test");
    assert_eq!(edit_text(edit(&screen, 0)), "First line\nSecond line");
    set_edit_text(edit(&screen, 0), "Unsaved\nDraft");
    answer(&screen, "Review", 0, IDCANCEL.0);
    assert_eq!(edit_text(edit(&screen, 0)), "Unsaved\nDraft");
    assert!(testing::find(&testing::draw(&screen), "Test prompt").is_some());
    assert_eq!(f.writes(), 0);
    answer(&screen, "Review", 0, IDOK.0);
    assert_eq!(edit_text(edit(&screen, 0)), "Keep this");
    assert!(testing::find(&testing::draw(&screen), "Review prompt").is_some());
    testing::click(&screen, "Test");
    assert_eq!(edit_text(edit(&screen, 0)), "First line\nSecond line");
    set_edit_text(edit(&screen, 0), "Edited\nMultiline");
    f.state().write_response = Some(r#"{"templates":{"id":1,"values":{"review":"Keep this","test":"Edited\nMultiline"}}}"#.into());
    testing::click(&screen, "Save");
    f.pump(1);
    assert_write(&f, "PUT", "/settings/templates", r#"{"values":{"review":"Keep this","test":"Edited\nMultiline"}}"#);
    set_edit_text(edit(&screen, 0), "");
    f.state().write_response = Some(r#"{"templates":{"id":1,"values":{"review":"Keep this"}}}"#.into());
    testing::click(&screen, "Save");
    f.pump(1);
    assert_write(&f, "PUT", "/settings/templates", r#"{"values":{"review":"Keep this","test":""}}"#);
    assert_eq!(edit_text(edit(&screen, 0)), "First line\nSecond line");
    screen.destroy();
}

#[test]
fn ci_rates_edit_known_and_observed_groups_with_zero_and_blank_distinct() {
    let mut f = ScreenFixture::new(routes());
    f.wrap_transport(|t, req| {
        let mut response = t.round_trip(req)?;
        if req.method == "GET" {
            response.body = match req.url.strip_prefix("https://example.com/api/v1").unwrap() {
                "/settings/ci-rates" => r#"{"currency":"EUR","groups":{"Build":0.75,"Old":2}}"#,
                "/stats/ci" => r#"{"runnerGroups":[{"runnerGroup":"Build"},{"runnerGroup":"GPU"}]}"#,
                path => panic!("unexpected read {path}"),
            }.as_bytes().to_vec();
        }
        Ok(response)
    });
    let screen = open(&mut f, Section::CiRates);
    f.pump(2);
    let doc = testing::draw(&screen);
    for (i, (label, rate)) in [("Build", "0.75"), ("GPU", ""), ("Old", "2")].into_iter().enumerate() {
        assert!(testing::find(&doc, label).is_some());
        assert_eq!(edit_text(edit(&screen, i)), rate);
    }
    set_edit_text(edit(&screen, 1), "-1");
    testing::click(&screen, "Save");
    assert_eq!(f.writes(), 0);
    set_edit_text(edit(&screen, 0), "0");
    set_edit_text(edit(&screen, 1), "0.125");
    set_edit_text(edit(&screen, 2), "");
    assert!(!leave_with_answer(&screen, IDCANCEL.0));
    assert_eq!(edit_text(edit(&screen, 1)), "0.125");
    assert_eq!(f.writes(), 0);
    f.state().write_response = Some(r#"{"currency":"EUR","groups":{"Build":0,"GPU":0.125}}"#.into());
    testing::click(&screen, "Save");
    f.pump(1);
    assert_eq!(f.writes(), 1);
    assert_write(&f, "PUT", "/settings/ci-rates", r#"{"currency":"EUR","groups":{"Build":0,"GPU":0.125}}"#);
    screen.destroy();
}

#[test]
fn workspace_actions_confirm_and_reload_the_selected_slot() {
    let mut f = ScreenFixture::new(routes());
    f.state().read_response = Some(r#"{"workspaces":[
        {"slot":"busy","repo":"o/r","branch":"main","dirty":true,"setup":null,"vendor":false,"nodeModules":false,"claimedBy":{"id":"a","title":"Current build"}},
        {"slot":"clone 2","repo":"o/r","branch":"test","dirty":false,"setup":{},"vendor":true,"nodeModules":true,"claimedBy":null}
    ]}"#.into());
    let screen = open(&mut f, Section::Workspaces);
    f.pump(1);
    let doc = testing::draw(&screen);
    assert!(testing::find(&doc, "clone 2").is_some());
    assert!(testing::find(&doc, "Held by Current build").is_some());
    for (i, (label, path, reply)) in [
        ("Clean", "/settings/workspaces/clone%202/clean", r#"{"slot":"clone 2","removed":["vendor","node_modules"]}"#),
        ("Reset setup", "/settings/workspaces/clone%202/reset-setup", r#"{"slot":"clone 2"}"#),
    ].into_iter().enumerate() {
        let doc = testing::draw(&screen);
        assert_eq!(doc.items.iter().filter(|it| it.text.as_deref() == Some(label) && it.action != 0).count(), 1);
        answer(&screen, label, 1, IDCANCEL.0);
        assert_eq!(f.writes(), i);
        assert_eq!(f.reads(), i + 1);
        f.state().write_response = Some(reply.into());
        answer(&screen, label, 1, IDOK.0);
        f.pump(2);
        assert_eq!(f.writes(), i + 1);
        assert_eq!(f.reads(), i + 2);
        assert_write(&f, "POST", path, "{}");
    }
    screen.destroy();
}
