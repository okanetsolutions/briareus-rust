//! Port of app/screen_home_assistant.c: Smart home, the user's view of their Home Assistant: the
//! connection, entities by domain, action discovery with a JSON data draft, and events. A command whose outcome is
//! unknown (`Store::home_uncertain`) blocks the next until an unfiltered entity read reconciles it; read cooldowns
//! (`Store::home_retry_until`) survive reopening.

use super::settings::personal_connections as personal;
use super::{Cx, HeaderButton, HeaderInfo, Screen, ScreenFlags, ScreenKind, ScreenRef};
use crate::common::{Poller, doc_tab, epoch_milliseconds};
use crate::doc::{ButtonStyle, Doc};
use crate::store::{self, Request, RequestHandle, RequestOptions, poll_delay_ms, with_store};
use crate::theme::{DT_LEFT, DT_WORDBREAK, FontId, px, theme};
use briareus_core::api::{ApiClient, api_error_description};
use briareus_core::json::Json;
use briareus_core::personal_connections::PersonalConnection;
use std::sync::Arc;
use windows::Win32::Foundation::POINT;
use windows::Win32::UI::WindowsAndMessaging::SetTimer;

pub const KIND: ScreenKind = ScreenKind::HomeAssistant;

pub(crate) const ACT_REFRESH: i32 = 1200;
pub(crate) const ACT_FILTER: i32 = 1201;
pub(crate) const ACT_ENTITY: i32 = 1202;
pub(crate) const ACT_SERVICE: i32 = 1203;
pub(crate) const ACT_DATA: i32 = 1204;
pub(crate) const ACT_SEND: i32 = 1205;
pub(crate) const ACT_RESPONSE: i32 = 1206;
pub(crate) const ACT_EVENT: i32 = 1207;
pub(crate) const ACT_TAB: i32 = 1208;

pub(crate) const READ_STATUS: usize = 0;
pub(crate) const READ_ENTITIES: usize = 1;
pub(crate) const READ_SERVICES: usize = 2;
pub(crate) const READ_ENTITY: usize = 3;
pub(crate) const WRITE_ACTION: usize = 4;
pub(crate) const WRITE_EVENT: usize = 5;
const TIMER_POLL: usize = 21;

/// A pending request (C: a non-NULL `Request *` slot). Dropping it cancels the request.
pub(crate) struct Ticket {
    _live: Option<RequestHandle>,
}

/// C `HomeScreen`.
pub(crate) struct HomeScreen {
    pub(crate) account: Option<Arc<ApiClient>>,
    pub(crate) reads: [Option<Ticket>; 4],
    pub(crate) write: Option<Ticket>,
    pub(crate) poll: Poller,
    pub(crate) status: Option<Json>,
    pub(crate) entities: Option<Json>,
    pub(crate) services: Option<Json>,
    pub(crate) entity: Option<Json>,
    pub(crate) service: Option<Json>,
    pub(crate) filter: Option<String>,
    pub(crate) entity_id: Option<String>,
    pub(crate) domain: Option<String>,
    pub(crate) service_name: Option<String>,
    pub(crate) event_type: Option<String>,
    pub(crate) action_data: String,
    pub(crate) event_data: String,
    pub(crate) error: Option<String>,
    pub(crate) receipt: Option<String>,
    pub(crate) read_errors: [Option<String>; 4],
    pub(crate) shown: bool,
    pub(crate) connected: bool,
    pub(crate) response: bool,
    pub(crate) tab: usize,
    personal_address: Option<String>,
    personal_save: store::Slot,
}

/// Whether this connection may read Smart home state.
pub fn home_assistant_offered() -> bool {
    store::supports("home_assistant")
}

/// C `home_assistant_screen_new`.
pub fn new() -> ScreenRef {
    ScreenRef::new(Some("settings-home"), HomeScreen::new())
}

fn empty(s: &Option<String>) -> bool {
    s.as_deref().is_none_or(str::is_empty)
}

/// The clock the read cooldowns count in.
fn now_ms() -> f64 {
    #[cfg(test)]
    if let Some(now) = test_hooks::now() {
        return now;
    }
    epoch_milliseconds()
}

impl HomeScreen {
    pub(crate) fn new() -> HomeScreen {
        HomeScreen {
            account: with_store(|s| s.client.clone()),
            reads: Default::default(),
            write: None,
            poll: Poller::default(),
            status: None,
            entities: None,
            services: None,
            entity: None,
            service: None,
            filter: None,
            entity_id: None,
            domain: None,
            service_name: None,
            event_type: None,
            action_data: "{}".to_string(),
            event_data: "{}".to_string(),
            error: None,
            receipt: None,
            read_errors: Default::default(),
            shown: false,
            connected: false,
            response: false,
            tab: 0,
            personal_address: None,
            personal_save: None,
        }
    }

    fn current(&self) -> bool {
        let same = with_store(|s| match (&self.account, &s.client) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            _ => false,
        });
        same && home_assistant_offered()
    }

    fn repaint(cx: &Cx) {
        cx.relayout();
        cx.header_changed();
    }

    /// Submits a call whose answer comes back to `done` with its tag and the client it went out on.
    fn submit(cx: &Cx, operation: &str, args: Json, timeout_ms: i32, tag: usize) -> Ticket {
        let client = with_store(|s| s.client.clone());
        #[cfg(test)]
        if test_hooks::intercept(operation, &args, tag, client.clone()) {
            return Ticket { _live: None };
        }
        let done = cx.deliver(move |s: &mut HomeScreen, cx, req: Request| {
            if tag < 4 {
                s.reads[tag] = None;
            } else {
                s.write = None;
            }
            s.done(cx, req, client.as_ref());
        });
        let options = RequestOptions { tag: tag as i32, ..Default::default() };
        Ticket { _live: Some(store::call_with(operation, args, timeout_ms, options, done)) }
    }

    pub(crate) fn read_call(&mut self, cx: &Cx, tag: usize, operation: &str, args: Json) {
        let cooling = now_ms() < with_store(|s| s.home_retry_until[tag]);
        if !self.shown || !self.current() || self.reads[tag].is_some() || cooling || !store::supports(operation) {
            return;
        }
        self.reads[tag] = Some(Self::submit(cx, operation, args, 0, tag));
    }

    pub(crate) fn entities_load(&mut self, cx: &Cx) {
        let mut args = Json::object();
        // Reconcile commands against all devices, regardless of the browsing filter.
        if with_store(|s| s.home_uncertain) {
            self.filter = None;
        }
        if !empty(&self.filter) {
            args.set_str("domain", self.filter.as_deref());
        }
        self.read_call(cx, READ_ENTITIES, "home_assistant_entities", args);
        if !empty(&self.entity_id) {
            let mut args = Json::object();
            args.set_str("id", self.entity_id.as_deref());
            self.read_call(cx, READ_ENTITY, "home_assistant_entity", args);
        }
    }

    /// C `done`: every read's and write's answer, by its tag.
    pub(crate) fn done(&mut self, cx: &Cx, req: Request, client: Option<&Arc<ApiClient>>) {
        let same = match (client, &self.account) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            _ => false,
        };
        if !self.current() || !same {
            return;
        }
        let tag = req.tag as usize;
        let result = req.result.as_ref().unwrap_or(&Json::Null);
        let retry_after = req.error.as_ref().map_or(-1.0, |e| e.retry_after);
        if tag >= WRITE_ACTION {
            let valid = req.ok
                && if tag == WRITE_EVENT { result.get("ok").bool_is(true) } else { result.get("entities").is_array() };
            with_store(|s| s.home_uncertain = !valid);
            self.receipt = Some(if valid {
                let head = if tag == WRITE_EVENT {
                    "Event accepted. This does not confirm automation completion."
                } else {
                    "Action accepted. Verify the device state below; reported changes do not confirm physical completion."
                };
                format!("{head}\n{}", result.pretty())
            } else {
                let why = if req.ok { "Invalid action receipt.".to_string() } else { api_error_description(req.error.as_ref()) };
                format!("{why}\nThe outcome may be unknown. Read the device state before sending another action. Nothing was retried.")
            });
            // Discard reads begun before the action so they cannot overwrite its follow-up state.
            self.reads[READ_ENTITIES] = None;
            self.reads[READ_ENTITY] = None;
            self.entities = None;
            self.entity = None;
            self.entities_load(cx);
        } else if !req.ok {
            if retry_after > 0.0 {
                let until = now_ms() + retry_after * 1000.0;
                with_store(|s| s.home_retry_until[tag] = until);
            }
            self.read_errors[tag] = Some(api_error_description(req.error.as_ref()));
            if tag == READ_STATUS {
                self.connected = false;
            }
            if tag == READ_STATUS || tag == READ_ENTITIES {
                self.poll.finished(true, retry_after);
            }
        } else if tag == READ_STATUS {
            self.status = Some(result.clone());
            self.connected = result.get("configured").bool_is(true) && result.get("connected").bool_is(true);
            self.read_errors[READ_STATUS] = None;
            if self.connected {
                self.entities_load(cx);
                if self.services.is_none() {
                    self.read_call(cx, READ_SERVICES, "home_assistant_services", Json::object());
                }
            }
            if self.reads[READ_ENTITIES].is_none() {
                self.poll.finished(false, -1.0);
            }
        } else if tag == READ_ENTITIES || tag == READ_SERVICES {
            let key = if tag == READ_ENTITIES { "entities" } else { "services" };
            if !result.get(key).is_array() {
                self.read_errors[tag] = Some("The server returned an invalid smart home list.".to_string());
            } else {
                self.read_errors[tag] = None;
                let list = Some(result.get(key).clone());
                if tag == READ_ENTITIES {
                    self.entities = list;
                    if req.args.get("domain").str_nonempty().is_none() {
                        with_store(|s| s.home_uncertain = false);
                    }
                } else {
                    self.services = list;
                }
            }
            if tag == READ_ENTITIES {
                self.poll.finished(self.read_errors[READ_ENTITIES].is_some(), -1.0);
            }
        } else if tag == READ_ENTITY {
            if !result.get("entity").is_object() {
                self.read_errors[READ_ENTITY] = Some("The server returned an invalid entity.".to_string());
            } else {
                self.read_errors[READ_ENTITY] = None;
                self.entity = Some(result.get("entity").clone());
            }
        }
        Self::repaint(cx);
    }

    pub(crate) fn load(&mut self, cx: &Cx) {
        self.read_call(cx, READ_STATUS, "home_assistant", Json::object());
    }

    fn offers_personal_setup(&self) -> bool {
        self.status.as_ref().is_some_and(|s| s.get("configured").bool_is(false)) && personal::can_write("set_me_home_assistant")
    }

    fn connect_personal(&mut self, cx: &Cx) {
        let Some(address) = self.personal_address.as_deref() else { return };
        let Some(args) = personal::home_connect_body(cx, address, || self.current() && self.offers_personal_setup()) else { return };
        self.error = None;
        self.personal_save = Some(store::call("set_me_home_assistant", args, 0, cx.deliver(|s: &mut Self, cx, req: Request| {
            s.personal_save = None;
            if !s.current() {
                return;
            }
            if req.ok && matches!(req.result.as_ref().and_then(PersonalConnection::home_assistant), Some(PersonalConnection::Connected { .. })) {
                s.personal_address = None;
                s.status = None;
                s.reads[READ_STATUS] = None;
                s.load(cx);
            } else if req.ok {
                s.error = Some(req.error_or_unexpected());
            } else {
                store::request_write_error_into(&mut s.error, &req);
            }
            Self::repaint(cx);
        })));
    }

    fn ask_text(cx: &Cx, label: &str, value: Option<&str>) -> Option<String> {
        #[cfg(test)]
        if let Some(answer) = test_hooks::dialog() {
            return answer;
        }
        let owner = cx.hwnd().unwrap_or_default();
        crate::dialogs::dialog_text(owner, "Smart home", label, "Apply", value)
    }

    fn send(&mut self, cx: &Cx) {
        let event = self.tab == 2;
        let op = if event { "home_assistant_event" } else { "home_assistant_action" };
        if !store::supports(op) || if event { empty(&self.event_type) } else { self.service.is_none() } {
            return;
        }
        let Some(data) = Json::parse_str(if event { &self.event_data } else { &self.action_data }).filter(Json::is_object) else {
            return;
        };
        let mut args = Json::object();
        args.set("data", data);
        if event {
            args.set_str("type", self.event_type.as_deref());
        } else {
            args.set_str("domain", self.domain.as_deref());
            args.set_str("service", self.service_name.as_deref());
            args.set_num("returnResponse", if self.response { 1.0 } else { 0.0 });
        }
        self.receipt = None;
        self.write = Some(Self::submit(cx, op, args, 60000, if event { WRITE_EVENT } else { WRITE_ACTION }));
    }

    fn response_optional(&self) -> bool {
        self.service.as_ref().is_some_and(|s| s.get("response").get("optional").bool_is(true))
    }
}

fn note(doc: &mut Doc, text: &str) {
    let w = doc.width;
    doc.text(0, w, text, FontId::Body, theme().ink, DT_LEFT | DT_WORDBREAK);
    doc.space(px(12));
}

fn button(doc: &mut Doc, text: &str, action: i32, arg: isize, enabled: bool) {
    let w = doc.width;
    doc.button(0, w, text, ButtonStyle::Bordered, action, arg, enabled);
    doc.space(px(8));
}

impl Screen for HomeScreen {
    fn flags(&self) -> ScreenFlags {
        ScreenFlags { searchable: true, ..Default::default() }
    }

    fn destroy(&mut self, _cx: &Cx) {
        self.poll.stop();
        self.reads = Default::default();
        self.write = None;
        self.personal_save = None;
        self.shown = false;
    }

    fn layout(&mut self, _cx: &Cx, doc: &mut Doc) {
        // A gap under the header, as the other screens' first rows have.
        doc.space(px(16));
        if !self.current() {
            note(doc, "Smart home requires access to Home Assistant on this server. Reopen this screen after reconnecting.");
            return;
        }
        let w = doc.width;
        for e in self.read_errors.iter().flatten() {
            doc.notice_box(0, w, e);
        }
        if let Some(e) = &self.error {
            doc.notice_box(0, w, e);
        }
        if let Some(r) = &self.receipt {
            note(doc, r);
        }
        let Some(status) = &self.status else {
            note(doc, "Checking Home Assistant connection...");
            return;
        };
        if status.get("configured").bool_is(false) {
            if self.offers_personal_setup() {
                note(doc, "Home Assistant is not configured.");
                let idle = self.personal_save.is_none();
                personal::layout_address(doc, self.personal_address.as_deref(), idle);
                button(doc, "Connect Home Assistant", personal::ACT_CONNECT, 0, idle && self.personal_address.is_some());
            } else {
                note(doc, "Home Assistant is not configured. Set HOME_ASSISTANT_URL and HOME_ASSISTANT_TOKEN on the server.");
            }
            return;
        }
        if !self.connected {
            note(doc, "Home Assistant is disconnected. Check the server connection and credentials, then refresh.");
            return;
        }
        let uncertain = with_store(|s| s.home_uncertain);
        note(doc, "Connected to Home Assistant");
        let (mut x, mut y) = (0, doc.y);
        for (i, tab) in ["Entities", "Actions", "Events"].into_iter().enumerate() {
            doc_tab(doc, &mut x, &mut y, 0, w, px(42), '\0', tab, None, self.tab == i, ACT_TAB, i as isize);
        }
        doc.y = y + px(50);
        if self.tab == 0 {
            let label = format!("Domain: {}", if empty(&self.filter) { "all" } else { self.filter.as_deref().unwrap_or("") });
            button(doc, &label, ACT_FILTER, 0, true);
            if let Some(entity) = &self.entity {
                note(doc, &entity.pretty());
            }
            match &self.entities {
                None => note(doc, "Loading entities..."),
                Some(list) if list.count() == 0 => note(doc, "No entities match this domain."),
                Some(_) => {}
            }
            let can_open = store::supports("home_assistant_entity");
            for (i, e) in self.entities.as_ref().map(Json::items).unwrap_or_default().iter().enumerate() {
                let Some(id) = e.get("id").str_nonempty() else { continue };
                let label = format!("{} ({id}): {}", e.get("name").str_or(id), e.get("state").str_or("unknown"));
                button(doc, &label, ACT_ENTITY, i as isize, can_open);
            }
        } else if self.tab == 1 {
            if !store::supports("home_assistant_services") {
                note(doc, "This server does not offer action discovery.");
                return;
            }
            let writing = self.write.is_some();
            if let Some(service) = &self.service {
                note(doc, &format!("{}.{}", self.domain.as_deref().unwrap_or(""), self.service_name.as_deref().unwrap_or("")));
                note(doc, &service.pretty());
                let label = if self.response { "Response data: requested" } else { "Response data: not requested" };
                button(doc, label, ACT_RESPONSE, 0, !writing && self.response_optional());
                button(doc, "Edit action data", ACT_DATA, 0, !writing);
                note(doc, &self.action_data);
                let can = !writing && !uncertain && store::supports("home_assistant_action");
                button(doc, if writing { "Sending..." } else { "Run action" }, ACT_SEND, 0, can);
            }
            if self.services.is_none() {
                note(doc, "Loading available actions...");
            }
            for (i, domain) in self.services.as_ref().map(Json::items).unwrap_or_default().iter().enumerate() {
                let services = domain.get("services");
                let Some(name) = domain.get("domain").str_nonempty() else { continue };
                note(doc, name);
                for k in 0..services.count().min(65536) {
                    let Some(key) = services.key(k) else { continue };
                    button(doc, &format!("{name}.{key}"), ACT_SERVICE, (i * 65536 + k) as isize, !writing);
                }
            }
        } else {
            let writing = self.write.is_some();
            note(doc, "Send event data to Home Assistant automations.");
            let label = if empty(&self.event_type) { "Choose event type" } else { self.event_type.as_deref().unwrap_or("") };
            button(doc, label, ACT_EVENT, 0, !writing);
            button(doc, "Edit event data", ACT_DATA, 0, !writing);
            note(doc, &self.event_data);
            let can = !writing && !uncertain && !empty(&self.event_type) && store::supports("home_assistant_event");
            button(doc, if writing { "Sending..." } else { "Fire event" }, ACT_SEND, 0, can);
        }
        if uncertain {
            note(doc, "Refresh entity states before sending another action.");
        }
    }

    fn header(&mut self, _cx: &Cx, info: &mut HeaderInfo) {
        info.title = "Smart home".to_string();
        info.buttons.push(HeaderButton {
            glyph: '\u{E72C}',
            action: ACT_REFRESH,
            enabled: self.current() && self.reads[READ_STATUS].is_none(),
            tip: Some("Refresh".to_string()),
            ..Default::default()
        });
    }

    fn action(&mut self, cx: &Cx, act: i32, arg: isize, _pt: POINT) {
        if !self.current() {
            return;
        }
        match act {
            personal::ACT_ADDRESS if self.offers_personal_setup() && self.personal_save.is_none() => {
                if let Some(address) = personal::edit_address(cx, self.personal_address.as_deref())
                    && cx.screen().is_live() && self.current() && self.offers_personal_setup()
                {
                    self.personal_address = (!address.is_empty()).then_some(address);
                }
            }
            personal::ACT_CONNECT if self.offers_personal_setup() && self.personal_save.is_none() => self.connect_personal(cx),
            ACT_REFRESH => {
                self.services = None;
                self.load(cx);
            }
            ACT_TAB if (0..3).contains(&arg) => self.tab = arg as usize,
            ACT_ENTITY => {
                let id = usize::try_from(arg)
                    .ok()
                    .and_then(|i| self.entities.as_ref().map(|e| e.at(i).get("id").str_nonempty().map(str::to_string)))
                    .flatten();
                if let Some(id) = id {
                    self.entity_id = Some(id);
                    self.entity = None;
                    self.reads[READ_ENTITY] = None;
                    self.entities_load(cx);
                }
            }
            ACT_FILTER | ACT_EVENT | ACT_DATA => {
                if self.write.is_some() {
                    return;
                }
                let events = self.tab == 2;
                let label = match act {
                    ACT_FILTER => "Domain (empty for all)",
                    ACT_EVENT => "Event type",
                    _ => "Data as a JSON object",
                };
                let current = match act {
                    ACT_FILTER => self.filter.clone(),
                    ACT_EVENT => self.event_type.clone(),
                    _ => Some(if events { self.event_data.clone() } else { self.action_data.clone() }),
                };
                let value = Self::ask_text(cx, label, current.as_deref());
                // Torn down while the editor was up (C `retired`): the screen goes once this returns.
                if !cx.screen().is_live() || !self.current() {
                    return;
                }
                if let Some(value) = value {
                    if act == ACT_DATA {
                        if Json::parse_str(&value).is_some_and(|d| d.is_object()) {
                            if events {
                                self.event_data = value;
                            } else {
                                self.action_data = value;
                            }
                            self.error = None;
                        } else {
                            self.error = Some("Enter a valid JSON object, such as {\"entity_id\":\"light.kitchen\"}.".to_string());
                        }
                    } else if act == ACT_FILTER {
                        self.filter = Some(value);
                        self.reads[READ_ENTITIES] = None;
                        self.entities = None;
                        self.entities_load(cx);
                    } else {
                        self.event_type = Some(value);
                    }
                }
            }
            ACT_SERVICE if self.write.is_none() && arg >= 0 => {
                let (d, k) = (arg as usize / 65536, arg as usize % 65536);
                let picked = self.services.as_ref().and_then(|list| {
                    let domain = list.at(d);
                    let services = domain.get("services");
                    let key = services.key(k)?;
                    let name = domain.get("domain").str_nonempty()?;
                    Some((name.to_string(), key.to_string(), services.get(key).clone()))
                });
                if let Some((name, key, service)) = picked {
                    let response = service.get("response");
                    self.response = response.is_object() && !response.get("optional").bool_is(true);
                    self.domain = Some(name);
                    self.service_name = Some(key);
                    self.service = Some(service);
                    let mut data = Json::object();
                    if !empty(&self.entity_id) {
                        data.set_str("entity_id", self.entity_id.as_deref());
                    }
                    self.action_data = data.serialize(false);
                }
            }
            ACT_RESPONSE if self.write.is_none() && self.response_optional() => self.response = !self.response,
            ACT_SEND if self.write.is_none() && !with_store(|s| s.home_uncertain) && self.connected => self.send(cx),
            _ => {}
        }
        Self::repaint(cx);
    }

    fn timer(&mut self, cx: &Cx, id: usize) {
        if self.poll.fired(id) {
            let delay = poll_delay_ms(self.poll.base_ms, self.poll.failures, self.poll.retry_after);
            if let Some(hwnd) = cx.hwnd() {
                // SAFETY: re-arms the poll's timer on the pane's own window.
                unsafe { SetTimer(Some(hwnd), id, delay.max(1) as u32, None) };
            }
            if self.reads[READ_STATUS].is_none() && self.reads[READ_ENTITIES].is_none() && self.write.is_none() {
                self.load(cx);
            }
        }
    }

    fn visible(&mut self, cx: &Cx, shown: bool) {
        self.shown = shown;
        if shown {
            if let Some(pane) = cx.pane() {
                self.poll.start(&pane, TIMER_POLL, 10000);
            }
            self.load(cx);
        } else {
            self.poll.stop();
            self.reads = Default::default();
        }
    }

    fn refresh(&mut self, cx: &Cx) {
        self.action(cx, ACT_REFRESH, 0, POINT::default());
    }

    fn can_leave(&mut self, cx: &Cx) -> bool {
        if self.write.is_none() {
            return true;
        }
        self.receipt = Some("Wait for the pending smart home command to finish before leaving this screen.".to_string());
        Self::repaint(cx);
        false
    }
}

/// Seams the C suite filled with macros (`store_call`, `GetTickCount64`, `dialog_text`): calls recorded instead of
/// sent, a settable clock, and scripted editor answers.
#[cfg(test)]
pub(crate) mod test_hooks {
    use briareus_core::api::ApiClient;
    use briareus_core::json::Json;
    use std::cell::{Cell, RefCell};
    use std::sync::Arc;

    /// One recorded call per tag (C `pending[tag]`), and how many there were.
    #[derive(Default)]
    pub(crate) struct Calls {
        pub(crate) count: [usize; 6],
        pub(crate) args: [Json; 6],
        pub(crate) clients: [Option<Arc<ApiClient>>; 6],
    }

    type Dialog = Box<dyn FnMut() -> Option<String>>;

    thread_local! {
        static CALLS: RefCell<Option<Calls>> = const { RefCell::new(None) };
        static NOW: Cell<Option<f64>> = const { Cell::new(None) };
        static DIALOG: RefCell<Option<Dialog>> = const { RefCell::new(None) };
    }

    /// Starts recording calls (and clears the clock and the editor).
    pub(crate) fn install(now: f64) {
        CALLS.with(|c| *c.borrow_mut() = Some(Calls::default()));
        NOW.with(|n| n.set(Some(now)));
        DIALOG.with(|d| *d.borrow_mut() = None);
    }
    pub(crate) fn uninstall() {
        CALLS.with(|c| *c.borrow_mut() = None);
        NOW.with(|n| n.set(None));
        DIALOG.with(|d| *d.borrow_mut() = None);
    }
    pub(crate) fn set_now(now: f64) {
        NOW.with(|n| n.set(Some(now)));
    }
    pub(crate) fn now() -> Option<f64> {
        NOW.with(Cell::get)
    }
    pub(crate) fn set_dialog(f: impl FnMut() -> Option<String> + 'static) {
        DIALOG.with(|d| *d.borrow_mut() = Some(Box::new(f)));
    }
    pub(crate) fn dialog() -> Option<Option<String>> {
        DIALOG.with(|d| d.borrow_mut().as_mut().map(|f| f()))
    }
    pub(crate) fn with_calls<R>(f: impl FnOnce(&mut Calls) -> R) -> R {
        CALLS.with(|c| f(c.borrow_mut().as_mut().expect("test hooks installed")))
    }
    /// Records the call when hooks are installed.
    pub(crate) fn intercept(_operation: &str, args: &Json, tag: usize, client: Option<Arc<ApiClient>>) -> bool {
        CALLS.with(|c| {
            let mut c = c.borrow_mut();
            let Some(calls) = c.as_mut() else { return false };
            calls.count[tag] += 1;
            calls.args[tag] = args.clone();
            calls.clients[tag] = client;
            true
        })
    }
}
