//! The operator's Slack inbox.

mod view;

use super::{Cx, HeaderInfo, Screen, ScreenFlags, ScreenRef};
use crate::doc::Doc;
use crate::store::{self, Request, Slot, StoreStream};
use briareus_core::api::{ApiClient, ApiError, ApiStreamCancel, api_error_description};
use briareus_core::json::Json;
use briareus_core::slack::{Conversation, File, Message, MessageUpdate, Person, Workspace, merge_history, send_changed};
use std::sync::{Arc, Mutex};
use windows::Win32::Foundation::POINT;
use windows::Win32::UI::WindowsAndMessaging::{KillTimer, SetTimer};

pub const REFRESH: i32 = 1950;
pub const WORKSPACE: i32 = 1951;
pub const CONVERSATION: i32 = 1952;
pub const THREAD: i32 = 1953;
pub const CLOSE_THREAD: i32 = 1954;
pub const SEND: i32 = 1955;
pub const REPLY: i32 = 1956;
pub const DIRECTORY: i32 = 1957;
pub const OPEN_DM: i32 = 1958;
pub const FILE: i32 = 1959;
pub const MORE_CONVERSATIONS: i32 = 1960;
pub const MORE_PEOPLE: i32 = 1961;
pub const MORE_MESSAGES: i32 = 1962;
pub const MORE_REPLIES: i32 = 1963;
pub(crate) const EVENTS_TIMER: usize = 1950;

enum HistoryLoad {
    New { mark: bool },
    Older,
    Live(Vec<MessageUpdate>),
}

pub(crate) trait InboxStream: Send + Sync {
    fn read(&self, emit: &mut dyn FnMut(&str, &[u8])) -> Result<(), ApiError>;
    fn cancel(&self);
}

impl InboxStream for StoreStream {
    fn read(&self, emit: &mut dyn FnMut(&str, &[u8])) -> Result<(), ApiError> {
        StoreStream::read(self, emit)
    }
    fn cancel(&self) {
        StoreStream::cancel(self);
    }
}

#[derive(Default)]
struct StreamEvents {
    history_changed: bool,
    workspace_changed: bool,
    ended: bool,
    error: Option<ApiError>,
    updates: Vec<(String, MessageUpdate)>,
}

struct Follow {
    stream: Arc<dyn InboxStream>,
    events: Arc<Mutex<StreamEvents>>,
}

#[cfg(test)]
type StreamOpener = Box<dyn Fn(&str, Json) -> Arc<dyn InboxStream>>;

pub fn offered() -> bool {
    store::supports("slack_workspaces")
}

fn can_write(op: &str) -> bool {
    store::can_manage() && store::supports(op)
}

pub fn new() -> ScreenRef {
    ScreenRef::new(Some("slack"), Inbox { client: store::with_store(|s| s.client.clone()), ..Default::default() })
}

#[cfg(test)]
pub(crate) fn new_with_stream(open: impl Fn(&str, Json) -> Arc<dyn InboxStream> + 'static) -> ScreenRef {
    let screen = new();
    screen.with_as(|s: &mut Inbox, _| s.open_stream = Some(Box::new(open)));
    screen
}

#[cfg(test)]
pub(crate) fn stream_ended(screen: &ScreenRef) -> bool {
    screen.with_as(|s: &mut Inbox, _| {
        s.stream.as_ref().is_some_and(|follow| follow.events.lock().unwrap().ended)
    }).unwrap_or(false)
}

#[derive(Default)]
struct Inbox {
    client: Option<Arc<ApiClient>>,
    workspaces: Vec<Workspace>,
    workspace: i64,
    conversations: Vec<Conversation>,
    people: Vec<Person>,
    conversation_cursor: String,
    people_cursor: String,
    directory: bool,
    channel: String,
    details: Option<Conversation>,
    messages: Vec<Message>,
    message_cursor: String,
    thread: String,
    replies: Vec<Message>,
    reply_cursor: String,
    files: Vec<File>,
    workspace_read: Slot,
    conversation_list: Slot,
    people_read: Slot,
    details_read: Slot,
    messages_read: Slot,
    thread_read: Slot,
    mark: Slot,
    write: Slot,
    download: Option<Arc<ApiStreamCancel>>,
    stream: Option<Follow>,
    stream_failed: bool,
    #[cfg(test)]
    open_stream: Option<StreamOpener>,
    error: Option<String>,
}

impl Inbox {
    fn current(&self) -> bool {
        offered() && store::with_store(|s| match (&self.client, &s.client) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            _ => false,
        })
    }

    fn workspace_args(&self) -> Json {
        let mut args = Json::object();
        args.set_num("id", self.workspace as f64);
        args
    }

    fn conversation_args(&self) -> Json {
        let mut args = self.workspace_args();
        args.set("channel", self.channel.as_str());
        args
    }

    fn load_workspaces(&mut self, cx: &Cx) {
        if !self.current() || store::is_pending(&self.workspace_read) || store::is_pending(&self.write) {
            return;
        }
        self.error = None;
        self.workspace_read = Some(store::call("slack_workspaces", Json::object(), 0, cx.deliver(|s: &mut Inbox, cx, req: Request| {
            s.workspace_read = None;
            if !s.current() {
                return;
            }
            if let Some(rows) = req.result.as_ref().and_then(Workspace::list) {
                s.workspaces = rows;
                if s.workspaces.iter().any(|w| w.id == s.workspace) {
                    s.start_stream(cx);
                    s.load_conversations(cx, false);
                    s.load_people(cx, false);
                    s.load_details(cx);
                    s.load_messages(cx, HistoryLoad::New { mark: false });
                    s.load_thread(cx, false);
                } else {
                    let id = s.workspaces.first().map_or(0, |row| row.id);
                    s.select_workspace(cx, id);
                }
            } else {
                s.error = Some(req.error_or_unexpected());
            }
            cx.relayout();
        })));
        cx.relayout();
    }

    fn select_workspace(&mut self, cx: &Cx, id: i64) {
        if id == self.workspace {
            return;
        }
        self.stop_stream(cx);
        self.close_conversation();
        self.workspace = id;
        self.conversations.clear();
        self.people.clear();
        self.conversation_cursor.clear();
        self.people_cursor.clear();
        self.conversation_list = None;
        self.people_read = None;
        self.directory = false;
        self.error = None;
        if id != 0 {
            self.start_stream(cx);
            self.load_conversations(cx, false);
            self.load_people(cx, false);
        }
        cx.relayout();
    }

    fn load_conversations(&mut self, cx: &Cx, more: bool) {
        if !store::supports("slack_conversations") || store::is_pending(&self.conversation_list) {
            return;
        }
        let mut args = self.workspace_args();
        if more {
            args.set("cursor", self.conversation_cursor.as_str());
        }
        self.conversation_list = Some(store::call("slack_conversations", args, 0, cx.deliver(move |s: &mut Inbox, cx, req: Request| {
            s.conversation_list = None;
            if let Some(page) = req.result.as_ref().and_then(Conversation::page) {
                if !more {
                    s.conversations.clear();
                }
                for row in page.items {
                    if !s.conversations.iter().any(|c| c.id == row.id) {
                        s.conversations.push(row);
                    }
                }
                s.conversation_cursor = page.next;
            } else {
                s.error = Some(req.error_or_unexpected());
            }
            cx.relayout();
        })));
    }

    fn load_people(&mut self, cx: &Cx, more: bool) {
        if !store::supports("slack_people") || store::is_pending(&self.people_read) {
            return;
        }
        let mut args = self.workspace_args();
        if more {
            args.set("cursor", self.people_cursor.as_str());
        }
        self.people_read = Some(store::call("slack_people", args, 0, cx.deliver(move |s: &mut Inbox, cx, req: Request| {
            s.people_read = None;
            if let Some(page) = req.result.as_ref().and_then(Person::page) {
                if !more {
                    s.people.clear();
                }
                s.people.extend(page.items);
                s.people_cursor = page.next;
            } else {
                s.error = Some(req.error_or_unexpected());
            }
            cx.relayout();
        })));
    }

    fn close_conversation(&mut self) {
        self.channel.clear();
        self.details = None;
        self.messages.clear();
        self.message_cursor.clear();
        self.details_read = None;
        self.messages_read = None;
        self.mark = None;
        self.close_thread();
        if let Some(download) = self.download.take() {
            download.cancel();
        }
    }

    fn open_conversation(&mut self, cx: &Cx, channel: String) {
        self.close_conversation();
        self.directory = false;
        self.channel = channel;
        self.error = None;
        self.load_details(cx);
        self.load_messages(cx, HistoryLoad::New { mark: true });
        cx.relayout();
    }

    fn load_details(&mut self, cx: &Cx) {
        if self.channel.is_empty() || !store::supports("slack_conversation") || store::is_pending(&self.details_read) {
            return;
        }
        self.details_read = Some(store::call("slack_conversation", self.conversation_args(), 0, cx.deliver(|s: &mut Inbox, cx, req: Request| {
            s.details_read = None;
            if let Some(details) = req.result.as_ref().and_then(Conversation::one) {
                s.details = Some(details);
            } else {
                s.error = Some(req.error_or_unexpected());
            }
            cx.relayout();
        })));
    }

    fn load_messages(&mut self, cx: &Cx, mode: HistoryLoad) {
        if self.channel.is_empty() || !store::supports("slack_messages") || store::is_pending(&self.messages_read) {
            return;
        }
        let mut args = self.conversation_args();
        if matches!(mode, HistoryLoad::Older) {
            args.set("cursor", self.message_cursor.as_str());
        }
        self.messages_read = Some(store::call("slack_messages", args, 0, cx.deliver(move |s: &mut Inbox, cx, req: Request| {
            s.messages_read = None;
            let page = req.result.as_ref().and_then(Message::page);
            if page.is_none() {
                s.error = Some(req.error_or_unexpected());
            }
            match (mode, page) {
                (HistoryLoad::Live(updates), page) => {
                    merge_history(&mut s.messages, page.map_or_else(Vec::new, |page| page.items), updates);
                }
                (HistoryLoad::Older, Some(page)) => {
                    s.messages.extend(page.items);
                    s.message_cursor = page.next;
                }
                (HistoryLoad::New { mark }, Some(page)) => {
                    s.messages = page.items;
                    s.message_cursor = page.next;
                    if mark {
                        s.mark_read(cx);
                    }
                }
                _ => {}
            }
            cx.relayout();
        })));
    }

    fn mark_read(&mut self, cx: &Cx) {
        if !self.current() || !can_write("slack_read") {
            return;
        }
        let Some(latest) = self.messages.first() else { return };
        let mut args = self.conversation_args();
        args.set("ts", latest.ts.as_str());
        self.mark = Some(store::call("slack_read", args, 0, cx.deliver(|s: &mut Inbox, cx, req: Request| {
            s.mark = None;
            if !req.ok {
                s.error = Some(format!("Could not mark the Slack conversation read. {}", req.error_text()));
                cx.relayout();
            }
        })));
    }

    fn close_thread(&mut self) {
        self.thread.clear();
        self.replies.clear();
        self.reply_cursor.clear();
        self.thread_read = None;
    }

    fn load_thread(&mut self, cx: &Cx, more: bool) {
        if self.thread.is_empty() || !store::supports("slack_thread") || store::is_pending(&self.thread_read) {
            return;
        }
        let mut args = self.conversation_args();
        args.set("ts", self.thread.as_str());
        if more {
            args.set("cursor", self.reply_cursor.as_str());
        }
        self.thread_read = Some(store::call("slack_thread", args, 0, cx.deliver(move |s: &mut Inbox, cx, req: Request| {
            s.thread_read = None;
            if let Some(page) = req.result.as_ref().and_then(Message::page) {
                if !more {
                    s.replies.clear();
                }
                s.replies.extend(page.items.into_iter().filter(|m| m.ts != s.thread));
                s.reply_cursor = page.next;
            } else {
                s.error = Some(req.error_or_unexpected());
            }
            cx.relayout();
        })));
    }

    fn open_dm(&mut self, cx: &Cx, index: usize) {
        if !can_write("slack_open_dm") || !store::supports("slack_messages") || !self.directory {
            return;
        }
        let Some(person) = self.people.get(index).filter(|p| !p.deleted) else { return };
        let mut args = self.workspace_args();
        args.set("userId", person.id.as_str());
        self.error = None;
        self.write = Some(store::call("slack_open_dm", args, 0, cx.deliver(|s: &mut Inbox, cx, req: Request| {
            s.write = None;
            if let Some(row) = req.result.as_ref().and_then(Conversation::one) {
                let channel = row.id.clone();
                s.open_conversation(cx, channel);
                s.details = Some(row);
                s.load_conversations(cx, false);
            } else {
                s.error = Some(req.error_or_unexpected());
            }
            cx.relayout();
        })));
    }

    fn compose(&mut self, cx: &Cx, reply: bool) {
        if !can_write("slack_send") || self.channel.is_empty() || store::is_pending(&self.messages_read)
            || (reply && self.thread.is_empty())
        {
            return;
        }
        let Some(hwnd) = cx.hwnd() else { return };
        let title = if reply { "Reply in Slack thread" } else { "Send Slack message" };
        let Some(text) = crate::dialogs::dialog_slack_message(hwnd, title, self.channel_name()) else { return };
        if !cx.screen().is_live() || !self.current() || !can_write("slack_send") {
            return;
        }
        let mut args = self.conversation_args();
        args.set("text", text);
        if reply {
            args.set("threadTs", self.thread.as_str());
        }
        self.error = None;
        self.write = Some(store::call("slack_send", args, 0, cx.deliver(|s: &mut Inbox, cx, req: Request| {
            s.write = None;
            if req.ok {
                if req.result.as_ref().is_some_and(send_changed) {
                    s.select_workspace(cx, 0);
                    s.load_workspaces(cx);
                } else {
                    s.messages_read = None;
                    s.thread_read = None;
                    s.load_messages(cx, HistoryLoad::New { mark: false });
                    s.load_thread(cx, false);
                }
            } else {
                store::request_write_error_into(&mut s.error, &req);
            }
            cx.relayout();
        })));
    }

    fn download(&mut self, cx: &Cx, index: usize) {
        if self.download.is_some() || !store::supports("slack_file") {
            return;
        }
        let Some(file) = self.files.get(index).cloned() else { return };
        let Some(client) = self.client.clone() else { return };
        let mut args = self.workspace_args();
        args.set("file", file.id);
        let cancel = Arc::new(ApiStreamCancel::new());
        let worker = cancel.clone();
        let done = cancel.clone();
        self.error = None;
        if store::async_try_run(move || client.slack_file(args, &worker), cx.deliver(move |s: &mut Inbox, cx, result: Result<Vec<u8>, ApiError>| {
            if done.is_cancelled() {
                return;
            }
            s.download = None;
            if !s.current() || !store::supports("slack_file") {
                cx.relayout();
                return;
            }
            match result {
                Ok(bytes) => {
                    let name: String = file.name.chars().map(|c| if c.is_control() || "<>:\"/\\|?*".contains(c) { '_' } else { c }).collect();
                    if let Some(path) = super::image::save_dialog(&name, "Save Slack file")
                        && cx.screen().is_live() && s.current() && std::fs::write(path, bytes).is_err()
                    {
                        s.error = Some("The Slack file could not be saved there.".into());
                    }
                }
                Err(error) => {
                    if error.unauthorized() {
                        store::invalidate_credentials(&error);
                    }
                    s.error = Some(api_error_description(Some(&error)));
                }
            }
            cx.relayout();
        })) {
            self.download = Some(cancel);
        } else {
            self.error = Some("The Slack file download could not start.".into());
        }
        cx.relayout();
    }

    fn open_events(&self) -> Option<Arc<dyn InboxStream>> {
        let args = self.workspace_args();
        #[cfg(test)]
        if let Some(open) = &self.open_stream {
            return Some(open("slack_events", args));
        }
        StoreStream::new("slack_events", args).ok().map(|stream| stream as Arc<dyn InboxStream>)
    }

    fn start_stream(&mut self, cx: &Cx) {
        let Some(hwnd) = cx.hwnd() else { return };
        if self.workspace == 0 || !self.current() || !store::supports("slack_events") {
            return;
        }
        if self.stream.as_ref().is_some_and(|follow| !follow.events.lock().unwrap().ended) {
            return;
        }
        self.cancel_stream();
        self.stream_failed = false;
        // SAFETY: this pane owns the timer. It keeps ticking between connections until stop_stream kills it.
        unsafe { SetTimer(Some(hwnd), EVENTS_TIMER, 500, None) };
        let Some(stream) = self.open_events() else { return };
        let events = Arc::new(Mutex::new(StreamEvents::default()));
        let worker = stream.clone();
        let pending = events.clone();
        if store::async_try_run(move || {
            let result = worker.read(&mut |event, data| match event {
                "ready" | "message" | "message.changed" | "message.deleted" => {
                    let update = if matches!(event, "message.changed" | "message.deleted") {
                        MessageUpdate::parse(event, data)
                    } else {
                        None
                    };
                    let mut events = pending.lock().unwrap();
                    events.history_changed = true;
                    events.updates.extend(update);
                }
                "workspace.changed" | "workspace.removed" => pending.lock().unwrap().workspace_changed = true,
                _ => {}
            });
            let mut events = pending.lock().unwrap();
            events.ended = true;
            events.error = result.err();
        }, |_| {}) {
            self.stream = Some(Follow { stream, events });
        }
    }

    fn cancel_stream(&mut self) {
        if let Some(follow) = self.stream.take() {
            follow.stream.cancel();
        }
    }

    fn stop_stream(&mut self, cx: &Cx) {
        self.cancel_stream();
        if let Some(hwnd) = cx.hwnd() {
            // SAFETY: this pane owns the timer.
            unsafe { let _ = KillTimer(Some(hwnd), EVENTS_TIMER); }
        }
    }
}

impl Screen for Inbox {
    fn flags(&self) -> ScreenFlags {
        ScreenFlags { searchable: true, ..Default::default() }
    }

    fn visible(&mut self, cx: &Cx, shown: bool) {
        if shown && self.workspaces.is_empty() {
            self.load_workspaces(cx);
        }
    }

    fn refresh(&mut self, cx: &Cx) {
        self.load_workspaces(cx);
    }

    fn destroy(&mut self, cx: &Cx) {
        self.stop_stream(cx);
        self.close_conversation();
        *self = Self::default();
    }

    fn timer(&mut self, cx: &Cx, id: usize) {
        if id != EVENTS_TIMER || self.stream_failed {
            return;
        }
        if self.workspace == 0 || !self.current() || !store::supports("slack_events") {
            self.stop_stream(cx);
            return;
        }
        if store::is_pending(&self.write) || store::is_pending(&self.messages_read) || store::is_pending(&self.thread_read) {
            return;
        }
        let Some(follow) = &self.stream else {
            self.start_stream(cx);
            return;
        };
        let events = std::mem::take(&mut *follow.events.lock().unwrap());
        if let Some(error) = events.error {
            self.stop_stream(cx);
            self.stream_failed = true;
            if error.unauthorized() {
                store::invalidate_credentials(&error);
            } else {
                self.error = Some(error.description());
            }
            cx.relayout();
            return;
        }
        if events.ended {
            self.cancel_stream();
        }
        if events.workspace_changed {
            self.select_workspace(cx, 0);
            self.load_workspaces(cx);
        } else if events.history_changed {
            let updates = events.updates.into_iter()
                .filter_map(|(channel, update)| (channel == self.channel).then_some(update))
                .collect();
            self.load_messages(cx, HistoryLoad::Live(updates));
            self.load_thread(cx, false);
        }
    }

    fn header(&mut self, _cx: &Cx, info: &mut HeaderInfo) {
        info.title = "Slack inbox".into();
    }

    fn layout(&mut self, _cx: &Cx, doc: &mut Doc) {
        self.layout_inbox(doc);
    }

    fn action(&mut self, cx: &Cx, action: i32, arg: isize, _pt: POINT) {
        if !self.current() || store::is_pending(&self.write) {
            return;
        }
        let index = arg as usize;
        match action {
            REFRESH => self.load_workspaces(cx),
            WORKSPACE => {
                if let Some(row) = self.workspaces.get(index) {
                    self.select_workspace(cx, row.id);
                }
            }
            CONVERSATION if store::supports("slack_messages") => {
                if let Some(row) = self.conversations.get(index) {
                    self.open_conversation(cx, row.id.clone());
                }
            }
            THREAD if store::supports("slack_thread") => {
                if let Some(ts) = self.messages.get(index).map(|row| row.ts.clone()) {
                    self.close_thread();
                    self.thread = ts;
                    self.load_thread(cx, false);
                }
            }
            CLOSE_THREAD => self.close_thread(),
            SEND | REPLY => self.compose(cx, action == REPLY),
            DIRECTORY if store::supports("slack_people") && can_write("slack_open_dm") => self.directory = !self.directory,
            OPEN_DM => self.open_dm(cx, index),
            FILE => self.download(cx, index),
            MORE_CONVERSATIONS if !self.conversation_cursor.is_empty() => self.load_conversations(cx, true),
            MORE_PEOPLE if !self.people_cursor.is_empty() => self.load_people(cx, true),
            MORE_MESSAGES if !self.message_cursor.is_empty() => self.load_messages(cx, HistoryLoad::Older),
            MORE_REPLIES if !self.reply_cursor.is_empty() => self.load_thread(cx, true),
            _ => {}
        }
        cx.relayout();
    }
}
