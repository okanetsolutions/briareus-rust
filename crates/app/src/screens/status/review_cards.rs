//! TODO(wave3): review_outcome_card, review_approvals_card. A private stand-in for app/review_outcome_card.c and
//! app/review_approvals_card.c, which belong to the pulls port: the review outcome card and the approvals card under
//! it, as Status draws them. Replace with the pulls family's modules once they land; the API follows the C headers,
//! with the host callbacks turned into arguments and a returned write the owner submits.

use crate::doc::{BadgeSpec, ButtonSpec, ButtonStyle, Doc};
use crate::screens::{Cx, Screen};
use crate::store::{self, Request, Slot};
use crate::theme::{Color, DT_SINGLELINE, DT_WORDBREAK, FontId, font, format_event_time, px, theme, theme_apply_control};
use briareus_core::json::Json;
use briareus_core::models::board_date_parse;
use briareus_core::review_approvals::*;
use briareus_core::review_outcome::*;
use briareus_core::strutil::wide_to_utf8;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, GetFocus, GetKeyState, IsWindowEnabled, SetFocus, VK_CONTROL, VK_ESCAPE, VK_RETURN};
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, GetWindowTextLengthW, GetWindowTextW, IsWindowVisible, SW_HIDE,
    SendMessageW, SetWindowTextW, ShowWindow, WINDOW_EX_STYLE, WINDOW_STYLE, WM_CHAR, WM_KEYDOWN, WM_NCDESTROY, WM_SETFONT,
    WS_CHILD, WS_TABSTOP, WS_VSCROLL,
};
use windows::core::w;

// MARK: - review_outcome_card

pub(crate) fn review_tone_color(tone: ReviewTone) -> Color {
    let t = theme();
    match tone {
        ReviewTone::Running => t.accent,
        ReviewTone::Ok => t.ok,
        ReviewTone::Warn => t.warn,
        ReviewTone::Danger => t.danger,
        ReviewTone::Muted => t.secondary,
    }
}

fn outcome_glyph(kind: ReviewOutcomeKind) -> char {
    match kind {
        ReviewOutcomeKind::Passed => '\u{E73E}',
        ReviewOutcomeKind::ChangesRequired => '\u{E711}',
        ReviewOutcomeKind::Incomplete => '\u{E7BA}',
        ReviewOutcomeKind::Pending => '\u{E823}',
    }
}

/// The reasons that hold it back first, each in its tone, then the notes in grey; `gap` above them when there are any.
pub(crate) fn review_reasons_draw(doc: &mut Doc, x: i32, w: i32, reasons: &[ReviewReason], gap: i32) {
    if reasons.is_empty() {
        return;
    }
    let listed = review_reasons_listed(reasons);
    doc.space(gap);
    for (i, r) in listed.iter().enumerate() {
        let color = if review_reason_is_note(r) { theme().secondary } else { review_tone_color(review_reason_tone(r)) };
        doc.text(x, w, &r.message, FontId::Footnote, color, DT_WORDBREAK);
        if i + 1 < listed.len() {
            doc.space(px(4));
        }
    }
}

/// Wrapped text, or nothing for `None` or an empty string.
pub(crate) fn review_line_draw(doc: &mut Doc, x: i32, w: i32, text: Option<&str>, f: FontId, color: Color) {
    if let Some(text) = text.filter(|t| !t.is_empty()) {
        doc.text(x, w, text, f, color, DT_WORDBREAK);
    }
}

/// A titled fact, "Security  Passed Â· required", on a line of its own.
pub(crate) fn review_fact_draw(doc: &mut Doc, x: i32, w: i32, title: &str, value: &str, tone: ReviewTone) {
    let top = doc.y;
    let tw = crate::canvas::text_width(title, FontId::FootnoteSemibold) + px(8);
    let t = RECT { left: x, top, right: x + tw, bottom: top + crate::canvas::font_height(FontId::FootnoteSemibold) };
    doc.text_at(&t, title, FontId::FootnoteSemibold, theme().ink, DT_SINGLELINE);
    doc.y = top;
    doc.text(x + tw, w - tw, value, FontId::Footnote, review_tone_color(tone), DT_WORDBREAK);
    if doc.y < t.bottom {
        doc.y = t.bottom;
    }
}

fn outcome_heading(doc: &mut Doc, x: i32, w: i32, o: &ReviewOutcome) {
    let mut top = doc.y;
    let tw = crate::canvas::text_width("Review outcome", FontId::FootnoteSemibold) + px(10);
    let badge = BadgeSpec {
        glyph: outcome_glyph(o.outcome),
        text: review_outcome_title(o.outcome).to_string(),
        color: review_tone_color(review_outcome_tone(o.outcome)),
        chip: false,
    };
    let bw = doc.badges_width(std::slice::from_ref(&badge));
    let h = crate::canvas::font_height(FontId::FootnoteSemibold);
    let t = RECT { left: x, top, right: x + tw, bottom: top + h };
    doc.text_at(&t, "Review outcome", FontId::FootnoteSemibold, theme().ink, DT_SINGLELINE);
    doc.y = top;
    let i = doc.badges(x + tw, bw, std::slice::from_ref(&badge), theme().canvas);
    if let Some(it) = doc.item_mut(i) {
        let text = format!("Review outcome: {}", badge.text);
        it.tip = Some(text.clone());
        it.text = Some(text);
        it.cell = true;
    }
    let mut bottom = doc.y.max(t.bottom);
    if o.rounds.present {
        let line = review_rounds_line(&o.rounds);
        let lw = crate::canvas::text_width(&line, FontId::Caption) + px(2);
        let mut lx = x + w - lw;
        if lx < x + tw + bw + px(10) {
            lx = x;
            top = bottom + px(4);
        }
        let r = RECT { left: lx, top, right: lx + lw, bottom: top + crate::canvas::font_height(FontId::Caption) };
        doc.text_at(&r, &line, FontId::Caption, review_tone_color(review_rounds_tone(&o.rounds)), DT_SINGLELINE);
        bottom = bottom.max(r.bottom);
    }
    doc.y = bottom;
}

/// The card, boxed across `w`, with space under it: the outcome and the rounds used, whether it is ready, stale or still
/// to reach GitHub, why, and with `security` the security pass in a line with its reasons.
pub(crate) fn review_outcome_card(doc: &mut Doc, x: i32, w: i32, o: &ReviewOutcome, security: bool) {
    let t = theme();
    let pad = px(12);
    let bx = doc.box_begin(x, w, pad, t.canvas, t.line, px(8));
    let (ix, iw) = (x + pad, w - 2 * pad);
    outcome_heading(doc, ix, iw, o);
    let status = review_outcome_status_note(o);
    let notes = [review_outcome_ready_note(o).map(str::to_string), review_outcome_stale_note(o).map(str::to_string), status];
    for note in notes.iter().flatten() {
        doc.space(px(6));
        doc.text(ix, iw, note, FontId::Footnote, t.secondary, DT_WORDBREAK);
    }
    review_reasons_draw(doc, ix, iw, &o.reasons, px(8));
    if security && review_security_shown(&o.security) {
        doc.space(px(8));
        review_fact_draw(doc, ix, iw, "Security", &review_security_line(&o.security), review_security_tone(&o.security));
        review_reasons_draw(doc, ix, iw, &o.security.reasons, px(2));
    }
    doc.box_end(bx, pad);
    if let Some(it) = doc.item_mut(bx) {
        it.hover_fill = false;
    }
    doc.space(px(14));
}

// MARK: - review_approvals_card

// The card's actions, offset from the owner's `action_base`; Withdraw's argument is the approval's id.
pub(crate) const APPROVAL_ACT_APPROVE: i32 = 0;
pub(crate) const APPROVAL_ACT_WITHDRAW: i32 = 1;
pub(crate) const APPROVAL_ACT_SEND: i32 = 2;
pub(crate) const APPROVAL_ACT_CANCEL: i32 = 3;
pub(crate) const APPROVAL_ACT_RISK: i32 = 4;
pub(crate) const APPROVAL_ACTIONS: i32 = 5;
/// What `open` and `saving` hold for Approve; an approval's id stands for its withdrawal, 0 for nothing.
pub(crate) const APPROVAL_FORM_APPROVE: i64 = -1;

const ES_MULTILINE: u32 = 0x0004;
const ES_AUTOVSCROLL: u32 = 0x0040;
const ES_WANTRETURN: u32 = 0x1000;
const EM_SETLIMITTEXT: u32 = 0x00C5;

/// What the write's answer amounts to (C `ApprovalSent`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ApprovalSent {
    /// It landed: the form closes; fold the answer with `ReviewOutcomeSource::FromApproval`.
    Landed,
    /// It failed: its error shows on the card.
    Failed,
    /// A refusal said the kept outcome is out of date: read it again; the error stays.
    Stale,
}

/// What `ApprovalForm::action` asks of its owner.
pub(crate) enum FormAction {
    /// Not one of the card's actions.
    NotMine,
    Handled,
    /// The write to send now (C: the host's `sending`, then `store_call` with its `done`): the owner cancels what may
    /// predate it, submits it, and keeps the handle in `form.req`.
    Send { operation: &'static str, args: Json },
}

/// The owner's handler for the note box's keys: `(screen, cx, box, which)` with `which` an `APPROVAL_ACT_*`.
pub(crate) type BoxKeys = fn(&mut dyn Screen, &Cx, HWND, i32);

struct BoxData {
    screen: crate::screens::WeakScreen,
    keys: BoxKeys,
}

/// One pull request's card state (C `ApprovalForm`).
pub struct ApprovalForm {
    pub repo: String,
    pub number: i32,
    pub action_base: i32,
    /// The note form shown and the write under way.
    pub open: i64,
    pub saving: i64,
    pub risk_open: bool,
    /// Why the last write failed.
    pub error: Option<String>,
    pub req: Slot,
    /// The note box, a child of the screen's pane over `box_rc` (content coordinates) while `box_laid`; `box_for` is
    /// the form its text belongs to, and `focus_box` focuses it once shown.
    pub note_box: Option<HWND>,
    pub box_rc: RECT,
    pub box_laid: bool,
    pub focus_box: bool,
    pub box_for: i64,
    keys: BoxKeys,
}

impl Drop for ApprovalForm {
    /// C `approval_form_clear`: the write is cancelled (its handle drops) and the note box destroyed.
    fn drop(&mut self) {
        if let Some(b) = self.note_box.take() {
            // SAFETY: our own child Edit; its subclass frees its data on WM_NCDESTROY.
            let _ = unsafe { DestroyWindow(b) };
        }
    }
}

fn me() -> i64 {
    store::with_store(|s| s.device.user_id)
}
fn can_approve(a: Option<&ReviewApprovals>) -> bool {
    a.is_some_and(|a| store::supports("approve_pull") && review_approvals_can_approve(a, me()))
}
fn can_withdraw(a: Option<&ReviewApproval>) -> bool {
    a.is_some_and(|a| store::supports("withdraw_pull_approval") && review_approval_can_withdraw(a, me()))
}

/// Ctrl+Enter sends and Escape cancels from inside the box; Enter starts a new line.
unsafe extern "system" fn box_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM, id: usize, data: usize) -> LRESULT {
    // SAFETY: `data` is the `Box<BoxData>` `place` gave this subclass; it lives until WM_NCDESTROY.
    unsafe {
        let data_ref = &*(data as *const BoxData);
        let ctrl = GetKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000 != 0;
        let which = if msg == WM_KEYDOWN && wp.0 == VK_RETURN.0 as usize && ctrl && IsWindowVisible(hwnd).as_bool() && IsWindowEnabled(hwnd).as_bool() {
            Some(APPROVAL_ACT_SEND)
        } else if msg == WM_KEYDOWN && wp.0 == VK_ESCAPE.0 as usize {
            Some(APPROVAL_ACT_CANCEL)
        } else {
            None
        };
        if let Some(which) = which {
            if let Some(screen) = data_ref.screen.upgrade() {
                let keys = data_ref.keys;
                screen.call(move |s, cx| keys(s, cx, hwnd, which));
            }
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

impl ApprovalForm {
    /// C `approval_form_init`; `risk_open` starts with what set the risk shown. `keys` routes the note box's keys.
    pub(crate) fn new(repo: &str, number: i32, action_base: i32, risk_open: bool, keys: BoxKeys) -> ApprovalForm {
        ApprovalForm {
            repo: repo.to_string(),
            number,
            action_base,
            open: 0,
            saving: 0,
            risk_open,
            error: None,
            req: None,
            note_box: None,
            box_rc: RECT::default(),
            box_laid: false,
            focus_box: false,
            box_for: 0,
            keys,
        }
    }
    pub(crate) fn writing(&self) -> bool {
        store::is_pending(&self.req)
    }
    pub(crate) fn layout_begin(&mut self) {
        self.box_laid = false;
    }
    fn busy(&self) -> bool {
        self.writing()
    }
    /// The form is open on something it may still send: Approve while offered, or an approval its person may withdraw.
    fn allowed(&self, shown: Option<&ReviewApprovals>, which: i64) -> bool {
        if which == APPROVAL_FORM_APPROVE {
            return can_approve(shown);
        }
        which != 0 && can_withdraw(shown.and_then(|a| review_approvals_find(a, which)))
    }

    // MARK: Drawing

    /// "What set the risk", folded; unfolded, each reason with the tier it names.
    fn risk(&self, doc: &mut Doc, x: i32, w: i32, a: &ReviewApprovals) {
        if a.risk.is_empty() {
            return;
        }
        doc.space(px(8));
        let glyph = if self.risk_open { '\u{E70D}' } else { '\u{E76C}' };
        let i = doc.label(x, w, glyph, "What set the risk", FontId::Footnote, theme().ink);
        if let Some(it) = doc.item_mut(i) {
            it.action = self.action_base + APPROVAL_ACT_RISK;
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
            review_line_draw(doc, x + px(22), w - px(22), Some(&text), FontId::Footnote, theme().ink);
        }
    }

    /// The note, what sending it means, and the button that sends it; the box itself is placed over `box_rc`.
    #[allow(clippy::too_many_arguments)]
    fn note_form(&mut self, doc: &mut Doc, x: i32, w: i32, prompt: &str, consequence: &str, send: &str, destructive: bool) {
        let t = theme();
        let held = self.busy();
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
        let saving = self.writing() && self.saving == self.open;
        let buttons = [
            ButtonSpec {
                glyph: '\0',
                text: if saving { "Saving\u{2026}".to_string() } else { send.to_string() },
                style: if destructive { ButtonStyle::Destructive } else { ButtonStyle::Prominent },
                action: self.action_base + APPROVAL_ACT_SEND,
                arg: 0,
                enabled: !held,
            },
            ButtonSpec {
                glyph: '\0',
                text: "Cancel".to_string(),
                style: ButtonStyle::Bordered,
                action: self.action_base + APPROVAL_ACT_CANCEL,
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
    fn approval_line(&mut self, doc: &mut Doc, x: i32, w: i32, a: &ReviewApproval, form_open: bool) {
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
        let i = doc.label(x, w, glyph, &heading, FontId::FootnoteSemibold, tone);
        if let Some(it) = doc.item_mut(i) {
            it.tip = Some(heading.clone());
        }
        let (ix, iw) = (x + px(22), w - px(22));
        let detail = review_approval_detail(a);
        // When it was given, in local time.
        let at = a.at.as_deref().and_then(board_date_parse).map(format_event_time);
        let meta = match (&at, detail.is_empty()) {
            (Some(at), false) => format!("{detail} \u{b7} {at}"),
            (None, false) => detail,
            (Some(at), true) => at.clone(),
            (None, true) => String::new(),
        };
        review_line_draw(doc, ix, iw, Some(&meta), FontId::Caption, t.muted);
        review_line_draw(doc, ix, iw, a.note.as_deref(), FontId::Footnote, t.ink);
        if let Some(why) = &a.withdraw_note {
            review_line_draw(doc, ix, iw, Some(&format!("Withdrawn: {why}")), FontId::Footnote, t.secondary);
        }
        if form_open && self.open == a.id {
            self.note_form(doc, ix, iw, "Why (optional)", review_approval_withdraw_consequence(), "Withdraw approval", true);
            return;
        }
        if !can_withdraw(Some(a)) {
            return;
        }
        let withdraw = ButtonSpec {
            glyph: '\u{E7A7}',
            text: "Withdraw".to_string(),
            style: ButtonStyle::Bordered,
            action: self.action_base + APPROVAL_ACT_WITHDRAW,
            arg: a.id as isize,
            enabled: !self.busy(),
        };
        doc.space(px(4));
        doc.button_row(ix, iw, std::slice::from_ref(&withdraw));
    }

    /// The card, boxed across `w`, with space under it; nothing when `a` is not shown (review_approvals_shown).
    pub(crate) fn layout(&mut self, doc: &mut Doc, x: i32, w: i32, a: Option<&ReviewApprovals>) {
        let Some(a) = a.filter(|a| review_approvals_shown(a)) else { return };
        let t = theme();
        let form_open = self.allowed(Some(a), self.open);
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
            self.note_form(doc, ix, iw, "Note (optional)", &consequence, "Approve this revision", false);
        } else if can_approve(Some(a)) {
            let approve = ButtonSpec {
                glyph: '\u{E8FB}',
                text: "Approve".to_string(),
                style: ButtonStyle::Bordered,
                action: self.action_base + APPROVAL_ACT_APPROVE,
                arg: 0,
                enabled: !self.busy(),
            };
            doc.space(px(10));
            doc.button_row(ix, iw, std::slice::from_ref(&approve));
        }
        if !a.items.is_empty() {
            doc.space(px(10));
            doc.rule(ix, iw);
        }
        for item in &a.items {
            doc.space(px(8));
            self.approval_line(doc, ix, iw, item, form_open);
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
        // SAFETY: a focus query.
        let focused = self.note_box.is_some_and(|b| unsafe { GetFocus() } == b);
        // The box starts empty for whichever form opens next, so what it shows is what is sent.
        self.open = 0;
        self.box_for = 0;
        if let Some(b) = self.note_box {
            // SAFETY: our own child Edit.
            let _ = unsafe { SetWindowTextW(b, w!("")) };
        }
        if focused && let Some(hwnd) = cx.hwnd() {
            // SAFETY: focusing the pane's own window.
            let _ = unsafe { SetFocus(Some(hwnd)) };
        }
    }
    fn open_form(&mut self, cx: &Cx, shown: Option<&ReviewApprovals>, which: i64) {
        if self.busy() || !self.allowed(shown, which) {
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
        let Some(b) = self.note_box else { return String::new() };
        // SAFETY: the buffer is as long as the text plus its terminator.
        let text = unsafe {
            let n = GetWindowTextLengthW(b).max(0) as usize;
            let mut buf = vec![0u16; n + 1];
            let got = GetWindowTextW(b, &mut buf).max(0) as usize;
            wide_to_utf8(&buf[..got.min(n)])
        };
        text.replace("\r\n", "\n")
    }
    fn send_write(&mut self, shown: Option<&ReviewApprovals>) -> FormAction {
        if self.busy() || !self.allowed(shown, self.open) {
            return FormAction::Handled;
        }
        let Some(a) = shown else { return FormAction::Handled };
        let note = self.note_text();
        let approve = self.open == APPROVAL_FORM_APPROVE;
        let args = if approve {
            review_approval_approve_args(&self.repo, self.number, a.head_sha.as_deref().unwrap_or(""), Some(&note))
        } else {
            review_approval_withdraw_args(&self.repo, self.number, self.open, Some(&note))
        };
        self.saving = self.open;
        self.error = None;
        FormAction::Send { operation: if approve { "approve_pull" } else { "withdraw_pull_approval" }, args }
    }

    /// Handles one of the card's actions against the approvals it shows now (`shown`, the host's `approvals`).
    pub(crate) fn action(&mut self, cx: &Cx, action: i32, arg: isize, shown: Option<&ReviewApprovals>) -> FormAction {
        let which = action - self.action_base;
        if !(0..APPROVAL_ACTIONS).contains(&which) {
            return FormAction::NotMine;
        }
        let mut result = FormAction::Handled;
        match which {
            APPROVAL_ACT_APPROVE => self.open_form(cx, shown, APPROVAL_FORM_APPROVE),
            APPROVAL_ACT_WITHDRAW => {
                if arg > 0 {
                    self.open_form(cx, shown, arg as i64);
                }
            }
            APPROVAL_ACT_SEND => result = self.send_write(shown),
            APPROVAL_ACT_CANCEL => {
                if !self.busy() && self.open != 0 {
                    self.close_form(cx);
                    self.error = None;
                    if let Some(hwnd) = cx.hwnd() {
                        // SAFETY: focusing the pane's own window.
                        let _ = unsafe { SetFocus(Some(hwnd)) };
                    }
                }
            }
            _ => self.risk_open = !self.risk_open,
        }
        cx.relayout();
        result
    }

    /// C `approval_form_finish`: what the write's answer amounts to. The owner has already emptied `req`.
    pub(crate) fn finish(&mut self, cx: &Cx, req: &Request) -> ApprovalSent {
        let sent = self.saving;
        self.saving = 0;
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
        let code = req.error.as_ref().and_then(|e| e.code.as_deref());
        if review_approval_rereads(code) { ApprovalSent::Stale } else { ApprovalSent::Failed }
    }

    // MARK: The note box

    /// Shows the note box where the card laid it, clipped to the view under a pinned header, or hides it.
    pub(crate) fn place(&mut self, cx: &Cx, content: Option<&RECT>, scroll_y: i32, shown: bool) {
        let pane = cx.pane();
        let (Some(content), Some(pane)) = (content.filter(|_| shown && self.open != 0 && self.box_laid), pane) else {
            if let Some(b) = self.note_box {
                // SAFETY: our own child Edit.
                unsafe {
                    let _ = EnableWindow(b, false);
                    let _ = ShowWindow(b, SW_HIDE);
                }
            }
            return;
        };
        if self.note_box.is_none() {
            // SAFETY: a child Edit of the pane, destroyed with the form; its subclass frees its data on WM_NCDESTROY.
            unsafe {
                let module = GetModuleHandleW(None).ok().map(Into::into);
                let style = WS_CHILD | WS_TABSTOP | WS_VSCROLL | WINDOW_STYLE(ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN);
                if let Ok(b) = CreateWindowExW(WINDOW_EX_STYLE(0), w!("EDIT"), w!(""), style, 0, 0, 10, 10, Some(pane.hwnd()), None, module, None) {
                    let data = Box::into_raw(Box::new(BoxData { screen: cx.screen().downgrade(), keys: self.keys })) as usize;
                    if !SetWindowSubclass(b, Some(box_proc), 0, data).as_bool() {
                        drop(Box::from_raw(data as *mut BoxData));
                    }
                    SendMessageW(b, EM_SETLIMITTEXT, Some(WPARAM(REVIEW_APPROVAL_NOTE_LIMIT)), Some(LPARAM(0)));
                    theme_apply_control(b);
                    self.note_box = Some(b);
                }
            }
            self.box_for = 0;
        }
        let Some(b) = self.note_box else { return };
        // SAFETY: our own child Edit.
        unsafe {
            SendMessageW(b, WM_SETFONT, Some(WPARAM(font(FontId::Footnote).0 as usize)), Some(LPARAM(1)));
            // Another form starts empty; the same one keeps what was typed across layouts.
            if self.box_for != self.open {
                self.box_for = self.open;
                let _ = SetWindowTextW(b, w!(""));
            }
            let _ = EnableWindow(b, !self.writing());
        }
        if !pane.place_clipped(b, &self.box_rc, content, scroll_y) {
            return;
        }
        if self.focus_box {
            self.focus_box = false;
            // SAFETY: focusing our own child Edit.
            let _ = unsafe { SetFocus(Some(b)) };
        }
    }
}
