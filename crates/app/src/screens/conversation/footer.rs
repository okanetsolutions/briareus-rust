//! Port of app/screen_conversation_footer.c: the session's chips, the composer box with its files and buttons, and the
//! note under it.

use super::composer::{focus, line_count};
use super::*;
use crate::attach_list::{ATTACHMENTS_MAX, attach_button_paint};
use crate::canvas::text_width;
use crate::pane::pane_place_control;
use crate::theme::{DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_SINGLELINE, DT_VCENTER, FontId, format_clock, px, theme};
use windows::Win32::Foundation::POINT;
use windows::Win32::Graphics::Gdi::{ClientToScreen, InvalidateRect};
use windows::Win32::UI::Input::KeyboardAndMouse::GetFocus;
use windows::Win32::UI::WindowsAndMessaging::GetClientRect;

fn inside(r: &RECT, pt: POINT) -> bool {
    pt.x >= r.left && pt.x < r.right && pt.y >= r.top && pt.y < r.bottom
}

/// `#composer-wrap`'s column: 24px in from each side, at most 860 wide, centred.
pub(crate) fn footer_column(rc: &RECT) -> RECT {
    let w = (rc.right - rc.left - px(24) * 2).min(px(860));
    let x = rc.left + (rc.right - rc.left - w) / 2;
    RECT { left: x, right: x + w, ..*rc }
}

/// One to eight lines of 24px.
pub(crate) fn composer_height(lines: i32) -> i32 {
    lines.clamp(1, 8) * px(24)
}

impl ConversationScreen {
    fn chip_text(&self, chip: usize) -> String {
        let ss = self.session();
        match chip {
            CHIP_WORKSPACE => {
                if ss.raw.get("local").bool_is(true) {
                    "\u{2302} Local".to_string()
                } else if ss.raw.get("orchestrator").bool_is(true) {
                    "\u{1F9ED} Orchestrator".to_string()
                } else {
                    "\u{2317} Worktree".to_string()
                }
            }
            CHIP_PROJECT => ss.repo().map(|r| r.rsplit('/').next().unwrap_or(r).to_string()).unwrap_or_default(),
            CHIP_BRANCH => ss.raw.get("branch").str_nonempty().unwrap_or("").to_string(),
            CHIP_PROVIDER => ss.provider().unwrap_or("").to_string(),
            CHIP_MODEL => ss.model().unwrap_or("").to_string(),
            CHIP_EFFORT => ss.raw.get("effort").str_nonempty().unwrap_or("").to_string(),
            _ => String::new(),
        }
    }

    /// Places the chips in rows 4px apart, wrapping at `width`; the rows' height.
    fn chips_layout(&self, width: i32, out: &mut [RECT; CHIP_COUNT]) -> i32 {
        let (mut x, mut y, h, gap) = (0, 0, px(24), px(4));
        for (c, slot) in out.iter_mut().enumerate() {
            *slot = RECT::default();
            let label = self.chip_text(c);
            if label.is_empty() {
                continue;
            }
            let w = (px(6) * 2 + text_width(&label, FontId::Caption) + px(4)).min(px(150));
            if x > 0 && x + w > width {
                x = 0;
                y += h + gap;
            }
            *slot = RECT { left: x, top: y, right: x + w, bottom: y + h };
            x += w + gap;
        }
        y + h
    }

    /// C `screen_conversation_conversation_footer_height`.
    pub(crate) fn footer_height_for(&self, width: i32) -> i32 {
        let inner = (width - px(24) * 2).min(px(860));
        let chips = self.chips_layout(inner, &mut Default::default());
        let compose = self.can_compose();
        let files = if compose { self.files.height(inner - px(24)) } else { 0 };
        let b = if compose {
            px(10) + files + composer_height(self.composer_lines) + px(6) + px(30) + px(8) + 2
        } else {
            px(30) + px(20) + 2
        };
        px(8) + chips + px(8) + b + px(6) + px(16) + px(14)
    }

    /// C `screen_conversation_conversation_footer_layout`.
    pub(crate) fn footer_layout_at(&mut self, cx: &Cx, rc: &RECT) {
        let Some(composer) = self.composer else { return };
        if !self.can_compose() {
            crate::trace!("conversation {} footer: composer hidden, cannot compose", self.initial.id());
            // SAFETY: this screen's control.
            unsafe {
                let _ = ShowWindow(composer, SW_HIDE);
            }
            return;
        }
        // Made in the detail pane, the composer follows a conversation pushed onto the side panel instead.
        if let Some(parent) = cx.hwnd()
            // SAFETY: plain query and reparenting of this screen's control.
            && unsafe { GetParent(composer) }.ok() != Some(parent)
        {
            // SAFETY: as above.
            unsafe {
                let _ = SetParent(composer, Some(parent));
            }
        }
        let col = footer_column(rc);
        let chips = self.chips_layout(col.right - col.left, &mut Default::default());
        let files = self.files.height(col.right - col.left - px(24));
        let ch = composer_height(self.composer_lines);
        let top = col.top + px(8) + chips + px(8);
        let er = RECT { left: col.left + px(12) + 1, top: top + px(10) + 1 + files, right: col.right - px(12) - 1, bottom: top + px(10) + 1 + files + ch };
        self.composer_rc = er;
        pane_place_control(composer, &er);
    }

    /// C `screen_conversation_conversation_footer_paint`; without a canvas it only records the hit rects.
    pub(crate) fn footer_paint_at(&mut self, mut cv: Option<&mut Canvas>, rc: &RECT) {
        let t = theme();
        let ss = self.session().clone();
        if let Some(cv) = cv.as_deref_mut() {
            cv.fill_rect(rc, t.canvas);
        }
        let col = footer_column(rc);
        let width = col.right - col.left;
        let mut rects: [RECT; CHIP_COUNT] = Default::default();
        let chips = self.chips_layout(width, &mut rects);
        let y0 = col.top + px(8);
        let can = !self.busy && !self.uncertain;
        if let Some(cv) = cv.as_deref_mut() {
            for (c, r) in rects.iter().enumerate() {
                if r.right <= r.left {
                    continue;
                }
                let r = RECT { left: col.left + r.left, top: y0 + r.top, right: col.left + r.right, bottom: y0 + r.bottom };
                cv.fill_round_rect(&r, px(6), t.raise, t.line);
                let mut tr = RECT { left: r.left + px(6), right: r.right - px(6) + 2, ..r };
                cv.draw_text(&self.chip_text(c), &mut tr, FontId::Caption, t.muted, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
            }
        }
        let top = y0 + chips + px(8);
        self.prompts_rc = RECT::default();
        self.mic_rc = RECT::default();
        self.send_rc = RECT::default();
        self.discard_rc = RECT::default();
        self.attach_rc = RECT::default();
        if !self.can_compose() {
            let b = RECT { left: col.left, top, right: col.right, bottom: top + px(30) + px(20) + 2 };
            let reopen = store::supports("reopen") && ss.status() == "closed";
            let bw = if reopen { px(10) * 2 + text_width("\u{27F3} Reopen", FontId::Footnote) + 2 } else { 0 };
            if reopen {
                let mid = (b.top + b.bottom) / 2;
                self.send_rc = RECT { left: b.right - px(12) - bw, top: mid - px(15), right: b.right - px(12), bottom: mid + px(15) };
            }
            if let Some(cv) = cv.as_deref_mut() {
                cv.fill_round_rect(&b, px(16), t.raise, t.line);
                let mut tr = RECT { left: b.left + px(12), right: b.right - bw - px(24), ..b };
                let text = if store::can_manage() { "This session is closed." } else { "Read-only access" };
                cv.draw_text(text, &mut tr, FontId::Footnote, t.muted, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
                if reopen {
                    let mut br = self.send_rc;
                    cv.fill_round_rect(&br, px(7), t.raise, t.line);
                    cv.draw_text("\u{27F3} Reopen", &mut br, FontId::Footnote, if can { t.ink } else { t.muted }, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                }
            }
            return;
        }
        let ch = composer_height(self.composer_lines);
        let files = self.files.height(width - px(24));
        let b = RECT { left: col.left, top, right: col.right, bottom: top + px(10) + files + ch + px(6) + px(30) + px(8) + 2 };
        // SAFETY: plain query.
        let focused = self.composer.is_some() && unsafe { GetFocus() } == self.composer.unwrap_or_default();
        if let Some(cv) = cv.as_deref_mut() {
            cv.fill_round_rect(&b, px(16), t.raise, if focused { t.line_strong } else { t.line });
            self.files.paint(cv, b.left + px(12), b.top + px(10) + 1, width - px(24));
        }
        let (row_y, bh, bw) = (b.top + px(10) + 1 + files + ch + px(6), px(30), px(32));
        let trimmed_empty = self.composer_empty();
        let uploading = self.files.uploading();
        let active = ss.is_active();
        let vs = self.voice.as_ref().map_or(VoiceState::Idle, VoiceNote::state);
        // `#btn-send`: 32×30, the accent when there is something to send; a stop square while the agent works.
        let send = RECT { left: b.right - px(12) - bw, top: row_y, right: b.right - px(12), bottom: row_y + bh };
        self.send_rc = send;
        if let Some(cv) = cv.as_deref_mut() {
            let mut sr = send;
            if active && store::supports("cancel") && trimmed_empty {
                cv.fill_round_rect(&sr, px(8), t.raise, t.line);
                cv.draw_text("\u{25A0}", &mut sr, FontId::Caption, t.ink, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            } else {
                let enabled = can && !trimmed_empty && !uploading && self.can_message();
                let lit = enabled || self.busy;
                cv.fill_round_rect(&sr, px(8), if lit { t.accent } else { t.field }, if lit { t.accent } else { t.field });
                cv.draw_text("\u{21B5}", &mut sr, FontId::Body, if lit { t.on_accent } else { t.muted }, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            }
        }
        let mut x = b.left + px(12);
        // `#btn-attach`: the 📎 left of the microphone, for files the clipboard or a drop cannot bring.
        if self.files.supported() {
            let attach = RECT { left: x, top: row_y, right: x + bw, bottom: row_y + bh };
            self.attach_rc = attach;
            if let Some(cv) = cv.as_deref_mut() {
                attach_button_paint(cv, &attach, self.files.count() < ATTACHMENTS_MAX);
            }
            x += bw + px(6);
        }
        if self.prompts().offered(self) {
            let button = RECT { left: x, top: row_y, right: x + bw, bottom: row_y + bh };
            self.prompts_rc = button;
            if let Some(cv) = cv.as_deref_mut() {
                let mut r = button;
                cv.fill_round_rect(&r, px(8), t.raise, t.line);
                cv.draw_text("\u{1F4DA}", &mut r, FontId::EmojiLarge, t.muted, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            }
            x += bw + px(6);
        }
        if store::can_transcribe() {
            let mic = RECT { left: x, top: row_y, right: x + bw, bottom: row_y + bh };
            self.mic_rc = mic;
            let rec = vs == VoiceState::Recording;
            if let Some(cv) = cv.as_deref_mut() {
                let mut r = mic;
                cv.fill_round_rect(&r, px(8), if rec { t.danger } else { t.raise }, if rec { t.danger } else { t.line });
                let glyph = if rec {
                    "\u{25A0}"
                } else if vs == VoiceState::Transcribing || vs == VoiceState::Starting {
                    "\u{2026}"
                } else {
                    "\u{1F3A4}"
                };
                cv.draw_text(glyph, &mut r, FontId::EmojiLarge, if rec { t.white } else { t.muted }, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            }
            x += bw + px(6);
            if rec || vs == VoiceState::Transcribing {
                let discard = RECT { left: x, top: row_y, right: x + bw, bottom: row_y + bh };
                self.discard_rc = discard;
                x += bw + px(6);
                if let Some(cv) = cv.as_deref_mut() {
                    let mut r = discard;
                    cv.fill_round_rect(&r, px(8), t.raise, t.line);
                    cv.draw_text("\u{2715}", &mut r, FontId::Caption, t.muted, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                    if rec {
                        let clock = format_clock(self.voice.as_ref().map_or(0, VoiceNote::elapsed));
                        let mut cr = RECT { left: x, top: row_y, right: x + px(60), bottom: row_y + bh };
                        cv.draw_text(&clock, &mut cr, FontId::Caption, t.danger, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
                    }
                }
            }
        }
        // `#composer-note`: what a message sent now does.
        let text = if active {
            if ss.live_input() { "Sent into the running turn" } else { "Queued for the next turn" }
        } else if uploading {
            "Uploading\u{2026}"
        } else if self.files.count() > 0 && trimmed_empty {
            "Add a few words to send the files"
        } else {
            ""
        };
        if !text.is_empty()
            && let Some(cv) = cv
        {
            let mut note = RECT { left: col.left, top: b.bottom + px(6), right: col.right, bottom: b.bottom + px(6) + px(16) };
            cv.draw_text(text, &mut note, FontId::Footnote, t.muted, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
        }
    }

    /// C `screen_conversation_conversation_footer_click`.
    pub(crate) fn footer_click_at(&mut self, cx: &Cx, pt: POINT) {
        if !self.can_compose() {
            if inside(&self.send_rc, pt) && !self.busy && !self.uncertain {
                self.confirm_and_mutate(cx, "reopen");
            }
            return;
        }
        if inside(&self.prompts_rc, pt) && self.prompts().offered(self) {
            let mut menu = POINT { x: self.prompts_rc.left, y: self.prompts_rc.bottom };
            if let Some(hwnd) = cx.hwnd() {
                // SAFETY: plain coordinate conversion.
                unsafe {
                    let _ = ClientToScreen(hwnd, &mut menu);
                }
            }
            let p = self.prompts();
            p.open(self, menu);
            return;
        }
        if self.files.click(pt) {
            return;
        }
        if inside(&self.attach_rc, pt) {
            self.files.pick();
            return;
        }
        if inside(&self.send_rc, pt) {
            let active = self.session().is_active();
            if active && store::supports("cancel") && self.composer_empty() {
                if !self.busy && !self.uncertain {
                    self.confirm_and_mutate(cx, "cancel");
                }
            } else {
                self.send_message(cx);
            }
            return;
        }
        if inside(&self.mic_rc, pt)
            && let Some(v) = &self.voice
        {
            match v.state() {
                VoiceState::Recording => v.stop(),
                VoiceState::Idle => v.record(),
                _ => {}
            }
            if let Some(p) = cx.pane() {
                p.footer_changed();
            }
            return;
        }
        if inside(&self.discard_rc, pt)
            && let Some(v) = &self.voice
        {
            v.drop_note();
            if let Some(p) = cx.pane() {
                p.footer_changed();
            }
            return;
        }
        focus(self.composer);
    }

    /// C `screen_conversation_conversation_command`.
    pub(crate) fn command_at(&mut self, cx: &Cx, id: i32, code: i32, control: HWND) {
        if id != ID_COMPOSER || code as u32 != EN_CHANGE {
            return;
        }
        let lines = line_count(control);
        let Some(pane) = cx.pane() else { return };
        if lines != self.composer_lines {
            self.composer_lines = lines;
            pane.footer_changed();
        } else {
            let hwnd = pane.hwnd();
            let mut rc = RECT::default();
            // SAFETY: the pane's own window.
            unsafe {
                let _ = GetClientRect(hwnd, &mut rc);
                rc.top = rc.bottom - self.footer_height_for(rc.right);
                let _ = InvalidateRect(Some(hwnd), Some(&rc), false);
            }
        }
    }
}
