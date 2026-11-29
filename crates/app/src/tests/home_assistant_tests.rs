//! Port of tests/app_home_assistant_tests.c. The C suite compiles the screen with `store_call`, `GetTickCount64` and
//! `dialog_text` replaced by macros and answers each recorded request by hand; here `home_assistant::test_hooks` does
//! the same: calls are recorded (per tag, the latest one) instead of sent, the clock is set by the test, and the
//! editor answers from a script. `reply` hands a request's answer to the screen's completion as its worker would.

use crate::screens::home_assistant::test_hooks::{self, with_calls};
use crate::screens::home_assistant::*;
use crate::screens::{Cx, ScreenRef};
use crate::store::{Request, poll_delay_ms, with_store};
use crate::testing::{ScreenFixture, action, draw};
use briareus_core::api::{ApiError, ApiErrorKind};
use briareus_core::json::Json;
use briareus_core::models::Route;

fn routes() -> Vec<Route> {
    let r = |method: &str, path: &str| Route { method: method.into(), path: path.into(), access: "admin".into() };
    vec![
        r("GET", "/home-assistant"),
        r("GET", "/home-assistant/entities"),
        r("GET", "/home-assistant/entities/{id}"),
        r("GET", "/home-assistant/services"),
        r("POST", "/home-assistant/services/{domain}/{service}"),
        r("POST", "/home-assistant/events/{type}"),
    ]
}

/// C `fixture`: an admin store with the Home Assistant routes, the hooks at time 1000, and a shown screen.
struct Home {
    _f: ScreenFixture,
    s: ScreenRef,
}

impl Home {
    fn new() -> Home {
        let f = ScreenFixture::new(routes());
        test_hooks::install(1000.0);
        let s = home_screen();
        Home { _f: f, s }
    }
    fn h<R>(&self, f: impl FnOnce(&mut HomeScreen, &Cx) -> R) -> R {
        on(&self.s, f)
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        test_hooks::uninstall();
    }
}

/// C `test_home_new` with `shown` set.
fn home_screen() -> ScreenRef {
    let s = new();
    on(&s, |h, _| h.shown = true);
    s
}

fn on<R>(s: &ScreenRef, f: impl FnOnce(&mut HomeScreen, &Cx) -> R) -> R {
    s.with_as::<HomeScreen, _>(f).expect("the screen is not busy")
}

fn calls(tag: usize) -> usize {
    with_calls(|c| c.count[tag])
}
fn args(tag: usize) -> Json {
    with_calls(|c| c.args[tag].clone())
}

fn reply_to(s: &ScreenRef, tag: usize, body: &str, ok: bool, retry_after: f64) {
    let (args, client) = with_calls(|c| (c.args[tag].clone(), c.clients[tag].clone()));
    on(s, |h, cx| {
        if tag < 4 {
            h.reads[tag] = None;
        } else {
            h.write = None;
        }
        let error = (!ok).then(|| ApiError::new(ApiErrorKind::Network, 0, Some("Timeout"), retry_after));
        let req = Request { tag: tag as i32, ok, result: Json::parse_str(body), args, error, ..Default::default() };
        h.done(cx, req, client.as_ref());
    });
}

impl Home {
    fn reply_after(&self, tag: usize, body: &str, ok: bool, retry_after: f64) {
        reply_to(&self.s, tag, body, ok, retry_after);
    }
    fn reply(&self, tag: usize, body: &str, ok: bool) {
        self.reply_after(tag, body, ok, -1.0);
    }
    fn act(&self, act: i32, arg: isize) {
        action(&self.s, act, arg);
    }
    fn load(&self) {
        self.h(|h, cx| h.load(cx));
    }
    fn entities_load(&self) {
        self.h(|h, cx| h.entities_load(cx));
    }
    fn can_leave(&self) -> bool {
        self.s.with(|s, cx| s.can_leave(cx)).unwrap()
    }
    fn receipt_has(&self, text: &str) -> bool {
        self.h(|h, _| h.receipt.as_deref().is_some_and(|r| r.contains(text)))
    }
    fn layout_texts(&self) -> Vec<String> {
        draw(&self.s).items.iter().filter_map(|i| i.text.clone()).collect()
    }
}

fn uncertain() -> bool {
    with_store(|s| s.home_uncertain)
}

#[test]
fn smart_home_gates_admin_catalog_account_access_and_reads_only_while_visible() {
    let f = Home::new();
    assert!(home_assistant_offered());
    f._f.set_permission("manage");
    assert!(!home_assistant_offered());
    f.load();
    assert_eq!(calls(READ_STATUS), 0);
    f._f.set_permission("read");
    assert!(!home_assistant_offered());
    f._f.set_permission("admin");
    with_store(|s| s.routes.clear());
    assert!(!home_assistant_offered());
    with_store(|s| s.routes = routes());
    f.load();
    f.reply(READ_STATUS, "{\"configured\":false,\"connected\":false}", true);
    assert!(!f.h(|h, _| h.connected));
    assert_eq!(calls(READ_ENTITIES), 0);
    assert_eq!(calls(READ_SERVICES), 0);
    f.load();
    f.reply(READ_STATUS, "{\"configured\":true,\"connected\":true}", true);
    assert!(f.h(|h, _| h.connected));
    assert_eq!(calls(READ_ENTITIES), 1);
    assert_eq!(calls(READ_SERVICES), 1);
    f.s.with(|s, cx| s.visible(cx, false)).unwrap();
    assert!(f.h(|h, _| h.reads[READ_ENTITIES].is_none() && h.reads[READ_SERVICES].is_none()));
    f.load();
    assert_eq!(calls(READ_STATUS), 2);
    f.h(|h, _| h.shown = true);
    with_store(|s| s.client = None);
    f.load();
    assert_eq!(calls(READ_STATUS), 2);
}

#[test]
fn smart_home_action_discovery_response_data_and_uncertain_outcomes() {
    let f = Home::new();
    f.h(|h, _| {
        h.connected = true;
        h.tab = 1;
        h.services = Json::parse_str(
            "[{\"domain\":\"weather\",\"services\":{\"get_forecasts\":{\"response\":{\"optional\":false},\"fields\":{\"type\":{\"required\":true}}}}}]",
        );
        h.entity_id = Some("weather.home".into());
    });
    f.act(ACT_SERVICE, 0);
    f.h(|h, _| {
        assert!(h.response);
        assert_eq!(h.domain.as_deref(), Some("weather"));
        assert_eq!(h.service_name.as_deref(), Some("get_forecasts"));
        assert_eq!(h.action_data, "{\"entity_id\":\"weather.home\"}");
    });
    f.act(ACT_SEND, 0);
    assert_eq!(calls(WRITE_ACTION), 1);
    assert_eq!(args(WRITE_ACTION).get("returnResponse").int_or(-1), 1);
    assert_eq!(args(WRITE_ACTION).get("data").get("entity_id").str(), Some("weather.home"));
    f.act(ACT_SEND, 0);
    assert_eq!(calls(WRITE_ACTION), 1);
    f.reply(WRITE_ACTION, "{}", false);
    assert!(uncertain());
    assert_eq!(calls(WRITE_ACTION), 1);
    assert_eq!(calls(READ_ENTITIES), 1);
    assert_eq!(calls(READ_ENTITY), 1);
    f.act(ACT_SEND, 0);
    assert_eq!(calls(WRITE_ACTION), 1);
    f.reply(READ_ENTITIES, "{\"entities\":[]}", true);
    assert!(!uncertain());
    f.act(ACT_SEND, 0);
    f.reply(WRITE_ACTION, "{\"ok\":true}", true);
    assert!(uncertain());
    assert!(f.receipt_has("Invalid action receipt"));
    f.reply(READ_ENTITIES, "{\"entities\":[]}", true);
    f.act(ACT_SEND, 0);
    f.reply(WRITE_ACTION, "{\"entities\":[],\"response\":{\"forecast\":[]}}", true);
    assert!(!uncertain());
    assert!(f.receipt_has("forecast"));
}

#[test]
fn smart_home_events_preserve_data_and_reject_stale_account_replies() {
    let f = Home::new();
    f.h(|h, _| {
        h.connected = true;
        h.tab = 2;
        h.event_type = Some("custom_event".into());
        h.event_data = "{\"type\":\"user-data\"}".into();
    });
    f.act(ACT_SEND, 0);
    assert_eq!(calls(WRITE_EVENT), 1);
    assert_eq!(args(WRITE_EVENT).get("type").str(), Some("custom_event"));
    assert_eq!(args(WRITE_EVENT).get("data").get("type").str(), Some("user-data"));
    f.reply(WRITE_EVENT, "{\"ok\":true}", true);
    assert!(f.receipt_has("does not confirm automation completion"));
    f.act(ACT_SEND, 0);
    f.reply(WRITE_EVENT, "{\"ok\":false}", true);
    assert!(uncertain());
    with_store(|s| s.client = None);
    f.reply(READ_ENTITIES, "{\"entities\":[{\"id\":\"other.account\"}]}", true);
    assert!(f.h(|h, _| h.entities.is_none()));
    f.act(ACT_SEND, 0);
    assert_eq!(calls(WRITE_EVENT), 2);
}

#[test]
fn smart_home_keeps_separate_drafts_and_blocks_navigation_during_writes() {
    let f = Home::new();
    f.h(|h, _| {
        h.connected = true;
        h.tab = 1;
        h.services = Json::parse_str("[{\"domain\":\"light\",\"services\":{\"turn_on\":{}}}]");
        h.event_type = Some("custom_event".into());
    });
    f.act(ACT_SERVICE, 0);
    test_hooks::set_dialog(|| Some("{\"entity_id\":\"light.kitchen\",\"brightness\":20}".into()));
    f.act(ACT_DATA, 0);
    f.act(ACT_TAB, 2);
    test_hooks::set_dialog(|| Some("{\"entity_id\":\"light.hall\",\"brightness\":100}".into()));
    f.act(ACT_DATA, 0);
    f.act(ACT_TAB, 1);
    assert!(f.can_leave());
    f.act(ACT_SEND, 0);
    assert_eq!(args(WRITE_ACTION).get("data").get("entity_id").str(), Some("light.kitchen"));
    assert_eq!(args(WRITE_ACTION).get("data").get("brightness").int_or(0), 20);
    assert!(!f.can_leave());
    assert!(f.h(|h, _| h.write.is_some()));
    f.act(ACT_SEND, 0);
    assert_eq!(calls(WRITE_ACTION), 1);
    f.reply(WRITE_ACTION, "{\"entities\":[]}", true);
    assert!(f.can_leave());
    assert!(f.receipt_has("Action accepted"));
    f.act(ACT_SERVICE, 0);
    f.act(ACT_TAB, 2);
    f.act(ACT_SEND, 0);
    assert_eq!(args(WRITE_EVENT).get("data").get("entity_id").str(), Some("light.hall"));
    assert_eq!(args(WRITE_EVENT).get("data").get("brightness").int_or(0), 100);
    assert!(!f.can_leave());
    f.reply(WRITE_EVENT, "{\"ok\":true}", true);
    assert!(f.can_leave());
    assert!(f.receipt_has("Event accepted"));
}

#[test]
fn smart_home_read_errors_and_backoff_survive_status_success() {
    let f = Home::new();
    f.h(|h, _| h.entity_id = Some("light.kitchen".into()));
    f.load();
    f.reply(READ_STATUS, "{\"configured\":true,\"connected\":true}", true);
    f.reply(READ_ENTITIES, "{\"entities\":[{\"id\":\"light.kitchen\",\"state\":\"off\"}]}", true);
    f.reply(READ_ENTITY, "{\"entity\":{\"state\":\"off\"}}", true);
    f.reply(READ_SERVICES, "{}", false);
    for i in 1..=3 {
        f.load();
        f.reply(READ_STATUS, "{\"configured\":true,\"connected\":true}", true);
        assert_eq!(f.h(|h, _| h.poll.failures), i - 1);
        if i > 1 {
            assert!(f.h(|h, _| h.read_errors[READ_ENTITIES].is_some() && h.read_errors[READ_ENTITY].is_some()));
        }
        f.reply(READ_ENTITIES, "{}", false);
        f.reply(READ_ENTITY, "{}", false);
        f.reply(READ_SERVICES, "{}", false);
        let (failures, retry_after) = f.h(|h, _| (h.poll.failures, h.poll.retry_after));
        assert_eq!(failures, i);
        assert_eq!(poll_delay_ms(10000, failures, retry_after), 1000 << i);
    }
    assert_eq!(f.h(|h, _| h.entity.as_ref().unwrap().get("state").dup_str()).as_deref(), Some("off"));
    f.load();
    f.reply(READ_STATUS, "{\"configured\":true,\"connected\":true}", true);
    f.reply(READ_ENTITIES, "{}", true);
    assert!(f.h(|h, _| h.read_errors[READ_ENTITIES].is_some()));
    assert_eq!(f.h(|h, _| h.poll.failures), 4);
    f.reply(READ_ENTITY, "{}", true);
    assert!(f.h(|h, _| h.read_errors[READ_ENTITY].is_some()));
    f.load();
    f.reply(READ_STATUS, "{\"configured\":true,\"connected\":true}", true);
    f.reply(READ_ENTITIES, "{\"entities\":[]}", true);
    f.h(|h, _| {
        assert!(h.read_errors[READ_ENTITIES].is_none());
        assert_eq!(h.poll.failures, 0);
        assert!(h.read_errors[READ_ENTITY].is_some());
        assert!(h.read_errors[READ_SERVICES].is_some());
    });
    f.reply(READ_ENTITY, "{\"entity\":{\"state\":\"on\"}}", true);
    assert!(f.h(|h, _| h.read_errors[READ_ENTITY].is_none()));
    f.reply(READ_SERVICES, "{\"services\":[]}", true);
    assert!(f.h(|h, _| h.read_errors[READ_SERVICES].is_none()));
}

// Skipped from the C: `releases` and `repaints` counts. The screen handle defers its destroy until the editor's
// action returns (checked with `is_live` and the cancelled read), and without a pane a repaint does nothing.
#[test]
fn smart_home_editor_teardown_defers_release_and_discards_apply_and_cancel() {
    for editor in [ACT_FILTER, ACT_EVENT, ACT_DATA] {
        for apply in [false, true] {
            let f = Home::new();
            f.load();
            assert!(f.h(|h, _| h.reads[READ_STATUS].is_some()));
            let retired = f.s.clone();
            test_hooks::set_dialog(move || {
                retired.destroy();
                with_store(|s| s.client = None);
                apply.then(|| "{}".to_string())
            });
            f.act(editor, 0);
            assert!(!f.s.is_live());
            f.h(|h, _| {
                assert!(h.reads[READ_STATUS].is_none());
                assert_eq!(h.action_data, "{}");
                assert_eq!(h.event_data, "{}");
                assert!(h.filter.is_none() && h.event_type.is_none());
            });
        }
    }
}

#[test]
fn smart_home_uncertainty_survives_reopening_until_fresh_state() {
    let f = Home::new();
    f.h(|h, _| {
        h.connected = true;
        h.tab = 2;
        h.event_type = Some("custom_event".into());
    });
    f.act(ACT_SEND, 0);
    f.reply(WRITE_EVENT, "{}", false);
    f.reply(READ_ENTITIES, "{}", false);
    assert!(f.can_leave());
    f.s.destroy();
    let s = home_screen();
    on(&s, |h, _| {
        h.tab = 2;
        h.event_type = Some("custom_event".into());
    });
    on(&s, |h, cx| h.load(cx));
    reply_to(&s, READ_STATUS, "{\"configured\":true,\"connected\":true}", true, -1.0);
    action(&s, ACT_SEND, 0);
    assert_eq!(calls(WRITE_EVENT), 1);
    reply_to(&s, READ_ENTITIES, "{}", false, -1.0);
    action(&s, ACT_SEND, 0);
    assert_eq!(calls(WRITE_EVENT), 1);
    on(&s, |h, cx| h.entities_load(cx));
    reply_to(&s, READ_ENTITIES, "{\"entities\":[]}", true, -1.0);
    action(&s, ACT_SEND, 0);
    assert_eq!(calls(WRITE_EVENT), 2);
    reply_to(&s, WRITE_EVENT, "{\"ok\":true}", true, -1.0);
    s.destroy();
}

#[test]
fn smart_home_enforces_every_read_retry_deadline() {
    let f = Home::new();
    f.h(|h, _| h.entity_id = Some("light.kitchen".into()));
    f.load();
    f.reply_after(READ_STATUS, "{}", false, 120.0);
    f.load();
    assert_eq!(calls(READ_STATUS), 1);
    let mut now = 1000.0 + 120000.0;
    test_hooks::set_now(now);
    f.load();
    f.reply(READ_STATUS, "{\"configured\":true,\"connected\":true}", true);
    // The in-flight status success must not bypass any other read's cooldown.
    f.load();
    for tag in READ_ENTITIES..=READ_ENTITY {
        f.reply_after(tag, "{}", false, 120.0);
    }
    f.reply(READ_STATUS, "{\"configured\":true,\"connected\":true}", true);
    for tag in READ_ENTITIES..=READ_ENTITY {
        assert_eq!(calls(tag), 1);
    }
    now += 119999.0;
    test_hooks::set_now(now);
    f.act(ACT_REFRESH, 0);
    f.reply(READ_STATUS, "{\"configured\":true,\"connected\":true}", true);
    for tag in READ_ENTITIES..=READ_ENTITY {
        assert_eq!(calls(tag), 1);
    }
    test_hooks::set_now(now + 1.0);
    f.load();
    f.reply(READ_STATUS, "{\"configured\":true,\"connected\":true}", true);
    for tag in READ_ENTITIES..=READ_ENTITY {
        assert_eq!(calls(tag), 2);
    }
}

#[test]
fn smart_home_receipts_remain_visible_while_disconnected() {
    for event in [false, true] {
        for accepted in [false, true] {
            let f = Home::new();
            f.h(|h, _| {
                h.connected = true;
                h.tab = if event { 2 } else { 1 };
                h.event_type = Some("custom_event".into());
                h.services = Json::parse_str("[{\"domain\":\"light\",\"services\":{\"turn_on\":{}}}]");
            });
            if !event {
                f.act(ACT_SERVICE, 0);
            }
            f.act(ACT_SEND, 0);
            f.act(ACT_REFRESH, 0);
            f.reply(READ_STATUS, "{\"configured\":true,\"connected\":false}", true);
            let (tag, body) = if event { (WRITE_EVENT, "{\"ok\":true}") } else { (WRITE_ACTION, "{\"entities\":[]}") };
            f.reply(tag, body, accepted);
            assert!(!f.h(|h, _| h.connected));
            for state in 0..3 {
                if state == 1 {
                    f.h(|h, _| h.status = Json::parse_str("{\"configured\":false}"));
                }
                if state == 2 {
                    f.h(|h, _| h.status = None);
                }
                let expected = match (accepted, event) {
                    (true, true) => "Event accepted.",
                    (true, false) => "Action accepted.",
                    _ => "The outcome may be unknown.",
                };
                assert!(f.layout_texts().iter().any(|t| t.contains(expected)), "{expected} in state {state}");
            }
        }
    }
}

#[test]
fn smart_home_reconciles_uncertain_commands_with_all_entity_states() {
    let f = Home::new();
    f.h(|h, _| {
        h.connected = true;
        h.tab = 1;
        h.filter = Some("light".into());
        h.entity_id = Some("light.kitchen".into());
        h.services = Json::parse_str("[{\"domain\":\"cover\",\"services\":{\"open_cover\":{}}}]");
    });
    f.act(ACT_SERVICE, 0);
    f.h(|h, _| h.action_data = "{\"entity_id\":\"cover.garage\"}".into());
    f.entities_load();
    assert_eq!(args(READ_ENTITIES).get("domain").str(), Some("light"));
    f.act(ACT_SEND, 0);
    f.reply(WRITE_ACTION, "{}", false);
    assert!(uncertain());
    assert_eq!(calls(READ_ENTITIES), 2);
    assert!(args(READ_ENTITIES).get("domain").is_null());
    assert!(f.h(|h, _| h.filter.as_deref().is_none_or(str::is_empty)));
    f.reply(READ_ENTITY, "{\"entity\":{\"id\":\"light.kitchen\",\"state\":\"on\"}}", true);
    assert!(uncertain());
    f.reply(READ_ENTITIES, "{}", false);
    f.act(ACT_SEND, 0);
    assert_eq!(calls(WRITE_ACTION), 1);
    test_hooks::set_dialog(|| Some("light".into()));
    f.act(ACT_FILTER, 0);
    assert!(args(READ_ENTITIES).get("domain").is_null());
    f.reply(READ_ENTITIES, "{}", true);
    assert!(uncertain());
    f.entities_load();
    f.reply(READ_ENTITIES, "{\"entities\":[{\"id\":\"cover.garage\",\"state\":\"open\"}]}", true);
    assert!(!uncertain());
    f.act(ACT_SEND, 0);
    assert_eq!(calls(WRITE_ACTION), 2);
}

#[test]
fn smart_home_read_deadlines_survive_reopening() {
    let f = Home::new();
    f.h(|h, _| h.entity_id = Some("light.kitchen".into()));
    f.load();
    f.reply(READ_STATUS, "{\"configured\":true,\"connected\":true}", true);
    for tag in READ_ENTITIES..=READ_ENTITY {
        f.reply_after(tag, "{}", false, 120.0);
    }
    f.load();
    f.reply_after(READ_STATUS, "{}", false, 120.0);
    f.s.destroy();
    let s = home_screen();
    on(&s, |h, cx| {
        h.entity_id = Some("light.kitchen".into());
        h.load(cx);
    });
    assert_eq!(calls(READ_STATUS), 2);
    test_hooks::set_now(1000.0 + 119999.0);
    action(&s, ACT_REFRESH, 0);
    on(&s, |h, cx| {
        h.entities_load(cx);
        h.read_call(cx, READ_SERVICES, "home_assistant_services", Json::object());
    });
    assert_eq!(calls(READ_STATUS), 2);
    for tag in READ_ENTITIES..=READ_ENTITY {
        assert_eq!(calls(tag), 1);
    }
    test_hooks::set_now(1000.0 + 120000.0);
    on(&s, |h, cx| h.load(cx));
    assert_eq!(calls(READ_STATUS), 3);
    reply_to(&s, READ_STATUS, "{\"configured\":true,\"connected\":true}", true, -1.0);
    for tag in READ_ENTITIES..=READ_ENTITY {
        assert_eq!(calls(tag), 2);
    }
    s.destroy();
}

#[test]
fn smart_home_clears_selected_detail_before_post_command_reconciliation() {
    for event in [false, true] {
        for accepted in [false, true] {
            let f = Home::new();
            f.h(|h, _| {
                h.connected = true;
                h.tab = if event { 2 } else { 1 };
                h.status = Json::parse_str("{\"configured\":true,\"connected\":true}");
                h.entity_id = Some("cover.garage".into());
                h.event_type = Some("open_garage".into());
                h.services = Json::parse_str("[{\"domain\":\"cover\",\"services\":{\"open_cover\":{}}}]");
            });
            if !event {
                f.act(ACT_SERVICE, 0);
            }
            f.entities_load();
            f.reply(READ_ENTITIES, "{\"entities\":[{\"id\":\"cover.garage\",\"state\":\"closed\"}]}", true);
            f.reply(READ_ENTITY, "{\"entity\":{\"id\":\"cover.garage\",\"state\":\"closed\"}}", true);
            assert_eq!(f.h(|h, _| h.entity.as_ref().unwrap().get("state").dup_str()).as_deref(), Some("closed"));
            f.act(ACT_SEND, 0);
            let (tag, body) = if event { (WRITE_EVENT, "{\"ok\":true}") } else { (WRITE_ACTION, "{\"entities\":[]}") };
            f.reply(tag, body, accepted);
            assert!(f.h(|h, _| h.entity.is_none() && h.reads[READ_ENTITY].is_some()));
            f.act(ACT_TAB, 0);
            let waiting = f.layout_texts();
            assert!(waiting.iter().all(|t| !t.contains("closed")));
            assert!(waiting.iter().any(|t| t == "Loading entities..."));
            f.reply(READ_ENTITIES, "{\"entities\":[{\"id\":\"cover.garage\",\"state\":\"open\"}]}", true);
            assert!(!uncertain());
            f.act(ACT_TAB, 0);
            let texts = f.layout_texts();
            assert!(texts.iter().all(|t| !t.contains("closed")));
            assert!(texts.iter().any(|t| t.contains("cover.garage (cover.garage): open")));
            f.reply(READ_ENTITY, "{}", false);
            assert!(f.h(|h, _| h.entity.is_none() && h.read_errors[READ_ENTITY].is_some()));
            f.entities_load();
            f.reply(READ_ENTITY, "{\"entity\":{\"id\":\"cover.garage\",\"state\":\"open\"}}", true);
            assert_eq!(f.h(|h, _| h.entity.as_ref().unwrap().get("state").dup_str()).as_deref(), Some("open"));
        }
    }
}

#[test]
fn smart_home_response_toggles_follow_service_discovery() {
    let f = Home::new();
    f.h(|h, _| {
        h.connected = true;
        h.tab = 1;
        h.status = Json::parse_str("{\"configured\":true,\"connected\":true}");
        h.services = Json::parse_str(
            "[{\"domain\":\"test\",\"services\":{\"required\":{\"response\":{\"optional\":false}},\"unsupported\":{},\"optional\":{\"response\":{\"optional\":true}}}}]",
        );
    });
    let expected = [1, 0, 1];
    for (service, want) in expected.into_iter().enumerate() {
        f.act(ACT_SERVICE, service as isize);
        let doc = draw(&f.s);
        let toggles: Vec<i32> =
            doc.items.iter().filter(|i| i.text.as_deref().is_some_and(|t| t.contains("Response data:"))).map(|i| i.action).collect();
        assert_eq!(toggles, vec![if service == 2 { ACT_RESPONSE } else { 0 }]);
        f.act(ACT_RESPONSE, 0);
        f.act(ACT_SEND, 0);
        assert_eq!(args(WRITE_ACTION).get("returnResponse").int_or(-1), want);
        f.act(ACT_RESPONSE, 0);
        assert_eq!(f.h(|h, _| h.response), want == 1);
        f.reply(WRITE_ACTION, "{\"entities\":[]}", true);
    }
    f.act(ACT_RESPONSE, 0);
    f.act(ACT_SEND, 0);
    assert_eq!(args(WRITE_ACTION).get("returnResponse").int_or(-1), 0);
}
