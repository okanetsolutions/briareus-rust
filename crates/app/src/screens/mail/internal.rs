//! Port of app/screen_mail_internal.h: the global mailbox settings screen's state. The read-only inbox has its own
//! screen.

use crate::screens::Cx;
use crate::store::Slot;
use briareus_core::mail::{MailAccounts, MailSignIn};
use std::cell::Cell;
use std::rc::Rc;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::UI::WindowsAndMessaging::{KillTimer, SetTimer};

pub const ACT_CONNECT: i32 = 1800;
pub const ACT_REAUTH: i32 = 1801;
pub const ACT_ENABLED: i32 = 1802;
pub const ACT_DAYS: i32 = 1803;
pub const ACT_DELETE: i32 = 1804;
pub const ACT_SYNC: i32 = 1805;
pub const ACT_FINISH: i32 = 1806;
pub const ACT_CANCEL: i32 = 1807;
pub const ACT_BROWSER_DONE: i32 = 1808;
pub const ACT_SAVE: i32 = 1809;
pub const ACT_FOCUS: i32 = 1810;
pub const ACT_MANAGE: i32 = 1811;

pub const TIMER_MAIL: usize = 1810;
pub const ID_MAIL_LABEL: i32 = 2500;

/// C `MailScreen`.
#[derive(Default)]
pub struct MailScreen {
    pub accounts: MailAccounts,
    /// C `sign_in.state` set: a sign-in is being waited for.
    pub sign_in: Option<MailSignIn>,
    pub read: Slot,
    pub write: Slot,
    pub error: Option<String>,
    pub notice: Option<String>,
    pub starting_provider: Option<String>,
    pub starting_id: i32,
    pub failures: i32,
    pub focus: i32,
    pub shown: bool,
    pub loaded: bool,
    pub blocked: bool,
    pub modal: bool,
    pub read_error: bool,
    pub next_read: u64,
    pub retry_until: u64,
    /// The label is a field on the page, as a project's Label is, saved with Save. Not a dialog.
    pub label_edit: Option<HWND>,
    pub label_rect: RECT,
    pub label_laid: bool,
    pub label_clipped: bool,
    /// Shared with the label box's painter, which reads it at paint time.
    pub label_focused: Rc<Cell<bool>>,
    pub dirty: bool,
    pub filling: bool,
    pub label_write: bool,
}

/// GetTickCount64.
pub fn tick() -> u64 {
    // SAFETY: a plain query.
    unsafe { GetTickCount64() }
}

pub fn set_timer(cx: &Cx, delay: i32) {
    if let Some(hwnd) = cx.hwnd() {
        // SAFETY: a timer on the pane's own window, killed in destroy.
        unsafe {
            SetTimer(Some(hwnd), TIMER_MAIL, delay.max(0) as u32, None);
        }
    }
}

pub fn kill_timer(cx: &Cx) {
    if let Some(hwnd) = cx.hwnd() {
        // SAFETY: the pane's own window; a timer that is not set just fails.
        unsafe {
            let _ = KillTimer(Some(hwnd), TIMER_MAIL);
        }
    }
}

impl MailScreen {
    /// C `screen_mail_set_error`.
    pub fn set_error(&mut self, text: Option<&str>, from_read: bool) {
        self.error = text.map(str::to_string);
        self.read_error = from_read;
    }

    /// C `screen_mail_can_write`.
    pub fn can_write(&self, op: &str) -> bool {
        self.shown
            && !self.blocked
            && !crate::store::is_pending(&self.write)
            && self.sign_in.is_none()
            && !crate::store::is_pending(&self.read)
            && tick() >= self.retry_until
            && crate::store::supports(op)
    }

    /// C `screen_mail_syncing`.
    pub fn syncing(&self) -> bool {
        self.accounts.accounts.iter().any(|a| a.syncing)
    }

    /// C `screen_mail_stop_waiting`.
    pub fn stop_waiting(&mut self) {
        self.sign_in = None;
    }

    /// C `screen_mail_saved_label`.
    pub fn saved_label(&self) -> &str {
        self.accounts.find(self.focus).and_then(|a| a.label.as_deref()).unwrap_or("")
    }
}

/// C `screen_mail_repaint`.
pub fn repaint(cx: &Cx) {
    cx.relayout();
    cx.header_changed();
}
