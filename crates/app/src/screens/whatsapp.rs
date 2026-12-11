//! The server's WhatsApp phone link: the account's status, its pairing QR code, Start and Log out. Sessions read and
//! send WhatsApp through their own tools; the client API has no chats or messages.

use super::{Cx, HeaderInfo, Screen, ScreenFlags, ScreenRef};
use crate::app;
use crate::common::Poller;
use crate::dialogs::dialog_text;
use crate::doc::{ButtonStyle, Doc};
use crate::picture::{picture_decode, picture_fit};
use crate::store::{self, Request};
use crate::theme::{DT_LEFT, DT_WORDBREAK, FontId, Picture, px, theme};
use briareus_core::Json;
use briareus_core::whatsapp::{Account, Accounts, qr_png};
use std::rc::Rc;
use std::sync::Arc;
use windows::Win32::Foundation::POINT;

pub(crate) const TIMER_POLL: usize = 1;
const ACT_ACCOUNT: i32 = 1000;
const ACT_START: i32 = 1004;
const ACT_QR: i32 = 1005;
const ACT_LOGOUT: i32 = 1006;
const ACT_WEB: i32 = 1008;

#[derive(Default)]
struct LinkScreen {
    shown: bool,
    poller: Poller,
    accounts: Option<Accounts>,
    account_id: Option<String>,
    qr: Option<Result<Rc<Picture>, String>>,
    read: store::Slot,
    pairing: store::Slot,
    write: store::Slot,
    read_error: Option<String>,
    action_error: Option<String>,
}

pub fn new() -> ScreenRef {
    ScreenRef::new(Some("whatsapp-inbox"), LinkScreen::default())
}

fn can_write(operation: &str) -> bool {
    store::can_manage() && store::supports(operation)
}

impl LinkScreen {
    fn account(&self) -> Option<&Account> {
        let id = self.account_id.as_deref()?;
        self.accounts.as_ref()?.accounts.iter().find(|a| a.id == id)
    }

    fn status(&self) -> Option<&str> {
        self.account().map(|a| a.status.as_str())
    }

    fn args(&self) -> Json {
        let mut args = Json::object();
        args.set_str("id", self.account_id.as_deref());
        args
    }

    fn select_account(&mut self, id: Option<String>) {
        if self.account_id != id {
            self.account_id = id;
            self.qr = None;
            self.pairing = None;
        }
    }

    fn read_finished(&mut self, cx: &Cx, req: &Request, parsed: bool) {
        self.read_error = (!parsed).then(|| req.error_or_unexpected());
        self.poller.finished(!parsed, req.error.as_ref().map_or(-1.0, |e| e.retry_after));
        cx.relayout();
    }

    fn load_status(&mut self, cx: &Cx) {
        if !self.shown || self.read.is_some() || self.write.is_some() || !store::supports("whatsapp_accounts") {
            return;
        }
        if self.account_id.is_none() || !store::supports("whatsapp_account") {
            self.refresh(cx);
            return;
        }
        let mut args = Json::object();
        args.set_str("id", self.account_id.as_deref());
        self.read = Some(store::call("whatsapp_account", args, 0, cx.deliver(|s: &mut Self, cx, req: Request| {
            s.read = None;
            let Some(account) = req.result.as_ref().and_then(|r| Account::parse(r.get("account")))
                .filter(|a| Some(a.id.as_str()) == s.account_id.as_deref())
            else {
                if req.error.as_ref().is_some_and(|e| e.status == 404) {
                    s.refresh(cx);
                } else {
                    s.read_finished(cx, &req, false);
                }
                return;
            };
            if let Some(row) = s.accounts.as_mut().and_then(|a| a.accounts.iter_mut().find(|a| a.id == account.id)) {
                *row = account;
            }
            s.load_view(cx);
        })));
    }

    fn load_view(&mut self, cx: &Cx) {
        self.read_error = None;
        if self.status() == Some("SCAN_QR_CODE") {
            self.load_qr(cx);
        } else {
            self.qr = None;
            self.pairing = None;
        }
        self.poller.finished(false, -1.0);
        cx.relayout();
    }

    fn load_qr(&mut self, cx: &Cx) {
        if self.pairing.is_some() || self.status() != Some("SCAN_QR_CODE") || !store::supports("whatsapp_qr") {
            return;
        }
        self.pairing = Some(store::call("whatsapp_qr", self.args(), 0, cx.deliver(|s: &mut Self, cx, req: Request| {
            s.pairing = None;
            let picture = req.result.as_ref().and_then(qr_png).and_then(|png| picture_decode(&png, 0, 0));
            s.qr = Some(picture.map(|d| Rc::new(d.picture)).ok_or_else(|| req.error_or_unexpected()));
            cx.relayout();
        })));
        cx.relayout();
    }

    fn write(&mut self, cx: &Cx, operation: &'static str) {
        if self.write.is_some() || !can_write(operation) {
            return;
        }
        let client = store::with_store(|s| s.client.clone());
        let mut args = self.args();
        match operation {
            "whatsapp_start" => {
                if !self.accounts.as_ref().is_some_and(|a| a.configured)
                    || self.status().is_some_and(|s| !matches!(s, "STOPPED" | "FAILED"))
                {
                    return;
                }
                if self.account_id.is_none() {
                    let Some(id) = dialog_text(cx.hwnd().unwrap_or_default(), "Start WhatsApp", "Account name", "Start", Some("default"))
                    else { return };
                    if id.trim().is_empty() {
                        return;
                    }
                    args.set("id", id.trim());
                }
            }
            "whatsapp_logout" => {
                let Some(account) = self.account() else { return };
                let question = format!("Unlink {} from WhatsApp?", account.name);
                if !app::confirm("Log out of WhatsApp", &question, Some("Log out"), true) {
                    return;
                }
            }
            _ => return,
        }
        let same_client = store::with_store(|s| {
            s.client.as_ref().zip(client.as_ref()).is_some_and(|(current, previous)| Arc::ptr_eq(current, previous))
        });
        if !cx.screen().is_live() || !same_client || !can_write(operation) {
            return;
        }

        self.action_error = None;
        self.read = None;
        self.pairing = None;
        self.write = Some(store::call(operation, args, 0, cx.deliver(move |s: &mut Self, cx, req: Request| {
            s.write = None;
            if !req.ok {
                store::request_write_error_into(&mut s.action_error, &req);
                s.poller.finished(false, -1.0);
            } else {
                if operation == "whatsapp_logout" {
                    s.qr = None;
                    if let Some(row) = s.accounts.as_mut().and_then(|a| a.accounts.iter_mut().find(|a| Some(&a.id) == s.account_id.as_ref())) {
                        row.status = "STOPPED".into();
                    }
                }
                s.refresh(cx);
            }
            cx.relayout();
        })));
        cx.relayout();
    }
}

impl Screen for LinkScreen {
    fn flags(&self) -> ScreenFlags {
        ScreenFlags { effective_visibility: true, ..Default::default() }
    }

    fn header(&mut self, _cx: &Cx, info: &mut HeaderInfo) {
        info.title = "WhatsApp".into();
    }

    fn visible(&mut self, cx: &Cx, shown: bool) {
        self.shown = shown;
        if shown {
            if let Some(pane) = cx.pane() {
                self.poller.start(&pane, TIMER_POLL, 5000);
            }
            self.refresh(cx);
        } else {
            self.poller.stop();
            self.read = None;
            self.pairing = None;
            self.qr = None;
        }
    }

    fn destroy(&mut self, cx: &Cx) {
        self.visible(cx, false);
        self.write = None;
    }

    fn timer(&mut self, cx: &Cx, id: usize) {
        if self.poller.fired(id) {
            self.load_status(cx);
        }
    }

    fn refresh(&mut self, cx: &Cx) {
        if !self.shown || self.read.is_some() || self.write.is_some() || !store::supports("whatsapp_accounts") {
            return;
        }
        self.read = Some(store::call("whatsapp_accounts", Json::object(), 0, cx.deliver(|s: &mut Self, cx, req: Request| {
            s.read = None;
            let Some(accounts) = req.result.as_ref().and_then(Accounts::parse) else {
                s.read_finished(cx, &req, false);
                return;
            };
            s.accounts = Some(accounts);
            if s.account().is_none() {
                let first = s.accounts.as_ref().and_then(|a| a.accounts.first()).map(|a| a.id.clone());
                s.select_account(first);
            }
            s.load_view(cx);
        })));
    }

    fn layout(&mut self, _cx: &Cx, doc: &mut Doc) {
        let w = doc.width;
        // A gap under the header, as the other screens' first rows have.
        doc.space(px(16));
        if !store::supports("whatsapp_accounts") {
            doc.empty_state(0, w, '\0', "WhatsApp is unavailable.", None);
            return;
        }
        for error in [&self.read_error, &self.action_error].into_iter().flatten() {
            doc.notice_box(0, w, error);
        }
        let Some(accounts) = &self.accounts else {
            if self.read_error.is_none() {
                doc.loading(0, w, Some("Loading WhatsApp…"));
            }
            return;
        };
        if !accounts.configured {
            doc.empty_state(0, w, '\0', "WhatsApp is not configured on this server.", None);
            doc.button(0, 0, "Open WhatsApp Web", ButtonStyle::Prominent, ACT_WEB, 0, true);
            return;
        }
        let busy = self.write.is_some();
        if accounts.accounts.len() > 1 {
            doc.section(0, w, "Account");
            for (i, account) in accounts.accounts.iter().enumerate() {
                let selected = Some(&account.id) == self.account_id.as_ref();
                let style = if selected { ButtonStyle::Prominent } else { ButtonStyle::Bordered };
                doc.button(0, w, &account.name, style, ACT_ACCOUNT, i as isize, !busy && !selected);
                doc.space(px(4));
            }
        }

        if self.status() != Some("WORKING") {
            let status = match self.status() {
                Some("STARTING") => "Connecting to WhatsApp…",
                Some("SCAN_QR_CODE") => "On your phone, open WhatsApp → Linked devices → Link a device.",
                Some("FAILED") => "The WhatsApp connection failed.",
                _ => "No phone is connected.",
            };
            doc.text(0, w, status, FontId::Body, theme().ink, DT_LEFT | DT_WORDBREAK);
            if self.status().is_none_or(|s| matches!(s, "STOPPED" | "FAILED")) && can_write("whatsapp_start") {
                doc.button(0, 0, "Start", ButtonStyle::Prominent, ACT_START, 0, !busy);
            }
            if self.status() == Some("SCAN_QR_CODE") && store::supports("whatsapp_qr") {
                match &self.qr {
                    Some(Ok(picture)) => {
                        let picture = picture.clone();
                        let (width, height) = picture_fit(picture.width, picture.height, w.min(px(256)), px(256));
                        doc.custom(0, width, height, Box::new(move |_, _, cv, rc| cv.draw_picture(&picture, rc)), 0, 0);
                    }
                    Some(Err(error)) => { doc.notice_box(0, w, error); }
                    None => {}
                }
                doc.button(0, 0, "Refresh QR code", ButtonStyle::Bordered, ACT_QR, 0, !busy && self.pairing.is_none());
            }
        }

        if self.status() == Some("WORKING") {
            let account = self.account().map_or("", |a| a.name.as_str());
            let text = format!("Connected as {account}. Sessions read and send WhatsApp through their session tools.");
            doc.text(0, w, &text, FontId::Body, theme().ink, DT_LEFT | DT_WORDBREAK);
        }
        if self.account().is_some() && can_write("whatsapp_logout") {
            doc.button(0, 0, "Log out", ButtonStyle::Plain, ACT_LOGOUT, 0, !busy);
        }
    }

    fn action(&mut self, cx: &Cx, action: i32, arg: isize, _pt: POINT) {
        if !self.shown || self.write.is_some() || !store::supports("whatsapp_accounts") {
            return;
        }
        match action {
            ACT_ACCOUNT => {
                if let Some(account) = self.accounts.as_ref().and_then(|a| a.accounts.get(arg as usize)) {
                    self.select_account(Some(account.id.clone()));
                    self.read = None;
                    self.read_error = None;
                    self.action_error = None;
                    self.load_status(cx);
                    cx.relayout();
                }
            }
            ACT_START => self.write(cx, "whatsapp_start"),
            ACT_LOGOUT => self.write(cx, "whatsapp_logout"),
            ACT_QR => self.load_qr(cx),
            ACT_WEB if self.accounts.as_ref().is_some_and(|accounts| !accounts.configured) => {
                app::show_detail(super::web_app::new(super::web_app::WebApp::WhatsApp));
            }
            _ => {}
        }
    }
}
