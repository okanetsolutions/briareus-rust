//! Port of tests/app_project_settings_tests.c: the project settings form's fields, review rules and runtimes, read
//! from a row, edited, saved and reopened.

use crate::doc::Doc;
use crate::screens::settings::internal::*;
use crate::screens::settings::project::{FormScreen, project_settings_screen_new};
use crate::screens::settings::project_fields::field_text;
use crate::screens::settings::project_ops::{ACT_BACK_UP_DATABASE, ACT_UPDATE_CHECKOUT};
use crate::screens::settings::set_g_tab;
use crate::screens::{Cx, Screen, ScreenRef};
use crate::testing::{self, ScreenFixture, modal_answer};
use briareus_core::json::Json;
use briareus_core::models::Route;
use std::cell::Cell;
use std::rc::Rc;
use windows::Win32::Foundation::POINT;
use windows::Win32::UI::WindowsAndMessaging::{IDCANCEL, IDOK};

fn routes() -> Vec<Route> {
    [("GET", "/settings/projects", "admin"), ("POST", "/settings/projects", "admin"), ("PUT", "/settings/projects/{id}", "admin")]
        .iter()
        .map(|(m, p, a)| Route { method: m.to_string(), path: p.to_string(), access: a.to_string() })
        .collect()
}

struct Form {
    f: ScreenFixture,
    s: ScreenRef,
}

fn parse(text: &str) -> Json {
    Json::parse_str(text).expect("test JSON parses")
}

/// C `setup`: the form for `row` (or a new one from it as defaults), shown, on the Code review tab.
fn setup(row: &Json, create: bool) -> Form {
    let mut f = ScreenFixture::new(routes());
    let s = if create { project_settings_screen_new(None, Some(row)) } else { project_settings_screen_new(Some(row), None) };
    f.mount(&s);
    s.with(|s, cx| s.visible(cx, true)).expect("not busy");
    set_g_tab(T_REVIEW);
    Form { f, s }
}

impl Drop for Form {
    /// C `cleanup`.
    fn drop(&mut self) {
        self.s.destroy();
        set_g_tab(T_PROJECT);
    }
}

impl Form {
    fn with<R>(&self, f: impl FnOnce(&mut FormScreen, &Cx) -> R) -> R {
        self.s.with_as(f).expect("the form is not busy")
    }
    fn get<R>(&self, f: impl FnOnce(&FormScreen) -> R) -> R {
        self.with(|s, _| f(s))
    }
    fn action(&self, action: i32, arg: isize) {
        testing::action(&self.s, action, arg);
    }
    fn toggle(&self) {
        self.action(ACT_TOGGLE, F_TEST_RUN as isize);
    }
    fn save(&self) {
        self.with(|s, cx| s.form_save(cx));
    }
    fn body(&self) -> Result<Json, (String, usize)> {
        self.get(|s| s.form_body())
    }
    fn edit(&self, f: usize) -> String {
        edit_text(self.get(|s| s.edits[f]).expect("the edit exists"))
    }
    fn set_edit(&self, f: usize, text: &str) {
        set_edit_text(self.get(|s| s.edits[f]).expect("the edit exists"), text);
    }
    fn sent(&self) -> Json {
        self.f.state().body.clone().unwrap_or_default()
    }
    /// Whether the form draws an item a click reaches with this action and argument.
    fn drawn(&self, action: i32, arg: isize) -> bool {
        let doc: Doc = testing::draw(&self.s);
        doc.items.iter().any(|it| it.action == action && it.arg == arg)
    }
    fn offered_control(&self) -> bool {
        self.drawn(ACT_TOGGLE, F_TEST_RUN as isize)
    }
    fn tab_changed(&self, t: usize) -> bool {
        self.get(|s| s.tab_changed(t))
    }
}

fn form_of(s: &ScreenRef) -> impl Fn(&dyn Fn(&FormScreen) -> bool) -> bool + '_ {
    move |f| s.with_as(|s: &mut FormScreen, _| f(s)).expect("not busy")
}

#[test]
fn project_settings_round_trip_current_action_defaults_and_pr_author() {
    let row = parse(r#"{"id":4,"repo":"o/r","prAuthor":"octocat","actionProviderId":2,"actionModel":"opus","actionEffort":"high"}"#);
    let f = setup(&row, false);
    f.get(|s| {
        assert_eq!(s.picks[R_REVIEW].provider_id, 2);
        assert_eq!(s.picks[R_REVIEW].model.as_deref(), Some("opus"));
        assert_eq!(s.picks[R_REVIEW].effort.as_deref(), Some("high"));
        assert!(s.field_offered(F_REVIEW_AUTHOR));
    });
    assert_eq!(field_text(&row, F_REVIEW_AUTHOR), "octocat");
    f.with(|s, _| {
        s.picks[R_REVIEW].model = Some("sonnet".into());
        s.picks[R_REVIEW].effort = Some("medium".into());
    });
    let body = f.body().expect("the body is sent");
    assert_eq!(body.get("actionProviderId").int_or(0), 2);
    assert_eq!(body.get("actionModel").str(), Some("sonnet"));
    assert_eq!(body.get("actionEffort").str(), Some("medium"));
    assert_eq!(body.get("prAuthor").str(), Some("octocat"));
    assert!(body.get("reviewProviderId").is_null());
    assert!(body.get("reviewAuthor").is_null());
}

#[test]
fn project_review_flag_edit_save_refill_and_reopen() {
    for on in [false, true] {
        let mut row = parse(r#"{"id":4,"repo":"o/r","enabled":true,"isSelf":true,"unknown":17}"#);
        row.set_bool("qaTestRun", on);
        let f = setup(&row, false);
        assert!(f.offered_control());
        assert_eq!(f.get(|s| s.bools[F_TEST_RUN]), on);
        assert!(!f.tab_changed(T_REVIEW));
        f.toggle();
        assert!(f.get(|s| s.dirty));
        assert!(f.tab_changed(T_REVIEW));
        f.toggle();
        assert!(!f.tab_changed(T_REVIEW));
        f.with(|s, cx| s.form_fill(Some(cx)));
        assert!(!f.get(|s| s.dirty));
        f.toggle();
        row.set_bool("qaTestRun", !on);
        let mut reply = Json::object();
        reply.set("project", row.clone());
        f.f.state().write_response = Some(reply.serialize(false));
        f.save();
        f.f.pump(1);
        assert_eq!(f.f.state().method.as_deref(), Some("PUT"));
        assert_eq!(f.f.state().url.as_deref(), Some("https://example.com/api/v1/settings/projects/4"));
        let body = f.sent();
        assert!(body.get("qaTestRun").bool_is(!on));
        assert!(body.get("enabled").bool_is(true));
        assert!(body.get("isSelf").bool_is(true));
        assert_eq!(body.get("unknown").int_or(0), 17);
        assert!(!f.get(|s| s.dirty));
        assert!(!f.tab_changed(T_REVIEW));
        assert_eq!(f.get(|s| s.bools[F_TEST_RUN]), !on);
        let saved = f.get(|s| s.row.clone());
        let reopened = project_settings_screen_new(Some(&saved), None);
        assert!(form_of(&reopened)(&|s| s.bools[F_TEST_RUN] == !on));
        reopened.destroy();
    }
}

#[test]
fn project_create_and_clone_send_only_offered_settings_never_removed_ones() {
    // Empty defaults offer every field; defaults without a key leave its control and key out.
    for mode in 0..2 {
        let defaults = if mode == 1 { parse(r#"{"repo":"o/new","dbPoolDatabase":"app","unknown":17}"#) } else { Json::object() };
        let f = setup(&defaults, true);
        if mode == 0 {
            f.set_edit(F_REPO, "o/new");
        }
        assert_eq!(f.offered_control(), mode == 0);
        // Clones carry the current body without an id, then clear only the unique repository.
        let mut copy = f.body().expect("the copy is made");
        copy.set("repo", "");
        let clone = project_settings_screen_new(Some(&copy), None);
        assert!(form_of(&clone)(&|s| s.id == 0 && s.row.get("repo").str() == Some("")));
        if mode == 1 {
            assert!(form_of(&clone)(&|s| s.row.get("unknown").int_or(0) == 17));
        }
        clone.destroy();
        f.f.state().write_response = Some(r#"{"project":{"id":8,"repo":"o/new"}}"#.into());
        f.save();
        f.f.pump(1);
        assert_eq!(f.f.state().method.as_deref(), Some("POST"));
        assert_eq!(f.f.state().url.as_deref(), Some("https://example.com/api/v1/settings/projects"));
        let body = f.sent();
        assert_eq!(body.get("repo").str(), Some("o/new"));
        assert_eq!(body.get("dbPoolDatabase").str(), Some(if mode == 1 { "app" } else { "" }));
        assert_eq!(body.get("qaTestRun").is_null(), mode == 1);
        // Settings the server removed are never sent, whatever the defaults say.
        for key in [
            "babysitPrs", "dbPoolEnabled", "dbRestoreSql", "autonomousReviewLoop", "reviewRoundLimit", "reviewPublishInstructions",
            "reviewTestSheet", "reviewTestRun", "feedbackInstructions", "workerBudgetUsd",
        ] {
            assert!(!body.has_key(key), "{key}");
        }
        assert_eq!(f.get(|s| s.id), 8);
        assert!(!f.get(|s| s.dirty));
    }
}

/// The screen that navigates: its action asks the form's leave guard, as a navigation would.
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

/// C `leave_with_answer`: the form's leave guard, its confirmation answered with `answer`.
fn leave_with_answer(f: &Form, answer: i32) -> bool {
    let result = Rc::new(Cell::new(None));
    let navigation = ScreenRef::new(Some("navigation"), Navigation { form: f.s.clone(), result: result.clone() });
    modal_answer(&navigation, 0, 0, answer, None);
    result.get().expect("the guard ran")
}

#[test]
fn project_save_failure_keeps_edits_and_discard_preserves_saved_value() {
    let row = parse(r#"{"id":4,"repo":"o/r","qaTestRun":false}"#);
    let f = setup(&row, false);
    f.toggle();
    f.f.state().write_status = 503;
    f.save();
    f.f.pump(1);
    assert!(f.get(|s| s.dirty && s.bools[F_TEST_RUN] && s.error.is_some()));
    assert!(!leave_with_answer(&f, IDCANCEL.0));
    assert!(f.get(|s| s.dirty));
    assert!(leave_with_answer(&f, IDOK.0));
    assert!(!f.get(|s| s.dirty));
    let saved = f.get(|s| s.row.clone());
    let reopened = project_settings_screen_new(Some(&saved), None);
    assert!(form_of(&reopened)(&|s| !s.bools[F_TEST_RUN]));
    reopened.destroy();
}

#[test]
fn project_save_completion_is_cancelled_on_navigation() {
    let row = parse(r#"{"id":4,"repo":"o/r","qaTestRun":false}"#);
    let f = setup(&row, false);
    f.toggle();
    f.f.state().block_write = true;
    f.f.state().write_response = Some(r#"{"project":{"id":4,"repo":"o/r","qaTestRun":true}}"#.into());
    f.save();
    assert!(f.f.entered().wait(10000));
    f.s.destroy();
    let next = project_settings_screen_new(None, None);
    f.f.resume().set();
    f.f.pump(1);
    assert!(form_of(&next)(&|s| !s.bools[F_TEST_RUN] && !s.dirty && s.id == 0));
    next.destroy();
}

#[test]
fn project_review_rules_edit_choose_toggle_and_save() {
    let row = parse(
        r#"{"id":4,"repo":"o/r","prAuthor":"octocat","securityReview":"advisory","enforceReviewOutcome":false,"reviewBenchmark":true}"#,
    );
    let f = setup(&row, false);
    let base = F_SECURITY_REVIEW as isize * CHOICE_STRIDE;
    assert!(f.drawn(ACT_CHOOSE, base));
    assert!(f.drawn(ACT_TOGGLE, F_ENFORCE_OUTCOME as isize));
    assert!(f.drawn(ACT_TOGGLE, F_BENCHMARK as isize));
    assert!(f.get(|s| s.laid[F_REVIEW_AUTHOR]));
    assert_eq!(f.get(|s| s.choices[F_SECURITY_REVIEW].clone()), "advisory");
    assert!(f.get(|s| s.bools[F_BENCHMARK]));
    assert!(!f.tab_changed(T_REVIEW));
    // Required, then back to Advisory, leaves nothing changed; an index past the choices changes nothing.
    f.action(ACT_CHOOSE, base + 2);
    assert_eq!(f.get(|s| s.choices[F_SECURITY_REVIEW].clone()), "required");
    assert!(f.tab_changed(T_REVIEW));
    f.action(ACT_CHOOSE, base + 1);
    assert!(!f.tab_changed(T_REVIEW));
    assert!(!f.with(|s, _| s.choose(F_SECURITY_REVIEW, 3)));
    assert!(!f.with(|s, _| s.choose(F_ENFORCE_OUTCOME, 0)));
    assert_eq!(f.get(|s| s.choices[F_SECURITY_REVIEW].clone()), "advisory");
    f.action(ACT_CHOOSE, base);
    f.action(ACT_TOGGLE, F_ENFORCE_OUTCOME as isize);
    f.f.state().write_response =
        Some(r#"{"project":{"id":4,"repo":"o/r","securityReview":"off","enforceReviewOutcome":true}}"#.into());
    f.save();
    f.f.pump(1);
    assert_eq!(f.f.state().method.as_deref(), Some("PUT"));
    let body = f.sent();
    assert_eq!(body.get("securityReview").str(), Some("off"));
    assert!(body.get("enforceReviewOutcome").bool_is(true));
    assert!(body.get("reviewBenchmark").bool_is(true));
    assert_eq!(body.get("prAuthor").str(), Some("octocat"));
    // The saved row refills the form.
    assert!(!f.get(|s| s.dirty));
    assert_eq!(f.get(|s| s.choices[F_SECURITY_REVIEW].clone()), "off");
    assert!(f.get(|s| s.bools[F_ENFORCE_OUTCOME]));
}

#[test]
fn project_test_steps_pick_their_own_runtime_whether_or_not_qa_runs_the_sheet() {
    let row = parse(
        r#"{"id":4,"repo":"o/r","actionProviderId":1,"qaTestRun":false,"stepRuntimes":{"testSheet":{"providerId":2,"model":"opus","effort":"high"},"other":{"providerId":9}}}"#,
    );
    let f = setup(&row, false);
    // Both steps' pickers show with the QA switch off: an errand runs either step on its own.
    for r in [R_REVIEW, R_TEST_SHEET, R_TEST_RUN] {
        assert!(f.drawn(ACT_PICK, r as isize * 3), "{r}");
    }
    let doc = testing::draw(&f.s);
    assert!(testing::find(&doc, "Test sheet provider").is_some());
    assert!(testing::find(&doc, "Test run provider").is_some());
    f.get(|s| {
        assert_eq!(s.picks[R_TEST_SHEET].provider_id, 2);
        assert_eq!(s.picks[R_TEST_SHEET].model.as_deref(), Some("opus"));
        assert_eq!(s.picks[R_TEST_RUN].provider_id, 0);
    });
    assert!(!f.tab_changed(T_REVIEW));
    f.with(|s, _| {
        s.picks[R_TEST_SHEET] = RuntimePick::default();
        s.picks[R_TEST_RUN] = RuntimePick { provider_id: 3, model: Some("sonnet".into()), effort: Some("medium".into()) };
    });
    assert!(f.tab_changed(T_REVIEW));
    f.toggle();
    let body = f.body().expect("the body is sent");
    assert!(body.get("qaTestRun").bool_is(true));
    let steps = body.get("stepRuntimes");
    assert!(!steps.has_key("testSheet"));
    assert_eq!(steps.get("testRun").get("providerId").int_or(0), 3);
    assert_eq!(steps.get("testRun").get("model").str(), Some("sonnet"));
    assert_eq!(steps.get("testRun").get("effort").str(), Some("medium"));
    // A step this client does not know keeps its entry.
    assert_eq!(steps.get("other").get("providerId").int_or(0), 9);
    drop(f);
    // A server without the steps gets neither the pickers nor the key.
    let f = setup(&parse(r#"{"id":4,"repo":"o/r","actionProviderId":1}"#), false);
    assert!(f.drawn(ACT_PICK, R_REVIEW as isize * 3));
    assert!(!f.drawn(ACT_PICK, R_TEST_SHEET as isize * 3) && !f.drawn(ACT_PICK, R_TEST_RUN as isize * 3));
    assert!(!f.offered_control());
    assert!(!f.body().expect("sent").has_key("stepRuntimes"));
}

#[test]
fn project_security_review_left_out_when_empty_and_refused_when_unknown() {
    // Empty, a row from before the setting: the key is left out and the server keeps what it has.
    let empty = parse(r#"{"id":4,"repo":"o/r","securityReview":null}"#);
    {
        let f = setup(&empty, false);
        assert!(f.drawn(ACT_CHOOSE, F_SECURITY_REVIEW as isize * CHOICE_STRIDE));
        assert_eq!(f.get(|s| s.choices[F_SECURITY_REVIEW].clone()), "");
        let body = f.body().expect("sent");
        assert!(!body.has_key("securityReview"));
    }
    // A value this client does not list is refused rather than sent back blind.
    let unknown = parse(r#"{"id":4,"repo":"o/r","securityReview":"strict"}"#);
    let f = setup(&unknown, false);
    let (why, tab) = f.body().expect_err("refused");
    assert!(!why.is_empty());
    assert_eq!(tab, T_REVIEW);
    assert!(f.with(|s, _| s.choose(F_SECURITY_REVIEW, 1)));
    let body = f.body().expect("sent");
    assert_eq!(body.get("securityReview").str(), Some("advisory"));
}

#[test]
fn project_review_rules_neither_shown_nor_sent_when_the_server_lacks_them() {
    let row = parse(r#"{"id":4,"repo":"o/r","prAuthor":"octocat","qaTestRun":false}"#);
    let f = setup(&row, false);
    assert!(!f.drawn(ACT_CHOOSE, F_SECURITY_REVIEW as isize * CHOICE_STRIDE));
    assert!(!f.drawn(ACT_TOGGLE, F_ENFORCE_OUTCOME as isize));
    assert!(!f.drawn(ACT_TOGGLE, F_BENCHMARK as isize));
    assert!(f.get(|s| s.laid[F_REVIEW_AUTHOR]));
    assert!(!f.with(|s, _| s.choose(F_SECURITY_REVIEW, 0)));
    f.action(ACT_TOGGLE, F_BENCHMARK as isize);
    assert!(!f.get(|s| s.dirty));
    let body = f.body().expect("sent");
    for key in ["securityReview", "enforceReviewOutcome", "reviewBenchmark"] {
        assert!(!body.has_key(key), "{key}");
    }
}

const PROJECT_OPS: [(usize, i32, &str, &str, &str); 2] = [
    (T_PROJECT, ACT_UPDATE_CHECKOUT, "Update checkout now", "update", "updated"),
    (T_DATABASE, ACT_BACK_UP_DATABASE, "Back up database", "backup", "uploaded"),
];

fn project_op_routes(path: &str, method: Option<&str>) -> Vec<Route> {
    let mut catalog = routes();
    catalog.extend(["GET", "POST"].into_iter().filter(|m| Some(*m) != method).map(|m| Route {
        method: m.to_string(),
        path: format!("/settings/projects/{{id}}/{path}"),
        access: "admin".to_string(),
    }));
    catalog
}

#[test]
fn project_operations_show_last_run_and_send_post_only_after_confirmation() {
    for (tab, action, label, path, state) in PROJECT_OPS {
        let mut f = ScreenFixture::new(project_op_routes(path, None));
        let expected_url = format!("https://example.com/api/v1/settings/projects/4/{path}");
        let get_url = expected_url.clone();
        let read = format!(r#"{{"status":{{"state":"{state}","finishedAt":1790000000123}}}}"#);
        f.state().read_response = Some(read);
        f.wrap_transport(move |transport, req| {
            assert_eq!(req.url, get_url);
            transport.round_trip(req)
        });
        let s = project_settings_screen_new(Some(&parse(r#"{"id":4,"repo":"o/r"}"#)), None);
        f.mount(&s);
        s.with(|s, cx| s.visible(cx, true));
        set_g_tab(tab);
        f.pump(1);
        let doc = testing::draw(&s);
        let button = &doc.items[testing::find(&doc, label).unwrap()];
        assert_eq!(button.action, action);
        assert!(doc.items.iter().any(|it| it.text.as_ref().is_some_and(|text| text.contains(state))));

        modal_answer(&s, action, 0, IDCANCEL.0, None);
        assert_eq!(f.reads(), 1);
        assert_eq!(f.writes(), 0);
        f.state().write_status = 202;
        f.state().write_response = Some(r#"{"status":{"state":"running","startedAt":1790000000222}}"#.into());
        modal_answer(&s, action, 0, IDOK.0, None);
        f.pump(1);
        {
            let request = f.state();
            assert_eq!(request.writes, 1);
            assert_eq!(request.method.as_deref(), Some("POST"));
            assert_eq!(request.url.as_deref(), Some(expected_url.as_str()));
            assert!(request.body.as_ref().is_some_and(|body| body.is_object() && body.count() == 0));
        }
        let doc = testing::draw(&s);
        assert!(doc.items.iter().any(|it| it.text.as_ref().is_some_and(|text| text.contains("running"))));
        assert_eq!(doc.items[testing::find(&doc, label).unwrap()].action, 0);

        s.with(|s, cx| s.refresh(cx));
        f.pump(1);
        let doc = testing::draw(&s);
        assert_eq!(doc.items[testing::find(&doc, label).unwrap()].action, action);
        s.destroy();
        set_g_tab(T_PROJECT);
    }
}

#[test]
fn project_operations_require_both_routes_admin_permission_and_a_saved_project() {
    for (tab, action, label, path, _) in PROJECT_OPS {
        for missing in [Some("GET"), Some("POST"), None] {
            let mut catalog = project_op_routes(path, missing);
            if missing.is_none() {
                // Even if the catalog advertises manage access, these controls belong to admins.
                for route in &mut catalog {
                    route.access = "manage".to_string();
                }
            }
            let mut f = ScreenFixture::new(catalog);
            if missing.is_none() {
                f.set_permission("manage");
            }
            f.state().read_response = Some(r#"{"status":null}"#.into());
            let s = project_settings_screen_new(Some(&parse(r#"{"id":4,"repo":"o/r"}"#)), None);
            f.mount(&s);
            s.with(|s, cx| s.visible(cx, true));
            if missing == Some("POST") {
                f.pump(1);
                assert_eq!(f.reads(), 1);
            } else {
                assert_eq!(f.reads(), 0);
            }
            set_g_tab(tab);
            assert!(testing::find(&testing::draw(&s), label).is_none());
            testing::action(&s, action, 0);
            assert_eq!(f.writes(), 0);
            s.destroy();
            set_g_tab(T_PROJECT);
        }
        let mut f = ScreenFixture::new(project_op_routes(path, None));
        let s = project_settings_screen_new(None, None);
        f.mount(&s);
        s.with(|s, cx| s.visible(cx, true));
        set_g_tab(tab);
        assert!(testing::find(&testing::draw(&s), label).is_none());
        testing::action(&s, action, 0);
        assert_eq!(f.reads(), 0);
        assert_eq!(f.writes(), 0);
        s.destroy();
        set_g_tab(T_PROJECT);
    }
}
