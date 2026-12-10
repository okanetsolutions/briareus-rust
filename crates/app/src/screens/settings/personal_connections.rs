//! The current user's GitHub and Home Assistant connections.

use super::{is_store_client, store_client, store_device};
use crate::doc::{ButtonStyle, Doc};
use crate::screens::{Cx, HeaderInfo, Screen, ScreenRef};
use crate::store::{self, Request, Slot};
use crate::theme::{DT_WORDBREAK, FontId, px, theme};
use crate::{app, dialogs};
use briareus_core::api::ApiClient;
use briareus_core::json::Json;
use briareus_core::personal_connections::PersonalConnection;
use briareus_core::ssh_settings::wipe_string;
use std::sync::Arc;
use windows::Win32::Foundation::POINT;

pub(super) const ID: &str = "settings-personal-connections";
pub(crate) const ACT_ADDRESS: i32 = 1000;
pub(crate) const ACT_CONNECT: i32 = 1001;
const ACT_DISCONNECT: i32 = 1002;

struct Service {
    name: &'static str,
    get: &'static str,
    set: &'static str,
    delete: &'static str,
    token_label: &'static str,
    parse: fn(&Json) -> Option<PersonalConnection>,
}

const SERVICES: [Service; 2] = [
    Service {
        name: "GitHub",
        get: "me_github",
        set: "set_me_github",
        delete: "delete_me_github",
        token_label: "Personal access token",
        parse: PersonalConnection::github,
    },
    Service {
        name: "Home Assistant",
        get: "me_home_assistant",
        set: "set_me_home_assistant",
        delete: "delete_me_home_assistant",
        token_label: "Long-lived access token",
        parse: PersonalConnection::home_assistant,
    },
];
const HOME: usize = 1;

#[derive(Default)]
struct Connection {
    status: Option<PersonalConnection>,
    error: Option<String>,
    request: Slot,
}

struct PersonalConnections {
    client: Option<Arc<ApiClient>>,
    device: Option<String>,
    connections: [Connection; SERVICES.len()],
    address: Option<String>,
}

pub(super) fn offered() -> bool {
    store::can_manage() || SERVICES.iter().any(|s| store::supports(s.get))
}

pub(crate) fn new() -> ScreenRef {
    ScreenRef::new(Some(ID), PersonalConnections {
        client: store_client(),
        device: store_device(),
        connections: Default::default(),
        address: None,
    })
}

pub(crate) fn can_write(operation: &str) -> bool {
    store::can_manage() && store::supports(operation)
}

pub(crate) fn layout_address(doc: &mut Doc, address: Option<&str>, enabled: bool) {
    doc.field_label(0, doc.width, "Home Assistant address", theme().ink, None);
    doc.button(0, doc.width, address.unwrap_or("Enter address"), ButtonStyle::Bordered, ACT_ADDRESS, 0, enabled);
    doc.space(px(8));
}

pub(crate) fn edit_address(cx: &Cx, address: Option<&str>) -> Option<String> {
    dialogs::dialog_text(cx.hwnd().unwrap_or_default(), "Home Assistant", "Address (e.g. http://homeassistant.local:8123)", "Apply", address)
        .map(|value| value.trim().to_string())
}

fn connect_body(cx: &Cx, service: &Service, address: Option<&str>, allowed: impl FnOnce() -> bool) -> Option<Json> {
    let mut token = dialogs::dialog_password(cx.hwnd().unwrap_or_default(), service.name, service.token_label)?;
    let args = (cx.screen().is_live() && allowed()).then(|| {
        let mut args = Json::object();
        args.set_str("url", address);
        args.set("token", token.trim());
        args
    });
    wipe_string(&mut token);
    args
}

pub(crate) fn home_connect_body(cx: &Cx, address: &str, allowed: impl FnOnce() -> bool) -> Option<Json> {
    connect_body(cx, &SERVICES[HOME], Some(address), allowed)
}

impl PersonalConnections {
    fn current(&self) -> bool {
        self.client.is_some() && is_store_client(&self.client) && self.device == store_device()
    }

    fn address(&self) -> Option<&str> {
        if let Some(address) = &self.address {
            return (!address.is_empty()).then_some(address.as_str());
        }
        match &self.connections[HOME].status {
            Some(PersonalConnection::Connected { detail }) => detail.as_deref(),
            _ => None,
        }
    }

    fn submit(&mut self, cx: &Cx, i: usize, operation: &'static str, args: Json) {
        self.connections[i].request = Some(store::call(operation, args, 0, cx.deliver(move |s: &mut Self, cx, req| {
            s.done(cx, i, req);
        })));
        cx.relayout();
    }

    fn done(&mut self, cx: &Cx, i: usize, req: Request) {
        let current = self.current();
        let state = &mut self.connections[i];
        state.request = None;
        if !current {
            return;
        }
        let service = &SERVICES[i];
        if req.ok && let Some(status) = req.result.as_ref().and_then(service.parse) {
            state.status = Some(status);
            state.error = None;
            if i == HOME && req.operation != service.get {
                self.address = None;
            }
        } else if !req.ok && req.operation != service.get {
            store::request_write_error_into(&mut state.error, &req);
        } else {
            state.error = Some(req.error_or_unexpected());
        }
        cx.relayout();
    }

    fn layout_connection(&self, doc: &mut Doc, i: usize) {
        let service = &SERVICES[i];
        let state = &self.connections[i];
        let w = doc.width;
        let idle = state.request.is_none();
        let connected = matches!(state.status, Some(PersonalConnection::Connected { .. }));
        doc.section(0, w, service.name);
        match &state.status {
            Some(PersonalConnection::Connected { detail }) => {
                let label = match detail {
                    Some(detail) if i == HOME => format!("Connected to {detail}"),
                    Some(detail) => format!("Connected as @{detail}"),
                    None => "Connected".to_string(),
                };
                doc.text(0, w, &label, FontId::Body, theme().ink, DT_WORDBREAK);
            }
            Some(PersonalConnection::Disconnected) => {
                doc.text(0, w, "Not connected", FontId::Body, theme().muted, DT_WORDBREAK);
            }
            None if !idle => {
                doc.loading(0, w, None);
            }
            None if state.error.is_none() => {
                doc.text(0, w, "Connection state unavailable", FontId::Body, theme().muted, DT_WORDBREAK);
            }
            None => {}
        }
        if let Some(error) = &state.error {
            doc.notice_box(0, w, error);
        }
        if can_write(service.set) {
            doc.space(px(8));
            if i == HOME {
                layout_address(doc, self.address(), idle);
            }
            let label = if connected { format!("Update {}", service.name) } else { format!("Connect {}", service.name) };
            doc.button(0, w, &label, ButtonStyle::Prominent, ACT_CONNECT, i as isize, idle && (i != HOME || self.address().is_some()));
        }
        if connected && can_write(service.delete) {
            doc.space(px(8));
            doc.button(0, w, &format!("Disconnect {}", service.name), ButtonStyle::Bordered, ACT_DISCONNECT, i as isize, idle);
        }
    }
}

impl Screen for PersonalConnections {
    fn header(&mut self, _cx: &Cx, info: &mut HeaderInfo) {
        info.title = "Personal connections".to_string();
    }

    fn layout(&mut self, _cx: &Cx, doc: &mut Doc) {
        if !self.current() {
            return;
        }
        self.layout_connection(doc, 0);
        doc.space(px(24));
        self.layout_connection(doc, HOME);
    }

    fn visible(&mut self, cx: &Cx, shown: bool) {
        if shown {
            self.refresh(cx);
        }
    }

    fn refresh(&mut self, cx: &Cx) {
        if !self.current() {
            return;
        }
        for (i, service) in SERVICES.iter().enumerate() {
            if self.connections[i].request.is_none() && store::supports(service.get) {
                self.submit(cx, i, service.get, Json::object());
            }
        }
    }

    fn destroy(&mut self, _cx: &Cx) {
        for state in &mut self.connections {
            state.request = None;
        }
    }

    fn action(&mut self, cx: &Cx, action: i32, arg: isize, _pt: POINT) {
        let i = if action == ACT_ADDRESS { HOME } else { arg as usize };
        let Some(service) = SERVICES.get(i) else { return };
        if !self.current() || self.connections[i].request.is_some() {
            return;
        }
        match action {
            ACT_ADDRESS if can_write(service.set) => {
                if let Some(address) = edit_address(cx, self.address()) && cx.screen().is_live() && self.current() && can_write(service.set) {
                    self.address = Some(address);
                    cx.relayout();
                }
            }
            ACT_CONNECT if can_write(service.set) => {
                let address = if i == HOME {
                    let Some(address) = self.address() else { return };
                    Some(address)
                } else {
                    None
                };
                if let Some(body) = connect_body(cx, service, address, || self.current() && can_write(service.set)) {
                    self.submit(cx, i, service.set, body);
                }
            }
            ACT_DISCONNECT if can_write(service.delete)
                && matches!(self.connections[i].status, Some(PersonalConnection::Connected { .. })) =>
            {
                let title = format!("Disconnect {}?", service.name);
                if app::confirm(&title, "This removes your personal connection from the server.", Some("Disconnect"), true)
                    && cx.screen().is_live() && self.current() && can_write(service.delete)
                {
                    self.submit(cx, i, service.delete, Json::object());
                }
            }
            _ => {}
        }
    }
}
