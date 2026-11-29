//! Port of app/screen_status_view.c: the page (the counts, Need you with each waiting card and the pull requests, and
//! Working beside it on a wide pane) and the native reply box of each waiting card.

use super::internal::*;
use crate::canvas::{measure_text, text_width};
use crate::doc::{ButtonStyle, Doc, Item};
use crate::screens::{Cx, Screen};
use crate::store;
use crate::theme::{DT_LEFT, DT_WORDBREAK, FontId, blend, font, px, theme, theme_apply_control};
use briareus_core::pull_attention::{PullAttentionKind, pull_attention_kind_title};
use briareus_core::session_overview::{SessionState, session_state, session_state_label, transcript_pending_question};
use briareus_core::strutil::{self, utf8_to_wide, wide_to_utf8};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{CreateRectRgn, IntersectRect, OffsetRect, SetWindowRgn};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    EnableWindow, GetKeyState, IsWindowEnabled, SetFocus, VK_ESCAPE, VK_F5, VK_RETURN, VK_SHIFT, VK_TAB,
};
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, GetClientRect, GetParent, GetWindowTextLengthW, GetWindowTextW, IsWindowVisible, MoveWindow, SW_HIDE,
    SW_SHOWNA, SendMessageW, SetParent, SetWindowTextW, ShowWindow, WINDOW_EX_STYLE, WINDOW_STYLE, WM_CHAR, WM_KEYDOWN,
    WM_NCDESTROY, WM_SETFONT, WS_CHILD, WS_TABSTOP,
};
use windows::core::{PCWSTR, w};

const ES_AUTOHSCROLL: u32 = 0x0080;
const EM_SETLIMITTEXT: u32 = 0x00C5;
const EN_CHANGE: i32 = 0x0300;

/// Paints an option: an immediate answer, like the conversation's existing option actions.
fn paint_option(doc: &Doc, it: &Item, cv: &mut crate::canvas::Canvas, rc: &RECT) {
    let t = theme();
    let hover = it.action != 0 && doc.item_hovered(it);
    let pressed = it.action != 0 && doc.item_pressed(it);
    let fill = if pressed { blend(t.accent, t.raise, 0.2) } else { t.canvas };
    cv.fill_round_rect(rc, px(7), fill, if hover || pressed { t.accent } else { t.line });
    let mut text = RECT { left: rc.left + px(12), top: rc.top + px(12), right: rc.right - px(12), bottom: rc.bottom - px(12) };
    let color = if it.action != 0 { t.ink } else { t.muted };
    cv.draw_text(it.text.as_deref().unwrap_or(""), &mut text, FontId::Body, color, DT_LEFT | DT_WORDBREAK);
}

fn edit_text(edit: HWND) -> String {
    // SAFETY: the buffer is as long as the text plus its terminator.
    unsafe {
        let n = GetWindowTextLengthW(edit).max(0) as usize;
        let mut buf = vec![0u16; n + 1];
        let got = GetWindowTextW(edit, &mut buf).max(0) as usize;
        wide_to_utf8(&buf[..got.min(n)])
    }
}

/// What a reply box's key asks of the screen.
type KeyWork = dyn FnOnce(&mut StatusScreen, &Cx);

/// Enter sends, Tab and Shift+Tab move between the reply boxes, Escape leaves for the page, F5 refreshes. The
/// subclass's reference data is a leaked `Box<WeakScreen>`, taken back when the box is destroyed.
unsafe extern "system" fn reply_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM, id: usize, data: usize) -> LRESULT {
    // SAFETY: `data` is the `Box<WeakScreen>` `ensure_edit` gave this subclass; it lives until WM_NCDESTROY.
    unsafe {
        let screen = (*(data as *const crate::screens::WeakScreen)).upgrade();
        let with = |f: Box<KeyWork>| {
            if let Some(screen) = &screen {
                screen.call(move |s, cx| {
                    if let Some(s) = s.as_any_mut().downcast_mut::<StatusScreen>() {
                        f(s, cx);
                    }
                });
            }
        };
        if msg == WM_KEYDOWN && wp.0 == VK_RETURN.0 as usize {
            with(Box::new(move |s, cx| {
                if let Some(c) = s.cards.iter().find(|c| c.edit == Some(hwnd)) {
                    let arg = c.reply_action;
                    s.action(cx, STATUS_SEND, arg, POINT::default());
                }
            }));
            return LRESULT(0);
        }
        if msg == WM_KEYDOWN && wp.0 == VK_TAB.0 as usize {
            let back = GetKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000 != 0;
            with(Box::new(move |s, _cx| {
                let n = s.cards.len();
                let current = s.cards.iter().position(|c| c.edit == Some(hwnd)).unwrap_or(n);
                for step in 1..n {
                    let i = if back { (current + n - step) % n } else { (current + step) % n };
                    if let Some(next) = s.cards[i].edit
                        && IsWindowVisible(next).as_bool()
                        && IsWindowEnabled(next).as_bool()
                    {
                        let _ = SetFocus(Some(next));
                        return;
                    }
                }
                let _ = SetFocus(GetParent(hwnd).ok());
            }));
            return LRESULT(0);
        }
        if msg == WM_KEYDOWN && wp.0 == VK_ESCAPE.0 as usize {
            let _ = SetFocus(GetParent(hwnd).ok());
            return LRESULT(0);
        }
        if msg == WM_KEYDOWN && wp.0 == VK_F5.0 as usize {
            with(Box::new(|s, cx| s.refresh(cx)));
            return LRESULT(0);
        }
        if msg == WM_CHAR && [VK_RETURN.0, VK_TAB.0, VK_ESCAPE.0].iter().any(|k| wp.0 == *k as usize) {
            return LRESULT(0);
        }
        if msg == WM_NCDESTROY {
            let _ = RemoveWindowSubclass(hwnd, Some(reply_proc), id);
            drop(Box::from_raw(data as *mut crate::screens::WeakScreen));
        }
        DefSubclassProc(hwnd, msg, wp, lp)
    }
}

impl StatusScreen {
    /// C `status_action_add`.
    pub(crate) fn action_add(&mut self, card: usize, option: i32) -> isize {
        self.actions.push(StatusAction { card, option });
        let arg = self.action_next;
        self.action_next += 1;
        arg
    }

    fn card_index(&self, session_index: usize) -> Option<usize> {
        let session = &self.sessions[session_index];
        self.cards.iter().position(|c| c.session.id() == session.id() && c.session.repo() == session.repo())
    }

    fn heading(&mut self, doc: &mut Doc, index: usize, x: i32, w: i32, f: FontId) {
        let t = theme();
        let session = self.cards[index].session.clone();
        let i = doc.text(x, w, session.display_title(), f, t.ink, DT_WORDBREAK);
        let arg = self.action_add(index, -1);
        if let Some(it) = doc.item_mut(i) {
            it.action = STATUS_OPEN;
            it.arg = arg;
            it.hand = true;
        }
        let detail = format!("{} \u{b7} {}", session.repo().unwrap_or(""), session_state_label(session_state(&session)));
        doc.text(x, w, &detail, FontId::Caption, t.muted, DT_WORDBREAK);
    }

    #[allow(clippy::too_many_arguments)]
    fn option_button(&mut self, doc: &mut Doc, x: i32, w: i32, label: &str, index: usize, option: i32, can: bool) {
        let h = measure_text(label, w - px(24), FontId::Body, DT_WORDBREAK) + px(24);
        let arg = self.action_add(index, option);
        let i = doc.custom(x, w, h, Box::new(paint_option), if can { STATUS_OPTION } else { 0 }, arg);
        if let Some(it) = doc.item_mut(i) {
            it.text = Some(label.to_string());
        }
        doc.space(px(6));
    }

    fn waiting(&mut self, doc: &mut Doc, index: usize, x: i32, w: i32) {
        let t = theme();
        let mut pad = px(20);
        let bx = doc.box_begin(x, w, pad, t.raise, t.line, px(12));
        let iw = w - pad * 2;
        pad += x;
        self.heading(doc, index, pad, iw, FontId::Subheadline);
        doc.space(px(20));
        let c = &self.cards[index];
        let question = if session_state(&c.session) == SessionState::Waiting { transcript_pending_question(&c.transcript) } else { None };
        let question = question.cloned();
        let text = match &question {
            Some(q) => q.question().or(q.text()).map(str::to_string),
            None => c.session.raw.get("lastText").str().map(str::to_string),
        };
        if let Some(text) = &text {
            doc.text(pad, iw, text, FontId::Headline, t.ink, DT_WORDBREAK);
        }
        doc.space(px(12));
        if store::supports("message")
            && let Some(question) = &question
        {
            let can = self.can_answer(index);
            for (i, option) in question.raw.get("options").items().iter().enumerate() {
                if let Some(label) = option.get("label").str_nonempty() {
                    self.option_button(doc, pad, iw, label, index, i as i32, can);
                }
            }
            doc.space(px(12));
            self.cards[index].label_rect = RECT { left: pad, top: doc.y, right: pad + iw, bottom: doc.y + px(20) };
            doc.space(px(20));
            doc.space(px(8));
            let send_w = text_width("Send reply", FontId::Body) + px(32) + 2;
            let editor = doc.box_begin(pad, iw, px(10), t.raise, t.secondary, px(7));
            let c = &mut self.cards[index];
            c.laid = true;
            c.rect = RECT { left: pad + px(10), top: doc.y, right: pad + iw - px(10), bottom: doc.y + px(28) };
            doc.space(px(28));
            doc.box_end(editor, px(10));
            doc.space(px(12));
            let reply = self.action_add(index, -1);
            self.cards[index].reply_action = reply;
            let ready = can && !strutil::trim(self.cards[index].draft.as_deref().unwrap_or("")).is_empty();
            let style = if ready { ButtonStyle::Prominent } else { ButtonStyle::Bordered };
            let send = doc.button(pad, send_w, "Send reply", style, STATUS_SEND, reply, ready);
            if let Some(it) = doc.item_mut(send) {
                it.rc.bottom = it.rc.top + px(40);
                doc.y = it.rc.bottom;
            }
        }
        if let Some(error) = &self.cards[index].read_error {
            doc.notice(pad, iw, error);
        }
        if let Some(error) = &self.cards[index].error {
            doc.notice(pad, iw, error);
        }
        if self.uncertain(index) {
            doc.notice(pad, iw, "The send outcome is unknown. Check the conversation before allowing another send.");
            let arg = self.action_add(index, -1);
            let enabled = !store::is_pending(&self.write) && !store::is_pending(&self.check_read);
            doc.button(pad, iw, "I checked the conversation; refresh", ButtonStyle::Bordered, STATUS_RESOLVE, arg, enabled);
        }
        doc.box_end(bx, px(16));
        doc.space(px(16));
    }

    /// The pull requests waiting on a person, each opening on its Code reviews tab: what it waits on, and the server's
    /// account.
    fn waiting_pulls(&mut self, doc: &mut Doc, x: i32, w: i32) {
        if self.pulls.is_empty() && self.attention_error.is_none() && self.approval_notice.is_none() {
            return;
        }
        let t = theme();
        doc.space(px(8));
        doc.section(x, w, "Pull requests");
        if let Some(error) = &self.attention_error {
            doc.notice(x, w, error);
        }
        if let Some(notice) = &self.approval_notice {
            doc.notice(x, w, notice);
        }
        for i in 0..self.pulls.len().min(0xFFFF) {
            let pull = self.pulls[i].clone();
            let bx = doc.box_begin(x, w, px(8), t.canvas, t.canvas, 0);
            let title = format!("{} #{} \u{b7} {}", pull.repo, pull.number, pull.title);
            doc.text(x + px(8), w - px(16), &title, FontId::Body, t.ink, DT_WORDBREAK);
            doc.text(x + px(8), w - px(16), pull_attention_kind_title(pull.kind), FontId::CaptionSemibold, t.warn, DT_WORDBREAK);
            if let Some(summary) = &pull.summary {
                doc.text(x + px(8), w - px(16), summary, FontId::Caption, t.muted, DT_WORDBREAK);
            }
            doc.box_end(bx, px(8));
            doc.box_action(bx, STATUS_PULL, (((self.pulls_generation & 0xFFFF) << 16) as isize) | i as isize);
            // One waiting on an approval is approved here, under its review outcome.
            if pull.kind == PullAttentionKind::Approval
                && let Some(a) = self.approval_for(&pull)
            {
                self.approval_layout(doc, x, w, a);
            }
            doc.rule(x, w);
        }
    }

    /// C `status_layout`.
    pub(crate) fn layout_view(&mut self, _cx: &Cx, doc: &mut Doc) {
        let t = theme();
        let mut w = doc.width;
        self.action_first = self.action_next;
        self.actions.clear();
        for c in &mut self.cards {
            c.laid = false;
        }
        if !self.current() {
            doc.notice(0, w, "The connection changed. Reopen Status on the current server.");
            return;
        }
        let available = w;
        if w > px(1440) {
            w = px(1440);
        }
        let origin = (available - w) / 2;
        doc.space(px(20));
        if let Some(error) = &self.error {
            doc.notice(origin, w, error);
        }
        if self.missing > 0 {
            doc.notice(origin, w, "Some project lists are unavailable. Showing saved sessions; totals may be incomplete.");
        }
        if !self.loaded {
            doc.loading(origin, w, Some("Loading Status\u{2026}"));
        }
        let complete = self.loaded && self.error.is_none() && self.missing == 0;
        let mut ready = if complete {
            format!(
                "Need you  {}     Working  {}     Ready  {}",
                self.overview.waiting.len(),
                self.overview.working.len(),
                self.overview.ready
            )
        } else {
            "Need you  \u{2014}     Working  \u{2014}     Ready  \u{2014}".to_string()
        };
        if store::supports("attention") {
            if self.attention_loaded {
                ready.push_str(&format!("     Pull requests  {}", self.pulls.len()));
            } else {
                ready.push_str("     Pull requests  \u{2014}");
            }
        }
        doc.text(origin, w, &ready, FontId::Footnote, t.ink, DT_WORDBREAK);
        doc.space(px(20));
        let columns = w >= px(1040);
        let gap = px(32);
        let working_w = if columns { (w - gap) * 36 / 100 } else { w };
        let waiting_w = if columns { w - gap - working_w } else { w };
        let top = doc.y;
        doc.section(origin, waiting_w, "Need you");
        let pulls_known = !store::supports("attention") || (self.attention_loaded && self.attention_error.is_none());
        if complete && pulls_known && self.overview.waiting.is_empty() && self.pulls.is_empty() {
            let text = "You're all caught up. Sessions needing your answer will appear here.";
            doc.text(origin, waiting_w, text, FontId::Body, t.muted, DT_WORDBREAK);
        }
        for i in 0..self.overview.waiting.len() {
            if let Some(index) = self.card_index(self.overview.waiting[i]) {
                self.waiting(doc, index, origin, waiting_w);
            }
        }
        self.waiting_pulls(doc, origin, waiting_w);
        let waiting_bottom = doc.y;
        if columns {
            doc.y = top;
        } else {
            doc.space(px(8));
        }
        let x = origin + if columns { waiting_w + gap } else { 0 };
        doc.section(x, working_w, "Working");
        if complete && self.overview.working.is_empty() {
            doc.text(x, working_w, "No sessions running.", FontId::Body, t.muted, DT_WORDBREAK);
        }
        for i in 0..self.overview.working.len() {
            if let Some(index) = self.card_index(self.overview.working[i]) {
                let bx = doc.box_begin(x, working_w, px(8), t.canvas, t.canvas, 0);
                self.heading(doc, index, x + px(8), working_w - px(16), FontId::Body);
                doc.box_end(bx, px(8));
                let arg = self.action_add(index, -1);
                doc.box_action(bx, STATUS_OPEN, arg);
                doc.rule(x, working_w);
            }
        }
        if doc.y < waiting_bottom {
            doc.y = waiting_bottom;
        }
    }

    /// C `status_controls_hide`.
    pub(crate) fn controls_hide(&mut self, cx: &Cx) {
        self.approvals_place(cx, None, 0);
        for c in &self.cards {
            for hwnd in [c.label, c.edit].into_iter().flatten() {
                // SAFETY: our own child controls.
                let _ = unsafe { ShowWindow(hwnd, SW_HIDE) };
            }
        }
    }

    fn ensure_edit(&mut self, cx: &Cx, index: usize, parent: HWND) {
        if self.cards[index].edit.is_some() {
            return;
        }
        let draft = utf8_to_wide(self.cards[index].draft.as_deref().unwrap_or(""));
        // SAFETY: child controls of the pane, destroyed with the screen; the Edit's subclass frees its data on
        // WM_NCDESTROY.
        unsafe {
            let module = GetModuleHandleW(None).ok().map(Into::into);
            let label = CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), w!("Your reply"), WS_CHILD, 0, 0, 10, 10, Some(parent), None, module, None).ok();
            if let Some(label) = label {
                theme_apply_control(label);
            }
            let style = WS_CHILD | WS_TABSTOP | WINDOW_STYLE(ES_AUTOHSCROLL);
            let edit = CreateWindowExW(WINDOW_EX_STYLE(0), w!("EDIT"), w!(""), style, 0, 0, 10, 10, Some(parent), None, module, None).ok();
            if let Some(edit) = edit {
                let data = Box::into_raw(Box::new(cx.screen().downgrade())) as usize;
                if !SetWindowSubclass(edit, Some(reply_proc), 0, data).as_bool() {
                    drop(Box::from_raw(data as *mut crate::screens::WeakScreen));
                }
                theme_apply_control(edit);
                SendMessageW(edit, EM_SETLIMITTEXT, Some(WPARAM(100000)), Some(LPARAM(0)));
                let _ = SetWindowTextW(edit, PCWSTR(draft.as_ptr()));
            }
            self.cards[index].label = label;
            self.cards[index].edit = edit;
        }
    }

    /// C `status_place`: the reply boxes over where the layout put them, clipped to the view.
    pub(crate) fn place_controls(&mut self, cx: &Cx, content: &RECT, scroll_y: i32) {
        let Some(pane) = cx.pane() else { return };
        let parent = pane.hwnd();
        let mut client = RECT::default();
        // SAFETY: rc is a valid out pointer.
        let _ = unsafe { GetClientRect(parent, &mut client) };
        let margin = (client.right - pane.content_width()) / 2;
        let current = self.current();
        let message = store::supports("message");
        for i in 0..self.cards.len() {
            let show = current && self.shown && self.cards[i].laid && message;
            if show {
                self.ensure_edit(cx, i, parent);
            }
            let can = self.can_answer(i);
            let c = &self.cards[i];
            let (Some(edit), Some(label)) = (c.edit, c.label) else { continue };
            // SAFETY: our own child controls of the pane; regions are handed to the windows, which own them.
            unsafe {
                SendMessageW(edit, WM_SETFONT, Some(WPARAM(font(FontId::Body).0 as usize)), Some(LPARAM(1)));
                if GetParent(label).unwrap_or_default() != parent {
                    let _ = SetParent(label, Some(parent));
                }
                SendMessageW(label, WM_SETFONT, Some(WPARAM(font(FontId::FootnoteSemibold).0 as usize)), Some(LPARAM(1)));
                let mut lr = c.label_rect;
                let mut clipped = RECT::default();
                let _ = OffsetRect(&mut lr, content.left + margin, content.top - scroll_y);
                let label_visible = show && IntersectRect(&mut clipped, &lr, content).as_bool();
                let _ = MoveWindow(label, lr.left, lr.top, lr.right - lr.left, lr.bottom - lr.top, true);
                if label_visible {
                    let rgn = CreateRectRgn(clipped.left - lr.left, clipped.top - lr.top, clipped.right - lr.left, clipped.bottom - lr.top);
                    SetWindowRgn(label, Some(rgn), true);
                }
                let _ = ShowWindow(label, if label_visible { SW_SHOWNA } else { SW_HIDE });
                if GetParent(edit).unwrap_or_default() != parent {
                    let _ = SetParent(edit, Some(parent));
                }
                let _ = EnableWindow(edit, can);
                let mut r = c.rect;
                let mut visible = RECT::default();
                let _ = OffsetRect(&mut r, content.left + margin, content.top - scroll_y);
                if !show || !IntersectRect(&mut visible, &r, content).as_bool() {
                    let _ = ShowWindow(edit, SW_HIDE);
                    continue;
                }
                let _ = MoveWindow(edit, r.left, r.top, r.right - r.left, r.bottom - r.top, true);
                let rgn = CreateRectRgn(visible.left - r.left, visible.top - r.top, visible.right - r.left, visible.bottom - r.top);
                SetWindowRgn(edit, Some(rgn), true);
                let _ = ShowWindow(edit, SW_SHOWNA);
            }
        }
        self.approvals_place(cx, Some(content), scroll_y);
    }

    /// C `status_command`: a reply box's text is the card's draft.
    pub(crate) fn command_control(&mut self, cx: &Cx, _id: i32, code: i32, control: HWND) {
        if code != EN_CHANGE || !self.current() {
            return;
        }
        if let Some(c) = self.cards.iter_mut().find(|c| c.edit == Some(control)) {
            c.draft = Some(edit_text(control));
            cx.relayout();
        }
    }
}
