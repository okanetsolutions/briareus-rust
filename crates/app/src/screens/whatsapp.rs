//! The operator's server-backed WhatsApp inbox.

use super::{Cx, HeaderInfo, Screen, ScreenFlags, ScreenRef};
use crate::app;
use crate::common::Poller;
use crate::dialogs::dialog_text;
use crate::doc::{ButtonStyle, Doc};
use crate::picture::{picture_decode, picture_fit};
use crate::store::{self, Request};
use crate::theme::{DT_LEFT, DT_WORDBREAK, FontId, Picture, px, theme};
use briareus_core::Json;
use briareus_core::whatsapp::{Account, Accounts, Conversation, MAX_PAGE_OFFSET, Media, Message, next_offset, qr_png};
use std::collections::HashSet;
use std::os::windows::ffi::OsStrExt;
use std::rc::Rc;
use std::sync::Arc;
use windows::Win32::Foundation::POINT;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{PCWSTR, w};

pub(crate) const TIMER_POLL: usize = 1;
const ACT_ACCOUNT: i32 = 1000;
const ACT_CHAT: i32 = 1001;
const ACT_BACK: i32 = 1002;
const ACT_SEND: i32 = 1003;
const ACT_START: i32 = 1004;
const ACT_QR: i32 = 1005;
const ACT_LOGOUT: i32 = 1006;
const ACT_MEDIA: i32 = 1007;
const ACT_WEB: i32 = 1008;
const ACT_MORE: i32 = 1009;

#[derive(Default)]
struct Pagination {
    next: Option<i32>,
    loaded_older: bool,
}

impl Pagination {
    fn update(&mut self, offset: Option<i32>, next: Option<i32>, added: usize) {
        if offset.is_some() || !self.loaded_older {
            self.next = next;
        } else if let Some(next) = &mut self.next {
            // New rows at the front move the boundary of the pages already loaded.
            let added = i32::try_from(added).unwrap_or(i32::MAX);
            *next = next.saturating_add(added).min(MAX_PAGE_OFFSET);
        }
        self.loaded_older |= offset.is_some();
    }
}

#[derive(Default)]
struct Inbox {
    shown: bool,
    poller: Poller,
    accounts: Option<Accounts>,
    account_id: Option<String>,
    conversations: Option<Vec<Conversation>>,
    conversation_pages: Pagination,
    chat: Option<Conversation>,
    messages: Option<Vec<Message>>,
    message_pages: Pagination,
    draft: String,
    qr: Option<Result<Rc<Picture>, String>>,
    read: store::Slot,
    pairing: store::Slot,
    receipt: store::Slot,
    write: store::Slot,
    download: store::Slot,
    read_error: Option<String>,
    action_error: Option<String>,
}

pub fn new() -> ScreenRef {
    ScreenRef::new(Some("whatsapp-inbox"), Inbox::default())
}

fn can_write(operation: &str) -> bool {
    store::can_manage() && store::supports(operation)
}

impl Inbox {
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
        if let Some(chat) = &self.chat {
            args.set("chat", chat.id.as_str());
        }
        args
    }

    fn clear_chat(&mut self) {
        self.chat = None;
        self.messages = None;
        self.message_pages = Pagination::default();
        self.draft.clear();
        self.receipt = None;
        self.download = None;
    }

    fn clear_conversations(&mut self) {
        self.conversations = None;
        self.conversation_pages = Pagination::default();
    }

    fn select_account(&mut self, id: Option<String>) {
        if self.account_id != id {
            self.account_id = id;
            self.clear_conversations();
            self.clear_chat();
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
        if self.status() != Some("SCAN_QR_CODE") {
            self.qr = None;
            self.pairing = None;
        }
        if self.status() != Some("WORKING") {
            self.clear_chat();
            self.clear_conversations();
        }
        if self.status() == Some("SCAN_QR_CODE") {
            self.load_qr(cx);
        }
        self.load_page(cx, None);
    }

    fn load_page(&mut self, cx: &Cx, offset: Option<i32>) {
        if self.read.is_some() {
            return;
        }
        let operation = if self.chat.is_some() { "whatsapp_messages" } else { "whatsapp_conversations" };
        if self.status() != Some("WORKING") || !store::supports(operation) {
            self.poller.finished(false, -1.0);
            cx.relayout();
            return;
        }
        let mut args = self.args();
        if let Some(offset) = offset {
            args.set_num("offset", f64::from(offset));
        }
        self.read = Some(store::call(operation, args, 0, cx.deliver(move |s: &mut Self, cx, req: Request| {
            s.read = None;
            let parsed = req.result.as_ref().is_some_and(|result| {
                if operation == "whatsapp_messages" {
                    if let Some(messages) = Message::list(result) {
                        let added = s.merge_messages(messages);
                        s.message_pages.update(offset, next_offset(result), added);
                        return true;
                    }
                } else if let Some(conversations) = Conversation::list(result) {
                    let added = s.merge_conversations(conversations, offset.is_some());
                    s.conversation_pages.update(offset, next_offset(result), added);
                    return true;
                }
                false
            });
            s.read_finished(cx, &req, parsed);
        })));
        cx.relayout();
    }

    fn merge_conversations(&mut self, mut page: Vec<Conversation>, older: bool) -> usize {
        let previous_count = self.conversations.as_ref().map_or(0, Vec::len);
        if older {
            let mut previous = self.conversations.take().unwrap_or_default();
            previous.append(&mut page);
            page = previous;
        } else if self.conversation_pages.loaded_older {
            page.extend(self.conversations.take().unwrap_or_default());
        }
        let mut seen = HashSet::new();
        page.retain(|chat| seen.insert(chat.id.clone()));
        let added = page.len().saturating_sub(previous_count);
        self.conversations = Some(page);
        added
    }

    fn merge_messages(&mut self, mut newest: Vec<Message>) -> usize {
        let previous = self.messages.take().unwrap_or_default();
        let previous_count = previous.len();
        newest.extend(previous);
        let mut seen = HashSet::new();
        newest.retain(|message| seen.insert(message.id.clone()));
        newest.sort_by(|a, b| b.timestamp.total_cmp(&a.timestamp));
        let added = newest.len() - previous_count;
        self.messages = Some(newest);
        added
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

    fn open_chat(&mut self, cx: &Cx, chat: Conversation) {
        if self.status() != Some("WORKING") || !store::supports("whatsapp_messages") {
            return;
        }
        self.read = None;
        self.action_error = None;
        self.chat = Some(chat);
        self.load_view(cx);
        if can_write("whatsapp_read") {
            self.receipt = Some(store::call("whatsapp_read", self.args(), 0, cx.deliver(|s: &mut Self, cx, req: Request| {
                s.receipt = None;
                if !req.ok {
                    store::request_write_error_into(&mut s.action_error, &req);
                    cx.relayout();
                }
            })));
        }
        if let Some(pane) = cx.pane() {
            pane.scroll_to_top();
        }
    }

    fn write(&mut self, cx: &Cx, operation: &'static str) {
        if self.write.is_some() || !can_write(operation) {
            return;
        }
        let client = store::with_store(|s| s.client.clone());
        let mut args = self.args();
        match operation {
            "whatsapp_send" => {
                let Some(chat) = &self.chat else { return };
                if self.status() != Some("WORKING") || !store::supports("whatsapp_messages") {
                    return;
                }
                let label = format!("Message to {}", chat.name);
                let Some(text) = dialog_text(cx.hwnd().unwrap_or_default(), "WhatsApp message", &label, "Send", Some(&self.draft))
                else { return };
                self.draft = text.trim().to_owned();
                if self.draft.is_empty() || self.draft.encode_utf16().count() > 8000 {
                    self.action_error = Some("Write a message of 1–8000 characters.".into());
                    cx.relayout();
                    return;
                }
                args.set("text", self.draft.as_str());
            }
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
                args.remove("chat");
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
        if operation != "whatsapp_send" {
            self.read = None;
            self.pairing = None;
        }
        self.write = Some(store::call(operation, args, 0, cx.deliver(move |s: &mut Self, cx, req: Request| {
            s.write = None;
            if !req.ok {
                store::request_write_error_into(&mut s.action_error, &req);
                s.poller.finished(false, -1.0);
            } else if operation == "whatsapp_send" {
                if s.chat.as_ref().is_some_and(|chat| Some(chat.id.as_str()) == req.args.get("chat").str()) {
                    s.draft.clear();
                    if let Some(message) = req.result.as_ref().and_then(|r| Message::parse(r.get("message"))) {
                        s.merge_messages(vec![message]);
                    } else {
                        s.action_error = Some("WhatsApp returned an invalid send receipt. Check the chat before sending again.".into());
                    }
                }
                s.poller.finished(false, -1.0);
            } else {
                if operation == "whatsapp_logout" {
                    s.clear_chat();
                    s.clear_conversations();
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

    fn open_media(&mut self, cx: &Cx, index: usize) {
        if self.chat.is_none() || self.download.is_some() || !store::supports("whatsapp_media") {
            return;
        }
        let Some(message) = self.messages.as_ref().and_then(|rows| rows.get(index)) else { return };
        let Some(media) = &message.media else { return };
        let filename = media_filename(media);
        let mut args = self.args();
        args.set("message", message.id.as_str());
        self.action_error = None;
        self.download = Some(store::call_background("whatsapp_media", args, 0, cx.deliver(move |s: &mut Self, cx, req: Request| {
            s.download = None;
            if let Some(bytes) = req.bytes {
                if s.shown && store::supports("whatsapp_media") {
                    save_media(&filename, &bytes);
                }
            } else {
                s.action_error = Some(req.error_or_unexpected());
            }
            cx.relayout();
        })));
        cx.relayout();
    }
}

fn media_filename(media: &Media) -> String {
    if !media.filename.is_empty() {
        return media.filename.chars()
            .map(|c| if c.is_control() || "<>:\"/\\|?*".contains(c) { '_' } else { c })
            .collect();
    }
    let extension = match media.mimetype.split(';').next().unwrap_or("") {
        "application/pdf" => "pdf",
        "audio/mpeg" => "mp3",
        "audio/ogg" => "ogg",
        "image/gif" => "gif",
        "image/jpeg" => "jpg",
        "image/png" => "png",
        "image/webp" => "webp",
        "video/mp4" => "mp4",
        _ => "bin",
    };
    format!("WhatsApp attachment.{extension}")
}

fn save_media(filename: &str, bytes: &[u8]) {
    let Some(path) = super::image::save_dialog(filename, "Save WhatsApp attachment") else { return };
    if std::fs::write(&path, bytes).is_err() {
        app::alert("Save WhatsApp attachment", "The attachment could not be written there.");
        return;
    }
    // Select the downloaded file in Explorer, as for an SFTP download.
    let args: Vec<u16> = "/select,\"".encode_utf16().chain(path.as_os_str().encode_wide()).chain(['"' as u16, 0]).collect();
    // SAFETY: the arguments are NUL-terminated and outlive the call.
    unsafe { ShellExecuteW(None, w!("open"), w!("explorer.exe"), PCWSTR(args.as_ptr()), PCWSTR::null(), SW_SHOWNORMAL) };
}

impl Screen for Inbox {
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
            self.download = None;
        }
    }

    fn destroy(&mut self, cx: &Cx) {
        self.visible(cx, false);
        self.write = None;
        self.receipt = None;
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

    fn back(&mut self, cx: &Cx) -> bool {
        if self.chat.is_none() {
            return false;
        }
        if self.write.is_some() {
            return true;
        }
        self.clear_chat();
        self.action_error = None;
        self.read = None;
        self.load_view(cx);
        if let Some(pane) = cx.pane() {
            pane.scroll_to_top();
        }
        true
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

        if self.account().is_some() && can_write("whatsapp_logout") {
            doc.button(0, 0, "Log out", ButtonStyle::Plain, ACT_LOGOUT, 0, !busy);
        }
        if self.status() != Some("WORKING") {
            return;
        }
        if let Some(chat) = &self.chat {
            doc.button(0, 0, "Back to chats", ButtonStyle::Plain, ACT_BACK, 0, !busy);
            doc.section(0, w, &chat.name);
            if can_write("whatsapp_send") && store::supports("whatsapp_messages") {
                doc.button(0, 0, "Write message", ButtonStyle::Prominent, ACT_SEND, 0, !busy);
                doc.space(px(8));
            }
            if store::supports("whatsapp_messages") {
                self.layout_messages(doc);
            }
        } else if !store::supports("whatsapp_conversations") {
            doc.empty_state(0, w, '\0', "WhatsApp chats are unavailable.", None);
        } else if let Some(chats) = &self.conversations {
            if chats.is_empty() {
                doc.empty_state(0, w, '\0', "No WhatsApp chats.", None);
            }
            for (i, chat) in chats.iter().enumerate() {
                let name = match chat.unread_count {
                    Some(count) if count > 0 => format!("{} ({count} unread)", chat.name),
                    _ => chat.name.clone(),
                };
                doc.button(0, w, &name, ButtonStyle::Bordered, ACT_CHAT, i as isize, !busy && store::supports("whatsapp_messages"));
                doc.space(px(4));
            }
            if self.conversation_pages.next.is_some() {
                doc.button(0, 0, "More chats", ButtonStyle::Bordered, ACT_MORE, 0, !busy && self.read.is_none());
            }
        } else if self.read_error.is_none() {
            doc.loading(0, w, Some("Loading chats…"));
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
            ACT_CHAT if self.chat.is_none() && store::supports("whatsapp_conversations") => {
                if let Some(chat) = self.conversations.as_ref().and_then(|rows| rows.get(arg as usize)) {
                    self.open_chat(cx, chat.clone());
                }
            }
            ACT_BACK => { self.back(cx); }
            ACT_SEND => self.write(cx, "whatsapp_send"),
            ACT_START => self.write(cx, "whatsapp_start"),
            ACT_LOGOUT => self.write(cx, "whatsapp_logout"),
            ACT_QR => self.load_qr(cx),
            ACT_MEDIA => self.open_media(cx, arg as usize),
            ACT_MORE => {
                let pages = if self.chat.is_some() { &self.message_pages } else { &self.conversation_pages };
                if let Some(offset) = pages.next {
                    self.load_page(cx, Some(offset));
                }
            }
            ACT_WEB if self.accounts.as_ref().is_some_and(|accounts| !accounts.configured) => {
                app::show_detail(super::web_app::new(super::web_app::WebApp::WhatsApp));
            }
            _ => {}
        }
    }
}

impl Inbox {
    fn layout_messages(&self, doc: &mut Doc) {
        let w = doc.width;
        let Some(messages) = &self.messages else {
            if self.read_error.is_none() {
                doc.loading(0, w, Some("Loading messages…"));
            }
            return;
        };
        if messages.is_empty() {
            doc.empty_state(0, w, '\0', "No messages in this chat.", None);
        }
        for (i, message) in messages.iter().enumerate() {
            doc.text(0, w, if message.from_me { "You" } else { &message.sender }, FontId::Caption, theme().muted, DT_LEFT | DT_WORDBREAK);
            if !message.text.is_empty() {
                doc.text(0, w, &message.text, FontId::Body, theme().ink, DT_LEFT | DT_WORDBREAK);
            }
            if message.media.is_some() && store::supports("whatsapp_media") {
                doc.button(0, 0, "Open media", ButtonStyle::Plain, ACT_MEDIA, i as isize, self.download.is_none());
            }
            doc.space(px(10));
        }
        if self.message_pages.next.is_some() {
            doc.button(0, 0, "Load older messages", ButtonStyle::Bordered, ACT_MORE, 0, self.read.is_none() && self.write.is_none());
        }
    }
}
