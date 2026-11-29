//! Port of app/screen_mail_inbox_internal.h: the inbox's state, actions and painter payloads, shared by its parts.
//! Global synced inbox; private content never enters DiskCache.

use crate::store::{RequestHandle, Slot};
use briareus_core::api::ApiClient;
use briareus_core::mail::{MailAccounts, MailFilter, MailMessage, MailMessages};
use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use windows::Win32::Foundation::RECT;

pub(crate) const ACT_ACCOUNT: i32 = 1900;
pub(crate) const ACT_Q: i32 = 1901;
pub(crate) const ACT_LABEL: i32 = 1902;
pub(crate) const ACT_THREAD: i32 = 1903;
pub(crate) const ACT_UNREAD: i32 = 1904;
pub(crate) const ACT_INBOX: i32 = 1905;
pub(crate) const ACT_STARRED: i32 = 1906;
pub(crate) const ACT_RESET: i32 = 1907;
pub(crate) const ACT_MORE: i32 = 1908;
pub(crate) const ACT_SELECT: i32 = 1909;
pub(crate) const ACT_CLOSE: i32 = 1910;
pub(crate) const ACT_PROVIDER: i32 = 1911;
pub(crate) const ACT_RETRY_LIST: i32 = 1912;
pub(crate) const ACT_RETRY_BODY: i32 = 1913;
pub(crate) const ACT_RETRY_ACCOUNTS: i32 = 1914;
pub(crate) const ACT_MENU: i32 = 1915;
pub(crate) const ACT_KIND: i32 = 1916;
pub(crate) const ACT_GROUP: i32 = 1917;
pub(crate) const ACT_SYNC: i32 = 1918;
pub(crate) const ACT_DELETE_PROVIDER: i32 = 1919;
pub(crate) const ACT_DELETE: i32 = 1920;
pub(crate) const ACT_REPLY: i32 = 1921;
pub(crate) const ACT_REPLY_SEND: i32 = 1922;
pub(crate) const ACT_REPLY_CANCEL: i32 = 1923;
pub(crate) const ACT_REPLY_RECONCILE: i32 = 1924;

pub(crate) const TIMER_INBOX: usize = 1910;

pub(crate) const MENU_NONE: i32 = 0;
pub(crate) const MENU_MAILBOX: i32 = 1;
pub(crate) const MENU_FOLDER: i32 = 2;
pub(crate) const MENU_GROUP: i32 = 3;

pub(crate) const KIND_PEOPLE: i32 = 0;
pub(crate) const KIND_NOTES: i32 = 1;
pub(crate) const KIND_ALL: i32 = 2;

pub(crate) const GROUP_THREADS: i32 = 0;
pub(crate) const GROUP_EACH: i32 = 1;

/// A reply send in flight (C `s->reply` with its `ReplyCompletion`): the draft it belongs to and the client it went
/// out on. The C finalizer saw `r->cancelled`; here dropping or cancelling the request sets `cancelled`, which the
/// finalizer reads.
pub(crate) struct ReplyRequest {
    pub handle: RequestHandle,
    pub key: String,
    pub client: Option<Arc<ApiClient>>,
    pub cancelled: Rc<Cell<bool>>,
}

impl Drop for ReplyRequest {
    fn drop(&mut self) {
        if self.handle.pending() {
            self.cancelled.set(true);
        }
    }
}

/// The inbox (C `Inbox`). Fields keep the C's names; C's -1 "none" stays -1 for the layout bookkeeping.
pub(crate) struct Inbox {
    /// Retained identity of the loaded mailbox data.
    pub mail_client: Option<Arc<ApiClient>>,
    pub accounts: MailAccounts,
    pub messages: MailMessages,
    /// The selected message's full body; `None` where the C's `body.id` was NULL.
    pub body: Option<MailMessage>,
    pub filter: MailFilter,
    pub account_read: Slot,
    pub list_read: Slot,
    pub body_read: Slot,
    pub deletion: Slot,
    pub reply: Option<ReplyRequest>,
    pub selected_id: Option<String>,
    pub account_error: Option<String>,
    pub list_error: Option<String>,
    pub body_error: Option<String>,
    pub notice: Option<String>,
    pub limit_note: Option<String>,
    pub selected_account: i32,
    pub generation: i32,
    pub kind: i32,
    pub group: i32,
    pub menu: i32,
    pub focus_message: i32,
    pub focus_y: i32,
    pub open_y: i32,
    pub chrome_bottom: i32,
    pub scroll_seen: i32,
    pub reader_y: i32,
    pub reader_block_y: i32,
    pub reader_blocks: i32,
    /// The opened block's last layout, so a later page can add only the height inserted above it. `page_follow` is 1
    /// to scroll to the block after a wide/stacked swap, and 2 to add `page_delta`, consumed by the next `scrolled`.
    pub block_offset: i32,
    pub block_page: i32,
    pub page_follow: i32,
    pub page_delta: i32,
    pub reader_body_y: i32,
    pub reader_body_bottom: i32,
    pub shown: bool,
    pub accounts_loaded: bool,
    pub loaded: bool,
    pub modal: bool,
    pub reveal_focus: bool,
    pub reveal_open: bool,
    pub reveal_block: bool,
    pub reader_block_first: bool,
    pub in_scroll: bool,
    pub stacked: bool,
    pub block_held: bool,
    pub block_stacked: bool,
}

impl Inbox {
    /// C `mail_screen_new`'s initial state.
    pub fn new() -> Inbox {
        Inbox {
            mail_client: None,
            accounts: MailAccounts::default(),
            messages: MailMessages::default(),
            body: None,
            filter: MailFilter::new(),
            account_read: None,
            list_read: None,
            body_read: None,
            deletion: None,
            reply: None,
            selected_id: None,
            account_error: None,
            list_error: None,
            body_error: None,
            notice: None,
            limit_note: None,
            selected_account: 0,
            generation: 0,
            kind: KIND_PEOPLE,
            group: GROUP_THREADS,
            menu: MENU_NONE,
            focus_message: -1,
            focus_y: -1,
            open_y: -1,
            chrome_bottom: 0,
            scroll_seen: 0,
            reader_y: -1,
            reader_block_y: 0,
            reader_blocks: 0,
            block_offset: 0,
            block_page: 0,
            page_follow: 0,
            page_delta: 0,
            reader_body_y: 0,
            reader_body_bottom: 0,
            shown: false,
            accounts_loaded: false,
            loaded: false,
            modal: false,
            reveal_focus: false,
            reveal_open: false,
            reveal_block: false,
            reader_block_first: false,
            in_scroll: false,
            stacked: false,
            block_held: false,
            block_stacked: false,
        }
    }
    /// The loaded body's account, 0 without one (C `s->body.account_id` of a zeroed body).
    pub fn body_account(&self) -> i32 {
        self.body.as_ref().map_or(0, |b| b.account_id)
    }
}

/// Where the reader's mailbox, folder and grouping menus open (C `Anchors`).
#[derive(Clone, Copy, Default)]
pub(crate) struct Anchors {
    pub mailbox: RECT,
    pub folder: RECT,
    pub group: RECT,
}

/// The search field's payload (C `SearchData`).
pub(crate) struct SearchData {
    pub shown: String,
    pub placeholder: bool,
}

/// The mailbox button's payload (C `MailBtn`).
pub(crate) struct MailBtn {
    pub shown: String,
    pub unread: i32,
    pub on: bool,
}

/// A filter chip's payload (C `ChipData`).
pub(crate) struct ChipData {
    pub shown: String,
    pub on: bool,
    pub accent: bool,
    pub caret: bool,
}

/// A reader block's avatar (C `Avatar`).
pub(crate) struct Avatar {
    pub initials: String,
    pub mine: bool,
}

/// A menu row's check (C `MenuRow`, private to the widgets in the C; tests read it back).
pub(crate) struct MenuRow {
    pub on: bool,
}
