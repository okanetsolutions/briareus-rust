//! Port of app/screen_pulls_pull_review_editor.c: an opened review's handling (Mark handled or Reopen), and the editor
//! that overrules one of its findings' verdict: Fix, Optional, Dismissed or none, how well it is established, and why.
//! Save waits for what the review outcome asks (`CodeReviewFindingEdit::can_save`). The reason is a native multiline
//! box over the page, as the Mac's is inline. Callers pass a clone of the review (`review` is not borrowed from `s`).

use super::internal::*;
use super::pull_review_writes::{review_edit_cancel, review_edit_save, review_handling_action, reviews_writing};
use crate::doc::{ButtonSpec, ButtonStyle, Doc};
use crate::review_approvals_card::edit_plain_text;
use crate::screens::{Cx, WeakScreen};
use crate::theme::{DT_SINGLELINE, DT_WORDBREAK, FontId, font, px, theme, theme_apply_control};
use briareus_core::code_reviews::{
    CODE_REVIEW_VERDICT_CHOICES, CODE_REVIEW_VERIFICATION_CHOICES, CodeReviewHandlingAction, code_review_finding,
    code_review_handling_title, code_review_id, code_review_verdict_title, code_review_verification_title,
    code_reviews_allow_saving,
};
use briareus_core::json::Json;
use briareus_core::strutil::utf8_to_wide;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{EM_GETSEL, EM_SETSEL};
use windows::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, GetKeyState, SetFocus, VK_CONTROL, VK_ESCAPE, VK_RETURN};
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, SW_HIDE, SendMessageW, SetWindowTextW, ShowWindow, WINDOW_EX_STYLE, WINDOW_STYLE, WM_CHAR, WM_KEYDOWN,
    WM_NCDESTROY, WM_SETFONT, WS_CHILD, WS_TABSTOP, WS_VSCROLL,
};
use windows::core::{PCWSTR, w};

const ES_MULTILINE: u32 = 0x0004;
const ES_AUTOVSCROLL: u32 = 0x0040;
const ES_WANTRETURN: u32 = 0x1000;
const EM_SETLIMITTEXT: u32 = 0x00C5;
const EN_CHANGE: i32 = 0x0300;

/// Mark handled or Reopen under the review's identity line, Saving… while it is saved; nothing where it cannot change
/// (C `screen_pulls_review_handling`).
pub(crate) fn review_handling(s: &mut PullScreen, _cx: &Cx, doc: &mut Doc, c: Col, review: &Json) {
    let action = review_handling_action(review);
    if action == CodeReviewHandlingAction::None {
        return;
    }
    let r = &s.reviews;
    let id = code_review_id(review);
    let saving = r.saving_review == id;
    let title = if saving { "Saving\u{2026}" } else { code_review_handling_title(action) };
    let button = ButtonSpec {
        glyph: if action == CodeReviewHandlingAction::MarkHandled { '\u{E73E}' } else { '\u{E7A7}' },
        text: title.to_string(),
        style: ButtonStyle::Bordered,
        action: ACT_REVIEW_HANDLING,
        arg: id as isize,
        enabled: !reviews_writing(r),
    };
    doc.space(px(8));
    doc.button_row(c.ix, c.iw, &[button]);
}

fn caption(doc: &mut Doc, c: Col, text: &str) {
    doc.text(c.ix, c.iw, text, FontId::CaptionSemibold, theme().secondary, DT_SINGLELINE);
    doc.space(px(4));
}

fn hint(doc: &mut Doc, c: Col, text: Option<&str>) {
    let Some(text) = text else { return };
    doc.space(px(4));
    doc.text(c.ix, c.iw, text, FontId::Footnote, theme().secondary, DT_WORDBREAK);
}

/// The index of `value` among `choices`; an unknown value is the last, none.
fn index_of(choices: &[Option<&str>], value: Option<&str>) -> usize {
    choices.iter().position(|c| *c == value).unwrap_or(choices.len() - 1)
}

/// The editor, when it is open on a finding of `review`: boxed above the findings, so the reason box scrolls with the
/// page (C `screen_pulls_review_editor`).
pub(crate) fn review_editor(s: &mut PullScreen, _cx: &Cx, doc: &mut Doc, c: Col, review: &Json) {
    let busy = reviews_writing(&s.reviews);
    let r = &mut s.reviews;
    let Some(e) = r.editing.as_ref().filter(|e| e.review_id == code_review_id(review)) else { return };
    let Some(finding) = code_review_finding(review, e.finding_id) else { return };
    let t = theme();
    let pad = px(12);
    doc.space(px(14));
    let bx = doc.box_begin(c.ix, c.iw, pad, t.canvas, t.accent, px(8));
    let inner = Col { x: c.x, w: c.w, ix: c.ix + pad, iw: c.iw - 2 * pad };
    let title = format!("Change verdict \u{b7} Finding #{}", e.finding_id);
    doc.text(inner.ix, inner.iw, &title, FontId::CaptionSemibold, t.accent, DT_SINGLELINE);
    doc.text(inner.ix, inner.iw, finding.get("title").str_or(""), FontId::SubheadlineSemibold, t.ink, DT_WORDBREAK);
    doc.space(px(10));
    let verdicts: Vec<&str> = CODE_REVIEW_VERDICT_CHOICES.iter().map(|v| code_review_verdict_title(*v)).collect();
    let levels: Vec<&str> = CODE_REVIEW_VERIFICATION_CHOICES.iter().map(|v| code_review_verification_title(*v)).collect();
    caption(doc, inner, "Verdict");
    let verdict = index_of(&CODE_REVIEW_VERDICT_CHOICES, e.verdict);
    doc.segments(inner.ix, inner.iw, &verdicts, Some(verdict), ACT_REVIEW_VERDICT, 0, !busy);
    doc.space(px(10));
    caption(doc, inner, "Evidence");
    let level = index_of(&CODE_REVIEW_VERIFICATION_CHOICES, e.verification);
    doc.segments(inner.ix, inner.iw, &levels, Some(level), ACT_REVIEW_EVIDENCE, 0, !busy);
    hint(doc, inner, e.verification_hint());
    doc.space(px(10));
    caption(doc, inner, e.reason_prompt());
    // The box's frame; the reason control sits inside it, placed by review_editor_place.
    let field = doc.box_begin(inner.ix, inner.iw, 0, t.field, t.line, px(6));
    r.reason_rc = RECT { left: inner.ix + px(8), top: doc.y + px(6), right: inner.ix + inner.iw - px(8), bottom: doc.y + px(84) };
    r.reason_laid = true;
    doc.space(px(90));
    doc.box_end(field, 0);
    if let Some(it) = doc.item_mut(field) {
        it.hover_fill = false;
    }
    let Some(e) = r.editing.as_ref() else { return };
    hint(doc, inner, e.reason_hint());
    if let Some(error) = &r.edit_error {
        doc.space(px(8));
        doc.notice(inner.ix, inner.iw, error);
    }
    doc.space(px(10));
    let can_save = r.items.as_ref().is_some_and(|items| code_reviews_allow_saving(items, e));
    let buttons = [
        ButtonSpec {
            glyph: '\0',
            text: if busy { "Saving\u{2026}" } else { "Save" }.to_string(),
            style: ButtonStyle::Prominent,
            action: ACT_REVIEW_SAVE,
            arg: 0,
            enabled: !busy && can_save,
        },
        ButtonSpec { glyph: '\0', text: "Cancel".to_string(), style: ButtonStyle::Bordered, action: ACT_REVIEW_CANCEL, arg: 0, enabled: !busy },
    ];
    if let Some(save) = doc.button_row(inner.ix, inner.iw, &buttons)
        && let Some(it) = doc.item_mut(save)
    {
        it.tip = Some("Save (Ctrl+Enter)".to_string());
    }
    doc.box_end(bx, pad);
    if let Some(it) = doc.item_mut(bx) {
        it.hover_fill = false;
    }
}

/// Ctrl+Enter saves and Escape cancels from inside the reason box; Enter starts a new line. The subclass's reference
/// data is a leaked `Box<WeakScreen>` of the pull request screen, taken back when the box is destroyed.
unsafe extern "system" fn reason_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM, id: usize, data: usize) -> LRESULT {
    // SAFETY: `data` is the `Box<WeakScreen>` `create_reason` gave this subclass; it lives until WM_NCDESTROY.
    unsafe {
        let ctrl = (GetKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0;
        let save = msg == WM_KEYDOWN && wp.0 == VK_RETURN.0 as usize && ctrl;
        let cancel = msg == WM_KEYDOWN && wp.0 == VK_ESCAPE.0 as usize;
        if save || cancel {
            let screen = windows::Win32::UI::WindowsAndMessaging::GetParent(hwnd).ok()
                .and_then(crate::pane::Pane::from_hwnd).and_then(|pane| pane.top())
                .or_else(|| (*(data as *const WeakScreen)).upgrade());
            if let Some(screen) = screen {
                screen.call(move |s, cx| {
                    if let Some(s) = s.as_any_mut().downcast_mut::<PullScreen>() {
                        if save { review_edit_save(s, cx) } else { review_edit_cancel(s, cx) }
                    }
                });
            }
            return LRESULT(0);
        }
        // Ctrl+Enter arrives as a line feed.
        if msg == WM_CHAR && (wp.0 == '\n' as usize || wp.0 == VK_ESCAPE.0 as usize) {
            return LRESULT(0);
        }
        if msg == WM_NCDESTROY {
            let _ = RemoveWindowSubclass(hwnd, Some(reason_proc), id);
            drop(Box::from_raw(data as *mut WeakScreen));
        }
        DefSubclassProc(hwnd, msg, wp, lp)
    }
}

/// The control breaks lines with CRLF; the reason keeps plain line feeds, so an untouched reason reads as saved.
fn reason_text(control: HWND, text: &str) {
    let crlf = text.replace("\r\n", "\n").replace('\n', "\r\n");
    let wide = utf8_to_wide(&crlf);
    // SAFETY: `wide` is NUL-terminated and outlives the call; the control is our own child Edit.
    let _ = unsafe { SetWindowTextW(control, PCWSTR(wide.as_ptr())) };
}

fn reason_shown(s: &PullScreen, cx: &Cx, content: Option<&RECT>) -> bool {
    let r = &s.reviews;
    if content.is_none() || cx.pane().is_none() || !s.shown || s.tab != PR_TAB_CODE_REVIEWS {
        return false;
    }
    r.open && r.editing.is_some() && r.reason_laid
}

fn create_reason(cx: &Cx, pane: HWND) -> Option<HWND> {
    // SAFETY: a child Edit of the pane, destroyed with the reviews (reviews_clear); its subclass frees its data on
    // WM_NCDESTROY.
    unsafe {
        let module = GetModuleHandleW(None).ok().map(Into::into);
        let style = WS_CHILD | WS_TABSTOP | WS_VSCROLL | WINDOW_STYLE(ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN);
        let edit = CreateWindowExW(WINDOW_EX_STYLE(0), w!("EDIT"), w!(""), style, 0, 0, 10, 10, Some(pane), None, module, None).ok()?;
        let data = Box::into_raw(Box::new(cx.screen().downgrade())) as usize;
        if !SetWindowSubclass(edit, Some(reason_proc), 0, data).as_bool() {
            drop(Box::from_raw(data as *mut WeakScreen));
        }
        SendMessageW(edit, EM_SETLIMITTEXT, Some(WPARAM(10000)), Some(LPARAM(0)));
        theme_apply_control(edit);
        Some(edit)
    }
}

/// Reads the live edit before submitting or moving the draft.
pub(super) fn sync_reason(s: &mut PullScreen) {
    let r = &mut s.reviews;
    if let (Some(reason), Some(edit)) = (r.reason, &mut r.editing)
        && r.reason_for == edit.finding_id
    {
        edit.set_reason(Some(&edit_plain_text(reason)));
    }
}

pub(super) fn release_reason(s: &mut PullScreen) {
    sync_reason(s);
    if let Some(reason) = s.reviews.reason.take() {
        let (mut start, mut end) = (0u32, 0u32);
        // SAFETY: this edit belongs to the current PR and the range pointers are valid for the message.
        unsafe {
            SendMessageW(reason, EM_GETSEL, Some(WPARAM(&mut start as *mut u32 as usize)), Some(LPARAM(&mut end as *mut u32 as isize)));
            let _ = windows::Win32::UI::WindowsAndMessaging::DestroyWindow(reason);
        }
        s.reviews.reason_selection = Some((s.reviews.reason_for, start, end));
    }
}

/// Hides the reason edit when there is no content rectangle.
pub(crate) fn review_editor_place_in(s: &mut PullScreen, cx: &Cx, content: Option<&RECT>, scroll_y: i32) {
    if !reason_shown(s, cx, content) {
        if let Some(reason) = s.reviews.reason {
            // SAFETY: our own child Edit.
            let _ = unsafe { ShowWindow(reason, SW_HIDE) };
        }
        return;
    }
    let (Some(content), Some(pane)) = (content, cx.pane()) else { return };
    if s.reviews.reason.is_some_and(|reason| {
        // SAFETY: querying the creation pane, which owns the edit's EN_CHANGE notifications.
        unsafe { windows::Win32::UI::WindowsAndMessaging::GetParent(reason).ok() != Some(pane.hwnd()) }
    }) {
        release_reason(s);
    }
    let r = &mut s.reviews;
    if r.reason.is_none() {
        r.reason = create_reason(cx, pane.hwnd());
        r.reason_for = 0;
    }
    let Some(reason) = r.reason else { return };
    // SAFETY: our own child Edit.
    unsafe {
        SendMessageW(reason, WM_SETFONT, Some(WPARAM(font(FontId::Footnote).0 as usize)), Some(LPARAM(1)));
    }
    if let Some(e) = &r.editing
        && r.reason_for != e.finding_id
    {
        r.reason_for = e.finding_id;
        reason_text(reason, &e.reason);
        if let Some((finding, start, end)) = r.reason_selection.take() && finding == r.reason_for {
            // SAFETY: restoring the saved UTF-16 selection in our own edit.
            unsafe { SendMessageW(reason, EM_SETSEL, Some(WPARAM(start as usize)), Some(LPARAM(end as isize))); }
        }
    }
    let writing = reviews_writing(r);
    // SAFETY: as above.
    let _ = unsafe { EnableWindow(reason, !writing) };
    if pane.place_clipped(reason, &r.reason_rc, content, scroll_y) && r.focus_reason {
        r.focus_reason = false;
        // SAFETY: as above.
        let _ = unsafe { SetFocus(Some(reason)) };
    }
}

/// Shows the reason box where the editor laid it out, clipped to the view below the pinned header; hides it otherwise
/// (C `screen_pulls_review_editor_place`).
pub(crate) fn review_editor_place(s: &mut PullScreen, cx: &Cx, content: &RECT, scroll_y: i32) {
    review_editor_place_in(s, cx, Some(content), scroll_y);
}

/// The reason as typed, so Save and the hints follow it (C `screen_pulls_review_editor_command`).
pub(crate) fn review_editor_command(s: &mut PullScreen, cx: &Cx, control: HWND, code: i32) {
    let r = &mut s.reviews;
    if code != EN_CHANGE || control.is_invalid() || Some(control) != r.reason {
        return;
    }
    let Some(e) = r.editing.as_mut() else { return };
    e.set_reason(Some(&edit_plain_text(control)));
    cx.relayout();
}
