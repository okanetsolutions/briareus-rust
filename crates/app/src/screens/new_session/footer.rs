//! Port of app/screen_new_session_footer.c: the voice note's text, the chips and the composer box. The composer's
//! control and its subclass are the conversation's (`conversation::composer`).

use super::*;
use crate::attach_list::{ATTACHMENTS_MAX, attach_button_paint};
use crate::pane::pane_place_control;
use crate::screens::conversation::{EN_CHANGE, append_note, line_count, set_voice_timer};
use crate::theme::{DT_END_ELLIPSIS, format_clock};
use windows::Win32::Graphics::Gdi::{ClientToScreen, InvalidateRect};
use windows::Win32::UI::WindowsAndMessaging::GetClientRect;

fn inside(r: &RECT, pt: POINT) -> bool {
    pt.x >= r.left && pt.x < r.right && pt.y >= r.top && pt.y < r.bottom
}

fn footer_column(rc: &RECT) -> RECT {
    let w = (rc.right - rc.left - px(24) * 2).min(px(860));
    let x = rc.left + (rc.right - rc.left - w) / 2;
    RECT { left: x, right: x + w, ..*rc }
}

fn chip_width(label: &str) -> i32 {
    // A glyph from a fallback font measures a touch narrow.
    let w = px(6) * 2 + text_width(label, FontId::Caption) + px(4) + px(4) + text_width("\u{25BE}", FontId::TinySemibold);
    w.min(px(150))
}

impl NewSessionScreen {
    /// C `screen_new_session_voice_changed`.
    pub(crate) fn voice_changed(&mut self, cx: &Cx) {
        let Some(voice) = &self.voice else { return };
        let text = voice.take_text();
        let error = voice.take_error();
        let recording = voice.state() == VoiceState::Recording;
        if let Some(note) = text.filter(|t| !t.is_empty()) {
            let joined = append_note(&self.composer_text(), &note, false);
            self.set_composer_text(cx, &joined);
        }
        if let Some(error) = error {
            app::alert("Voice note", &error);
        }
        set_voice_timer(cx, recording);
        if let Some(p) = cx.pane() {
            p.footer_changed();
        }
    }

    fn chip_label(&self, chip: usize) -> String {
        let eff = self.effective_choice();
        let catalog = self.catalog.as_ref();
        match chip {
            CHIP_WORKSPACE => match self.workspace {
                WorkspaceMode::Orchestrator => "\u{1F9ED} Orchestrator",
                WorkspaceMode::Local => "\u{2302} Local",
                WorkspaceMode::Worktree => "\u{2317} Worktree",
            }
            .to_string(),
            CHIP_PROJECT => self.project().map_or("Project", |p| p.title()).to_string(),
            CHIP_BRANCH => self.branch.clone().unwrap_or_else(|| self.no_branch_label()),
            CHIP_PROVIDER => eff.as_ref().and_then(|e| catalog?.provider(e.provider_id)).map_or("Provider".to_string(), |p| p.label.clone()),
            CHIP_MODEL => match eff.as_ref().and_then(|e| catalog?.model(e)) {
                Some(m) => m.title().to_string(),
                None => eff.as_ref().and_then(|e| e.model.clone()).unwrap_or_else(|| "Model".to_string()),
            },
            CHIP_EFFORT => eff.and_then(|e| e.effort).unwrap_or_else(|| "effort".to_string()),
            _ => String::new(),
        }
    }

    fn chip_shown(&self, chip: usize) -> bool {
        match chip {
            CHIP_PROVIDER | CHIP_MODEL => self.catalog.as_ref().is_some_and(|c| !c.providers.is_empty()),
            CHIP_EFFORT => match (self.effective_choice(), &self.catalog) {
                (Some(eff), Some(c)) => !c.efforts(&eff).is_empty(),
                _ => false,
            },
            CHIP_BRANCH => self.workspace != WorkspaceMode::Orchestrator && store::supports("branches"),
            _ => true,
        }
    }

    /// Places the chips in rows 4px apart, wrapping at `width`; the rows' height.
    fn chips_layout(&self, width: i32, out: &mut [RECT; CHIP_COUNT]) -> i32 {
        let (mut x, mut y, h, gap) = (0, 0, px(24), px(4));
        for (c, slot) in out.iter_mut().enumerate() {
            *slot = RECT::default();
            if !self.chip_shown(c) {
                continue;
            }
            let w = chip_width(&self.chip_label(c));
            if x > 0 && x + w > width {
                x = 0;
                y += h + gap;
            }
            *slot = RECT { left: x, top: y, right: x + w, bottom: y + h };
            x += w + gap;
        }
        y + h
    }

    fn composer_height(&self) -> i32 {
        self.composer_lines.clamp(1, 8) * px(24)
    }

    /// `#composer-wrap`: 8px above, the chips, 8px, the box (10px, the files, the text, 6px, the 30px buttons, 8px),
    /// 6px, a 16px note, 14px below.
    pub(crate) fn footer_height_for(&self, width: i32) -> i32 {
        let inner = (width - px(24) * 2).min(px(860));
        let chips = self.chips_layout(inner, &mut Default::default());
        let files = self.files.height(inner - px(24));
        px(8) + chips + px(8) + (px(10) + files + self.composer_height() + px(6) + px(30) + px(8) + 2) + px(6) + px(16) + px(14)
    }

    pub(crate) fn footer_layout_at(&mut self, cx: &Cx, rc: &RECT) {
        self.sync_prompts(cx);
        let col = footer_column(rc);
        let chips = self.chips_layout(col.right - col.left, &mut Default::default());
        let files = self.files.height(col.right - col.left - px(24));
        let ch = self.composer_height();
        let top = col.top + px(8) + chips + px(8);
        let er = RECT { left: col.left + px(12) + 1, top: top + px(10) + 1 + files, right: col.right - px(12) - 1, bottom: top + px(10) + 1 + files + ch };
        self.composer_rc = er;
        if let Some(c) = self.composer {
            pane_place_control(c, &er);
        }
    }

    /// C `screen_new_session_new_session_footer_paint`; without a canvas it only records the hit rects.
    pub fn footer_paint_at(&mut self, mut cv: Option<&mut Canvas>, rc: &RECT) {
        let t = theme();
        if let Some(cv) = cv.as_deref_mut() {
            cv.fill_rect(rc, t.canvas);
        }
        let col = footer_column(rc);
        let width = col.right - col.left;
        let mut rects: [RECT; CHIP_COUNT] = Default::default();
        let chips = self.chips_layout(width, &mut rects);
        let y0 = col.top + px(8);
        for (c, r) in rects.iter().enumerate() {
            self.chip_rc[c] = RECT::default();
            if r.right <= r.left {
                continue;
            }
            let r = RECT { left: col.left + r.left, top: y0 + r.top, right: col.left + r.right, bottom: y0 + r.bottom };
            self.chip_rc[c] = r;
            if let Some(cv) = cv.as_deref_mut() {
                cv.fill_round_rect(&r, px(6), t.raise, t.line);
                let cw = px(4) + text_width("\u{25BE}", FontId::TinySemibold);
                let mut tr = RECT { left: r.left + px(6), right: r.right - px(6) - cw, ..r };
                cv.draw_text(&self.chip_label(c), &mut tr, FontId::Caption, if self.busy { t.muted } else { t.ink }, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
                let mut a = RECT { left: r.right - px(6) - cw + px(4), right: r.right - px(6), ..r };
                cv.draw_text("\u{25BE}", &mut a, FontId::TinySemibold, t.muted, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
            }
        }
        // The box: `rounded-2xl border border-line bg-raise px-3 pt-2.5 pb-2 focus-within:border-line-strong`.
        let top = y0 + chips + px(8);
        let ch = self.composer_height();
        let files = self.files.height(width - px(24));
        let b = RECT { left: col.left, top, right: col.right, bottom: top + px(10) + files + ch + px(6) + px(30) + px(8) + 2 };
        self.box_rc = b;
        if let Some(cv) = cv.as_deref_mut() {
            cv.fill_round_rect(&b, px(16), t.raise, if self.focused { t.line_strong } else { t.line });
            self.files.paint(cv, b.left + px(12), b.top + px(10) + 1, width - px(24));
        }
        let (row_y, bh, bw) = (b.top + px(10) + 1 + files + ch + px(6), px(30), px(32));
        self.mic_rc = RECT::default();
        self.attach_rc = RECT::default();
        self.prompts_rc = RECT::default();
        let mut x = b.left + px(12);
        // `#btn-attach`: the 📎 left of the microphone, for files the clipboard or a drop cannot bring.
        if self.files.supported() {
            let attach = RECT { left: x, top: row_y, right: x + bw, bottom: row_y + bh };
            self.attach_rc = attach;
            if let Some(cv) = cv.as_deref_mut() {
                attach_button_paint(cv, &attach, !self.busy && self.files.count() < ATTACHMENTS_MAX);
            }
            x += bw + px(6);
        }
        if self.prompts.as_ref().is_some_and(|p| p.offered(self)) {
            let button = RECT { left: x, top: row_y, right: x + bw, bottom: row_y + bh };
            self.prompts_rc = button;
            if let Some(cv) = cv.as_deref_mut() {
                let mut r = button;
                cv.fill_round_rect(&r, px(8), t.raise, t.line);
                cv.draw_text("\u{1F4DA}", &mut r, FontId::EmojiLarge, t.muted, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            }
            x += bw + px(6);
        }
        let vs = self.voice.as_ref().map_or(VoiceState::Idle, VoiceNote::state);
        if store::can_transcribe() {
            let mic = RECT { left: x, top: row_y, right: x + bw, bottom: row_y + bh };
            self.mic_rc = mic;
            let rec = vs == VoiceState::Recording;
            if let Some(cv) = cv.as_deref_mut() {
                let mut r = mic;
                cv.fill_round_rect(&r, px(8), if rec { t.danger } else { t.raise }, if rec { t.danger } else { t.line });
                cv.draw_text(if rec { "\u{25A0}" } else { "\u{1F3A4}" }, &mut r, FontId::EmojiLarge, if rec { t.white } else { t.muted }, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                if rec {
                    let clock = format_clock(self.voice.as_ref().map_or(0, VoiceNote::elapsed));
                    let mut cr = RECT { left: mic.right + px(8), top: row_y, right: mic.right + px(80), bottom: row_y + bh };
                    cv.draw_text(&clock, &mut cr, FontId::Caption, t.danger, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
                }
            }
        }
        let send = RECT { left: b.right - px(12) - bw, top: row_y, right: b.right - px(12), bottom: row_y + bh };
        self.send_rc = send;
        let enabled = self.can_start();
        let note = if self.busy {
            "Starting the session\u{2026}".to_string()
        } else if let Some(e) = &self.error {
            e.clone()
        } else if self.files.uploading() {
            "Uploading\u{2026}".to_string()
        } else {
            String::new()
        };
        if let Some(cv) = cv {
            let mut sr = send;
            cv.fill_round_rect(&sr, px(8), if enabled { t.accent } else { t.field }, if enabled { t.accent } else { t.field });
            cv.draw_text("\u{21B5}", &mut sr, FontId::Body, if enabled { t.on_accent } else { t.muted }, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            // The note under the box.
            let mut nr = RECT { left: col.left, top: b.bottom + px(6), right: col.right, bottom: b.bottom + px(6) + px(16) };
            let color = if self.error.is_some() && !self.busy { t.danger } else { t.muted };
            cv.draw_text(&note, &mut nr, FontId::Footnote, color, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
        }
    }

    pub(crate) fn footer_click_at(&mut self, cx: &Cx, pt: POINT) {
        for c in 0..CHIP_COUNT {
            let r = self.chip_rc[c];
            if r.right > r.left && inside(&r, pt) {
                self.pick_chip(cx, c);
                return;
            }
        }
        if inside(&self.send_rc, pt) {
            self.start(cx);
            return;
        }
        if inside(&self.prompts_rc, pt) {
            let mut menu = POINT { x: self.prompts_rc.left, y: self.prompts_rc.bottom };
            if let Some(hwnd) = cx.hwnd() {
                // SAFETY: plain coordinate conversion.
                unsafe {
                    let _ = ClientToScreen(hwnd, &mut menu);
                }
            }
            if let Some(p) = self.prompts.clone() {
                p.open(self, menu);
            }
            return;
        }
        if !self.busy && self.files.click(pt) {
            return;
        }
        if inside(&self.attach_rc, pt) {
            if !self.busy {
                self.files.pick();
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
        if inside(&self.box_rc, pt) {
            focus_control(self.composer);
        }
    }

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
