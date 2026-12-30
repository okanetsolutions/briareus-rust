//! Port of app/review_approvals_card.c: the human approvals a pull request's risk asks for, as a card under its review
//! outcome (the Mac's ReviewApprovalsCard): how many count of how many, the server's explanation and reasons, what set
//! the risk tier (folded), every approval on record with whether it counts, and Approve this revision and Withdraw for
//! a token that may record them, each with an optional note typed in a box laid over the page. The Code reviews tab
//! (screens::pulls) and Status (screens::status) draw it; the words and decisions are core's review_approvals. Writes
//! are never retried.
//!
//! The C card reaches its owner through an `ApprovalFormHost` of callbacks. Here the owner keeps the form inside its
//! own state and hands it, per call, what the C callbacks answered:
//! - [`ApprovalHost`]: the approvals shown now (C `approvals`) and whether another write of the owner's holds this one
//!   back (C `busy`);
//! - to [`ApprovalForm::action`], a `send` closure that runs the owner's `sending` (a read under way may predate the
//!   write and gives way) and makes the call with the owner's own completion (`cx.deliver(..)`), which hands the
//!   request to [`ApprovalForm::finish`] (C `done`).
//!
//! The owner keeps the form alive past every request it starts; dropping it (or [`ApprovalForm::clear`]) cancels the
//! write and destroys the note box. It calls [`ApprovalForm::layout_begin`] before each layout. A Status owner with
//! several cards gives each its own `action_base` ([`ApprovalForm::set_action_base`]); the note box's Ctrl+Enter and
//! Escape reach the owner screen's `action` as `action_base + APPROVAL_ACT_SEND` / `APPROVAL_ACT_CANCEL`, so they go
//! through the owner's own routing to [`ApprovalForm::action`].

use crate::doc::{ButtonSpec, ButtonStyle, Doc};
use crate::review_outcome_card::{review_fact_draw, review_line_draw, review_reasons_draw, review_tone_color};
use crate::screens::{Cx, WeakScreen};
use crate::store::{self, Request, RequestHandle, Slot};
use crate::theme::{DT_SINGLELINE, FontId, font, format_event_time, px, theme, theme_apply_control};
use briareus_core::json::Json;
use briareus_core::models::board_date_parse;
use briareus_core::review_approvals::{
    REVIEW_APPROVAL_NOTE_LIMIT, review_approval_approve_args, review_approval_can_withdraw, review_approval_detail,
    review_approval_rereads, review_approval_state, review_approval_tone, review_approval_who,
    review_approval_withdraw_args, review_approval_withdraw_consequence, review_approvals_approve_consequence,
    review_approvals_can_approve, review_approvals_find, review_approvals_line, review_approvals_shown,
    review_approvals_tone,
};
use briareus_core::review_outcome::{ReviewApproval, ReviewApprovals};
use briareus_core::strutil::{utf8_to_wide, wide_to_utf8};
use std::cell::Cell;
use std::rc::Rc;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, GetFocus, GetKeyState, IsWindowEnabled, SetFocus, VK_CONTROL, VK_ESCAPE, VK_RETURN};
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, GetWindowTextLengthW, GetWindowTextW, IsWindowVisible, SW_HIDE,
    SendMessageW, SetWindowTextW, ShowWindow, WINDOW_EX_STYLE, WINDOW_STYLE, WM_CHAR, WM_KEYDOWN, WM_NCDESTROY, WM_SETFONT,
    WS_CHILD, WS_TABSTOP, WS_VSCROLL,
};
use windows::core::{PCWSTR, w};

/// The card's actions, offset from the owner's `action_base`; Withdraw's argument is the approval's id.
pub const APPROVAL_ACT_APPROVE: i32 = 0;
pub const APPROVAL_ACT_WITHDRAW: i32 = 1;
pub const APPROVAL_ACT_SEND: i32 = 2;
pub const APPROVAL_ACT_CANCEL: i32 = 3;
pub const APPROVAL_ACT_RISK: i32 = 4;
pub const APPROVAL_ACTIONS: i32 = 5;
/// What `open` and `saving` hold for Approve; an approval's id stands for its withdrawal, 0 for nothing.
pub const APPROVAL_FORM_APPROVE: i64 = -1;

const ES_MULTILINE: u32 = 0x0004;
const ES_AUTOVSCROLL: u32 = 0x0040;
const ES_WANTRETURN: u32 = 0x1000;
const EM_SETLIMITTEXT: u32 = 0x00C5;

/// What the owner tells the card for one call (C `ApprovalFormHost`'s `approvals` and `busy`).
#[derive(Clone, Copy, Default)]
pub struct ApprovalHost<'a> {
    /// The approvals the card shows now; `None` when there are none.
    pub approvals: Option<&'a ReviewApprovals>,
    /// The dedicated read can show the requirement even when nothing is needed.
    pub show_requirement: bool,
    /// Another write of the owner's is under way, which holds this one back.
    pub busy: bool,
}

/// What a write's answer amounts to (C `ApprovalSent`): it landed (the form closes; fold the answer with
/// `ReviewOutcomeSource::FromApproval`), it failed (its error shows on the card), or a refusal said the kept outcome is
/// out of date (read it again; the error stays).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ApprovalSent {
    Landed,
    Failed,
    Stale,
}

/// One pull request's card state (C `ApprovalForm`).
#[derive(Default)]
pub struct ApprovalForm {
    pub repo: String,
    pub number: i32,
    /// The owner's first action for the card; shared with the note box's subclass, which sends from it.
    base: Rc<Cell<i32>>,
    /// The note form shown and the write under way (`APPROVAL_FORM_APPROVE`, an approval's id, or 0).
    pub open: i64,
    pub saving: i64,
    pub risk_open: bool,
    /// Why the last write failed.
    pub error: Option<String>,
    pub req: Slot,
    /// The note box (C `box`), a child of the screen's pane over `box_rc` (content coordinates) while `box_laid`;
    /// `box_for` is the form its text belongs to, and `focus_box` focuses it once shown. The note is read from it when
    /// it is sent.
    pub note_box: Option<HWND>,
    pub box_rc: RECT,
    pub box_laid: bool,
    pub focus_box: bool,
    pub box_for: i64,
}

impl Drop for ApprovalForm {
    fn drop(&mut self) {
        self.destroy_box();
    }
}

fn me() -> i64 {
    store::with_store(|s| s.device.user_id)
}
fn can_approve(a: Option<&ReviewApprovals>) -> bool {
    a.is_some_and(|a| store::can_manage() && store::supports("approve_pull") && review_approvals_can_approve(a, me()))
}
fn can_withdraw(a: Option<&ReviewApproval>) -> bool {
    a.is_some_and(|a| store::can_manage() && store::supports("withdraw_pull_approval") && review_approval_can_withdraw(a, me()))
}
/// The form is open on something it may still send: Approve while offered, or an approval its person may withdraw.
fn form_allowed(host: &ApprovalHost<'_>, which: i64) -> bool {
    if which == APPROVAL_FORM_APPROVE {
        return can_approve(host.approvals);
    }
    which != 0 && can_withdraw(host.approvals.and_then(|a| review_approvals_find(a, which)))
}

fn set_text(window: HWND, text: &str) {
    let wide = utf8_to_wide(text);
    // SAFETY: `wide` is NUL-terminated and outlives the call; the window is our own child Edit.
    let _ = unsafe { SetWindowTextW(window, PCWSTR(wide.as_ptr())) };
}

/// The text of an Edit as typed, with plain line feeds.
pub(crate) fn edit_plain_text(edit: HWND) -> String {
    // SAFETY: the buffer is as long as the text plus its terminator.
    let text = unsafe {
        let n = GetWindowTextLengthW(edit).max(0) as usize;
        let mut buf = vec![0u16; n + 1];
        let got = GetWindowTextW(edit, &mut buf).max(0) as usize;
        wide_to_utf8(&buf[..got.min(n)])
    };
    text.replace("\r\n", "\n")
}

/// When it was given, in local time; `None` when the server sent none.
fn given(a: &ReviewApproval) -> Option<String> {
    a.at.as_deref().and_then(board_date_parse).map(format_event_time)
}

impl ApprovalForm {
    /// C `approval_form_init`: a card for `repo`#`number` whose actions start at `action_base`. `risk_open` starts with
    /// what set the risk shown, as Status does for the approval it asks for. A form already in use is cleared first.
    pub fn init(&mut self, repo: &str, number: i32, action_base: i32, risk_open: bool) {
        self.clear();
        self.repo = repo.to_string();
        self.number = number;
        self.risk_open = risk_open;
        self.base.set(action_base);
    }
    /// C `approval_form_clear`: cancels the write, destroys the note box and forgets what the form holds; the form may
    /// be initialised again.
    pub fn clear(&mut self) {
        *self = ApprovalForm::default();
    }
    pub fn action_base(&self) -> i32 {
        self.base.get()
    }
    /// Moves the card's actions, as Status does when its list changes (C `form.action_base = ..`).
    pub fn set_action_base(&mut self, action_base: i32) {
        self.base.set(action_base);
    }
    /// C `approval_form_writing`.
    pub fn writing(&self) -> bool {
        self.req.is_some()
    }
    /// C `approval_form_layout_begin`.
    pub fn layout_begin(&mut self) {
        self.box_laid = false;
    }
    fn busy(&self, host: &ApprovalHost<'_>) -> bool {
        self.req.is_some() || host.busy
    }
    fn destroy_box(&mut self) {
        if let Some(b) = self.note_box.take() {
            // SAFETY: our own child Edit; a stale handle fails harmlessly.
            let _ = unsafe { DestroyWindow(b) };
        }
    }

    // MARK: Drawing

    /// "What set the risk", folded; unfolded, each reason with the tier it names.
    fn risk(&self, doc: &mut Doc, x: i32, w: i32, a: &ReviewApprovals) {
        if a.risk.is_empty() {
            return;
        }
        let t = theme();
        doc.space(px(8));
        let glyph = if self.risk_open { '\u{E70D}' } else { '\u{E76C}' };
        let toggle = doc.label(x, w, glyph, "What set the risk", FontId::Footnote, t.ink);
        if let Some(it) = doc.item_mut(toggle) {
            it.action = self.action_base() + APPROVAL_ACT_RISK;
            it.hand = true;
        }
        if !self.risk_open {
            return;
        }
        for reason in &a.risk {
            let text = match &reason.tier {
                Some(tier) => format!("{tier} \u{b7} {}", reason.message),
                None => reason.message.clone(),
            };
            doc.space(px(3));
            review_line_draw(doc, x + px(22), w - px(22), Some(&text), FontId::Footnote, t.ink);
        }
    }
    /// The note, what sending it means, and the button that sends it; the box itself is placed over `box_rc`.
    #[allow(clippy::too_many_arguments)]
    fn note_form(&mut self, doc: &mut Doc, x: i32, w: i32, prompt: &str, consequence: &str, send: &str, destructive: bool, held: bool) {
        let t = theme();
        doc.space(px(10));
        doc.text(x, w, prompt, FontId::CaptionSemibold, t.secondary, DT_SINGLELINE);
        doc.space(px(4));
        let field = doc.box_begin(x, w, 0, t.field, t.line, px(6));
        self.box_rc = RECT { left: x + px(8), top: doc.y + px(6), right: x + w - px(8), bottom: doc.y + px(58) };
        self.box_laid = true;
        doc.space(px(64));
        doc.box_end(field, 0);
        if let Some(it) = doc.item_mut(field) {
            it.hover_fill = false;
        }
        doc.space(px(6));
        review_line_draw(doc, x, w, Some(consequence), FontId::Footnote, t.secondary);
        doc.space(px(8));
        let saving = self.req.is_some() && self.saving == self.open;
        let base = self.action_base();
        let buttons = [
            ButtonSpec {
                glyph: '\0',
                text: if saving { "Saving\u{2026}".to_string() } else { send.to_string() },
                style: if destructive { ButtonStyle::Destructive } else { ButtonStyle::Prominent },
                action: base + APPROVAL_ACT_SEND,
                arg: 0,
                enabled: !held,
            },
            ButtonSpec {
                glyph: '\0',
                text: "Cancel".to_string(),
                style: ButtonStyle::Bordered,
                action: base + APPROVAL_ACT_CANCEL,
                arg: 0,
                enabled: !held,
            },
        ];
        if let Some(first) = doc.button_row(x, w, &buttons)
            && let Some(it) = doc.item_mut(first)
        {
            it.tip = Some(format!("{send} (Ctrl+Enter)"));
        }
    }
    /// One approval on record: who and whether it counts, where and for which head, when, its notes, and Withdraw.
    fn approval_line(&mut self, doc: &mut Doc, x: i32, w: i32, a: &ReviewApproval, form_open: bool, held: bool) {
        let t = theme();
        let tone = review_tone_color(review_approval_tone(a));
        let glyph = if a.counted {
            '\u{E73E}'
        } else if a.withdrawn {
            '\u{E7A7}'
        } else {
            '\u{E738}'
        };
        let heading = format!("{} \u{b7} {}", review_approval_who(a), review_approval_state(a));
        let it = doc.label(x, w, glyph, &heading, FontId::FootnoteSemibold, tone);
        if let Some(it) = doc.item_mut(it) {
            it.tip = Some(heading.clone());
        }
        let (ix, iw) = (x + px(22), w - px(22));
        let detail = review_approval_detail(a);
        let meta = match (detail.is_empty(), given(a)) {
            (false, Some(at)) => format!("{detail} \u{b7} {at}"),
            (false, None) => detail,
            (true, Some(at)) => at,
            (true, None) => String::new(),
        };
        review_line_draw(doc, ix, iw, Some(&meta), FontId::Caption, t.muted);
        review_line_draw(doc, ix, iw, a.note.as_deref(), FontId::Footnote, t.ink);
        if let Some(why) = &a.withdraw_note {
            review_line_draw(doc, ix, iw, Some(&format!("Withdrawn: {why}")), FontId::Footnote, t.secondary);
        }
        if form_open && self.open == a.id {
            self.note_form(doc, ix, iw, "Why (optional)", review_approval_withdraw_consequence(), "Withdraw approval", true, held);
            return;
        }
        if !can_withdraw(Some(a)) {
            return;
        }
        let withdraw = ButtonSpec {
            glyph: '\u{E7A7}',
            text: "Withdraw".to_string(),
            style: ButtonStyle::Bordered,
            action: self.action_base() + APPROVAL_ACT_WITHDRAW,
            arg: a.id as isize,
            enabled: !held,
        };
        doc.space(px(4));
        doc.button_row(ix, iw, &[withdraw]);
    }
    /// C `approval_form_layout`: the card, boxed across `w`, with space under it; nothing when the host's approvals are
    /// not shown (`review_approvals_shown`).
    pub fn layout(&mut self, doc: &mut Doc, x: i32, w: i32, host: &ApprovalHost<'_>) {
        let Some(a) = host.approvals.filter(|a| host.show_requirement || review_approvals_shown(a)) else { return };
        let t = theme();
        let form_open = form_allowed(host, self.open);
        let held = self.busy(host);
        let pad = px(12);
        let bx = doc.box_begin(x, w, pad, t.canvas, t.line, px(8));
        let (ix, iw) = (x + pad, w - 2 * pad);
        review_fact_draw(doc, ix, iw, "Approvals", &review_approvals_line(a), review_approvals_tone(a));
        if let Some(explanation) = &a.explanation {
            doc.space(px(6));
            review_line_draw(doc, ix, iw, Some(explanation), FontId::Footnote, t.secondary);
        }
        review_reasons_draw(doc, ix, iw, &a.reasons, px(4));
        self.risk(doc, ix, iw, a);
        if form_open && self.open == APPROVAL_FORM_APPROVE {
            let consequence = review_approvals_approve_consequence(a);
            self.note_form(doc, ix, iw, "Note (optional)", &consequence, "Approve this revision", false, held);
        } else if can_approve(Some(a)) {
            let approve = ButtonSpec {
                glyph: '\u{E8FB}',
                text: "Approve".to_string(),
                style: ButtonStyle::Bordered,
                action: self.action_base() + APPROVAL_ACT_APPROVE,
                arg: 0,
                enabled: !held,
            };
            doc.space(px(10));
            doc.button_row(ix, iw, &[approve]);
        }
        if !a.items.is_empty() {
            doc.space(px(10));
            doc.rule(ix, iw);
        }
        for item in &a.items {
            doc.space(px(8));
            self.approval_line(doc, ix, iw, item, form_open, held);
        }
        if let Some(error) = &self.error {
            doc.space(px(8));
            doc.notice(ix, iw, error);
        }
        doc.box_end(bx, pad);
        if let Some(it) = doc.item_mut(bx) {
            it.hover_fill = false;
        }
        doc.space(px(14));
    }

    // MARK: Writing

    fn close_form(&mut self, cx: &Cx) {
        // SAFETY: reads the focused window of this thread.
        let focused = self.note_box.is_some_and(|b| unsafe { GetFocus() } == b);
        // The box starts empty for whichever form opens next, so what it shows is what is sent.
        self.open = 0;
        self.box_for = 0;
        if let Some(b) = self.note_box {
            set_text(b, "");
        }
        if focused && let Some(pane) = cx.hwnd() {
            // SAFETY: focuses the pane's own window.
            let _ = unsafe { SetFocus(Some(pane)) };
        }
    }
    fn open_form(&mut self, cx: &Cx, which: i64, host: &ApprovalHost<'_>) {
        if self.busy(host) || !form_allowed(host, which) {
            return;
        }
        if self.open != which {
            self.close_form(cx);
        }
        self.open = which;
        self.focus_box = true;
        self.error = None;
    }
    /// The note as typed in the box, plain line feeds.
    fn note_text(&self) -> String {
        self.note_box.map(edit_plain_text).unwrap_or_default()
    }
    fn send_write(&mut self, host: &ApprovalHost<'_>, send: impl FnOnce(&'static str, Json) -> RequestHandle) {
        if self.busy(host) || !form_allowed(host, self.open) {
            return;
        }
        let Some(a) = host.approvals else { return };
        let note = self.note_text();
        let approve = self.open == APPROVAL_FORM_APPROVE;
        let args = if approve {
            review_approval_approve_args(&self.repo, self.number, a.head_sha.as_deref().unwrap_or(""), Some(&note))
        } else {
            review_approval_withdraw_args(&self.repo, self.number, self.open, Some(&note))
        };
        self.saving = self.open;
        self.error = None;
        self.req = Some(send(if approve { "approve_pull" } else { "withdraw_pull_approval" }, args));
    }
    /// C `approval_form_action`: handles one of the card's actions; false for any other. `send` is called only when a
    /// write goes: it runs the owner's `sending`, then makes the call with the owner's completion.
    pub fn action(
        &mut self,
        cx: &Cx,
        action: i32,
        arg: isize,
        host: ApprovalHost<'_>,
        send: impl FnOnce(&'static str, Json) -> RequestHandle,
    ) -> bool {
        let which = action - self.action_base();
        if !(0..APPROVAL_ACTIONS).contains(&which) {
            return false;
        }
        match which {
            APPROVAL_ACT_APPROVE => self.open_form(cx, APPROVAL_FORM_APPROVE, &host),
            APPROVAL_ACT_WITHDRAW => {
                if arg > 0 {
                    self.open_form(cx, arg as i64, &host);
                }
            }
            APPROVAL_ACT_SEND => self.send_write(&host, send),
            APPROVAL_ACT_CANCEL => {
                if !self.busy(&host) && self.open != 0 {
                    self.close_form(cx);
                    self.error = None;
                    if let Some(pane) = cx.hwnd() {
                        // SAFETY: focuses the pane's own window.
                        let _ = unsafe { SetFocus(Some(pane)) };
                    }
                }
            }
            _ => self.risk_open = !self.risk_open,
        }
        cx.relayout();
        true
    }
    /// C `approval_form_finish`: the owner's completion hands its request here first.
    pub fn finish(&mut self, cx: &Cx, req: &Request) -> ApprovalSent {
        let sent = self.saving;
        self.saving = 0;
        self.req = None;
        if req.ok {
            if self.open == sent {
                self.close_form(cx);
            }
            self.error = None;
            cx.relayout();
            return ApprovalSent::Landed;
        }
        store::request_write_error_into(&mut self.error, req);
        cx.relayout();
        if review_approval_rereads(req.error.as_ref().and_then(|e| e.code.as_deref())) {
            ApprovalSent::Stale
        } else {
            ApprovalSent::Failed
        }
    }

    // MARK: The note box

    fn hide_box(&self) {
        if let Some(b) = self.note_box {
            // SAFETY: our own child Edit.
            unsafe {
                let _ = EnableWindow(b, false);
                let _ = ShowWindow(b, SW_HIDE);
            }
        }
    }
    fn create_box(&mut self, cx: &Cx, pane: HWND) {
        let data = Box::into_raw(Box::new(BoxData { screen: cx.screen().downgrade(), base: self.base.clone() })) as usize;
        // SAFETY: a child Edit of the pane, destroyed with the form; its subclass frees its data on WM_NCDESTROY.
        let created = unsafe {
            let module = GetModuleHandleW(None).ok().map(Into::into);
            let style = WS_CHILD | WS_TABSTOP | WS_VSCROLL | WINDOW_STYLE(ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN);
            CreateWindowExW(WINDOW_EX_STYLE(0), w!("EDIT"), w!(""), style, 0, 0, 10, 10, Some(pane), None, module, None).ok()
        };
        let Some(edit) = created else {
            // SAFETY: the box was never handed to a subclass.
            drop(unsafe { Box::from_raw(data as *mut BoxData) });
            return;
        };
        // SAFETY: as above; the data is taken back if the subclass could not be set.
        unsafe {
            if !SetWindowSubclass(edit, Some(box_proc), 0, data).as_bool() {
                drop(Box::from_raw(data as *mut BoxData));
            }
            SendMessageW(edit, EM_SETLIMITTEXT, Some(WPARAM(REVIEW_APPROVAL_NOTE_LIMIT)), Some(LPARAM(0)));
        }
        theme_apply_control(edit);
        self.note_box = Some(edit);
        self.box_for = 0;
    }
    /// C `approval_form_place`: shows the note box where the card laid it, clipped to the view under a pinned header,
    /// or hides it.
    pub fn place(&mut self, cx: &Cx, content: Option<&RECT>, scroll_y: i32, shown: bool) {
        let pane = cx.pane();
        let (Some(content), Some(pane)) = (content, pane) else {
            self.hide_box();
            return;
        };
        if !shown || self.open == 0 || !self.box_laid {
            self.hide_box();
            return;
        }
        if self.note_box.is_none() {
            self.create_box(cx, pane.hwnd());
        }
        let Some(b) = self.note_box else { return };
        // SAFETY: our own child Edit.
        unsafe {
            SendMessageW(b, WM_SETFONT, Some(WPARAM(font(FontId::Footnote).0 as usize)), Some(LPARAM(1)));
        }
        // Another form starts empty; the same one keeps what was typed across layouts.
        if self.box_for != self.open {
            self.box_for = self.open;
            set_text(b, "");
        }
        // SAFETY: as above.
        let _ = unsafe { EnableWindow(b, self.req.is_none()) };
        if !pane.place_clipped(b, &self.box_rc, content, scroll_y) {
            return;
        }
        if self.focus_box {
            self.focus_box = false;
            // SAFETY: as above.
            let _ = unsafe { SetFocus(Some(b)) };
        }
    }
}

/// What the note box's subclass holds: the owner screen, and the card's first action as it is now.
struct BoxData {
    screen: WeakScreen,
    base: Rc<Cell<i32>>,
}

fn send_to_owner(hwnd: HWND, data: &BoxData, which: i32) {
    // A PR can move its live note edit to a different pane.
    let parent = unsafe { windows::Win32::UI::WindowsAndMessaging::GetParent(hwnd) }.ok();
    let screen = parent.and_then(crate::pane::Pane::from_hwnd).and_then(|pane| pane.top()).or_else(|| data.screen.upgrade());
    let Some(screen) = screen else { return };
    let action = data.base.get() + which;
    screen.call(move |s, cx| s.action(cx, action, 0, POINT::default()));
}

/// Ctrl+Enter sends and Escape cancels from inside the box; Enter starts a new line.
unsafe extern "system" fn box_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM, id: usize, data: usize) -> LRESULT {
    // SAFETY: `data` is the `Box<BoxData>` `create_box` gave this subclass; it lives until WM_NCDESTROY.
    unsafe {
        let ctrl = (GetKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0;
        if msg == WM_KEYDOWN && wp.0 == VK_RETURN.0 as usize && ctrl && IsWindowVisible(hwnd).as_bool() && IsWindowEnabled(hwnd).as_bool() {
            send_to_owner(hwnd, &*(data as *const BoxData), APPROVAL_ACT_SEND);
            return LRESULT(0);
        }
        if msg == WM_KEYDOWN && wp.0 == VK_ESCAPE.0 as usize {
            send_to_owner(hwnd, &*(data as *const BoxData), APPROVAL_ACT_CANCEL);
            return LRESULT(0);
        }
        // Ctrl+Enter arrives as a line feed.
        if msg == WM_CHAR && (wp.0 == '\n' as usize || wp.0 == VK_ESCAPE.0 as usize) {
            return LRESULT(0);
        }
        if msg == WM_NCDESTROY {
            let _ = RemoveWindowSubclass(hwnd, Some(box_proc), id);
            drop(Box::from_raw(data as *mut BoxData));
        }
        DefSubclassProc(hwnd, msg, wp, lp)
    }
}
