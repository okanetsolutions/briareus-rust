//! The server list and the session tabs, and the painters the tree shares (port of app/project_sftp_connections.c).

use super::ProjectSftp;
use super::internal::*;
use crate::canvas::{Canvas, text_width};
use crate::doc::{Doc, Item, Paint};
use crate::sftp_session::{self as sftp, SftpState};
use crate::theme::{
    DT_END_ELLIPSIS, DT_LEFT, DT_RIGHT, DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK, FontId, blend, px, theme,
};
use windows::Win32::Foundation::RECT;

/// A server row: its name, user@host:port, and its open sessions.
struct ServerRowData {
    name: String,
    target: String,
    sessions: usize,
    live: bool,
    enabled: bool,
}

/// A session's tab.
struct TabData {
    label: String,
    active: bool,
    live: bool,
}

fn paint_server(d: &ServerRowData, doc: &Doc, it: &Item, cv: &mut Canvas, rc: &RECT) {
    let t = theme();
    if doc.item_hovered(it) {
        cv.fill_round_rect(rc, px(6), t.raise, t.raise);
    }
    let x = rc.left + px(6);
    let top = rc.top + px(5);
    let icon = RECT { left: x, top: rc.top, right: x + px(20), bottom: rc.bottom };
    cv.draw_glyph('\u{E8B7}', &icon, FontId::IconSmall, if d.live { t.accent } else { t.secondary });
    let mut right = rc.right - px(8);
    if d.sessions > 0 {
        let n = d.sessions.to_string();
        let nw = text_width(&n, FontId::Caption);
        let mut cr = RECT { left: right - nw, top: rc.top, right, bottom: rc.bottom };
        cv.draw_text(&n, &mut cr, FontId::Caption, t.muted, DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
        let left = right - nw;
        cv.draw_status_dot(left - px(8), (rc.top + rc.bottom) / 2, if d.live { "idle" } else { "closed" });
        right = left - px(16);
    }
    let tx = icon.right + px(6);
    let mut tr = RECT { left: tx, top, right, bottom: top + px(20) };
    let flags = DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS;
    cv.draw_text(&d.name, &mut tr, FontId::Subheadline, if d.enabled { t.ink } else { t.secondary }, flags);
    let mut sub = RECT { left: tx, top: top + px(20), right, bottom: top + px(36) };
    cv.draw_text(&d.target, &mut sub, FontId::Caption2, t.muted, flags);
}

/// The rule between the list and the sessions (C `project_sftp_paint_rule`).
pub(crate) fn paint_rule(_doc: &Doc, _it: &Item, cv: &mut Canvas, rc: &RECT) {
    cv.fill_rect(rc, theme().line);
}

fn paint_tab(d: &TabData, doc: &Doc, it: &Item, cv: &mut Canvas, rc: &RECT) {
    let t = theme();
    let hovered = doc.item_hovered(it);
    let soft = blend(t.raise, t.canvas, 0.5);
    if d.active || hovered {
        cv.fill_round_rect(rc, px(6), if d.active { t.raise } else { soft }, if d.active { t.line } else { soft });
    }
    if d.active {
        let bar = RECT { left: rc.left + px(8), top: rc.bottom - px(2), right: rc.right - px(8), bottom: rc.bottom };
        cv.fill_rect(&bar, t.accent);
    }
    let x = rc.left + px(10);
    let cy = (rc.top + rc.bottom) / 2;
    cv.draw_status_dot(x + px(3), cy, if d.live { "idle" } else { "closed" });
    let mut tr = RECT { left: x + px(12), top: rc.top, right: rc.right - px(TAB_CLOSE_W), bottom: rc.bottom };
    let (font, color) = if d.active { (FontId::CaptionSemibold, t.ink) } else { (FontId::Caption, t.secondary) };
    cv.draw_text(&d.label, &mut tr, font, color, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
}

fn paint_tab_close(doc: &Doc, it: &Item, cv: &mut Canvas, rc: &RECT) {
    let t = theme();
    let hovered = doc.item_hovered(it);
    if hovered {
        cv.fill_round_rect(rc, px(4), t.line, t.line);
    }
    cv.draw_glyph('\u{E711}', rc, FontId::IconSmall, if hovered { t.ink } else { t.muted });
}

/// Where a row's twisty starts (C `project_sftp_twisty_left`).
pub(crate) fn twisty_left(rc: &RECT, depth: i32) -> i32 {
    rc.left + px(6) + depth * px(INDENT)
}

/// A row of the tree (C `project_sftp_paint_row`).
pub(crate) fn paint_row(d: &RowData, doc: &Doc, it: &Item, cv: &mut Canvas, rc: &RECT) {
    let t = theme();
    let hovered = doc.item_hovered(it);
    let soft = blend(t.raise, t.canvas, 0.5);
    if d.selected {
        cv.fill_round_rect(rc, px(5), t.raise, t.line);
    } else if hovered {
        cv.fill_round_rect(rc, px(5), soft, soft);
    }
    let x = twisty_left(rc, d.depth);
    let tw = RECT { left: x, top: rc.top, right: x + px(16), bottom: rc.bottom };
    if d.folder {
        cv.draw_glyph(if d.open { '\u{E70D}' } else { '\u{E76C}' }, &tw, FontId::IconSmall, t.muted);
    }
    let icon = RECT { left: tw.right + px(2), top: rc.top, right: tw.right + px(22), bottom: rc.bottom };
    let glyph = if d.folder {
        if d.home {
            '\u{E80F}'
        } else if d.open {
            '\u{E838}'
        } else {
            '\u{E8B7}'
        }
    } else if d.link {
        '\u{E71B}'
    } else {
        '\u{E8A5}'
    };
    cv.draw_glyph(glyph, &icon, FontId::IconSmall, if d.folder { t.accent } else { t.secondary });
    let mut right = rc.right - px(8);
    let (when_w, size_w) = (px(120), px(80));
    if let Some(when) = &d.when {
        let mut wr = RECT { left: right - when_w, top: rc.top, right, bottom: rc.bottom };
        cv.draw_text(when, &mut wr, FontId::Caption, t.muted, DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
    }
    right -= when_w + px(12);
    if let Some(size) = &d.size {
        let mut sr = RECT { left: right - size_w, top: rc.top, right, bottom: rc.bottom };
        cv.draw_text(size, &mut sr, FontId::Caption, t.muted, DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
    }
    right -= size_w + px(12);
    let mut tr = RECT { left: icon.right + px(6), top: rc.top, right, bottom: rc.bottom };
    let font = if d.selected { FontId::FootnoteSemibold } else { FontId::Footnote };
    cv.draw_text(&d.name, &mut tr, font, t.ink, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
}

/// The tree's column heads (C `project_sftp_paint_columns`).
pub(crate) fn paint_columns(_doc: &Doc, _it: &Item, cv: &mut Canvas, rc: &RECT) {
    let t = theme();
    let mut right = rc.right - px(8);
    let mut wr = RECT { left: right - px(120), top: rc.top, right, bottom: rc.bottom };
    cv.draw_text("Modified", &mut wr, FontId::Caption2, t.tertiary, DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
    right -= px(120 + 12);
    let sr = RECT { left: right - px(80), top: rc.top, right, bottom: rc.bottom };
    let mut s = sr;
    cv.draw_text("Size", &mut s, FontId::Caption2, t.tertiary, DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
    let mut nr = RECT { left: rc.left + px(6), top: rc.top, right: sr.left, bottom: rc.bottom };
    cv.draw_text("Name", &mut nr, FontId::Caption2, t.tertiary, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
}

impl ProjectSftp {
    /// The servers down the left, each with its name, user@host:port and its open sessions
    /// (C `project_sftp_layout_list`).
    pub(crate) fn layout_list(&mut self, doc: &mut Doc, x: i32, w: i32) {
        if let Some(error) = &self.error {
            doc.notice(x, w, error);
            doc.space(px(8));
        }
        if !self.loaded {
            doc.loading(x, w, Some("Loading servers\u{2026}"));
            return;
        }
        for (i, row) in self.rows.iter().enumerate() {
            let key = super::server_key(row);
            let live = (0..sftp::count()).filter_map(sftp::at).any(|s| sftp::key(s) == key && sftp::state(s) != SftpState::Closed);
            let d = ServerRowData {
                name: super::server_name(row),
                target: format!("{}@{}:{}", row.get("username").str_or(""), row.get("host").str_or(""), super::server_port(row)),
                sessions: sftp::count_for(&key),
                live,
                enabled: !row.get("enabled").bool_is(false),
            };
            let name = d.name.clone();
            let index = doc.custom(x, w, px(46), Box::new(move |doc, it, cv, rc| paint_server(&d, doc, it, cv, rc)), self.base + A_SERVER, i as isize);
            if let Some(it) = doc.item_mut(index) {
                // What find, copy and tests see.
                it.text = Some(name);
            }
        }
        if self.rows.is_empty() && self.error.is_none() {
            let t = theme();
            doc.text(x + px(6), w - px(12), "No SSH servers for this project. Register one under \u{2699} Settings.", FontId::Footnote, t.muted, DT_WORDBREAK);
        }
    }

    /// The project's sessions as tabs, wrapping, from `x0` across `w` (C `project_sftp_layout_tabs`).
    pub(crate) fn layout_tabs(&mut self, doc: &mut Doc, x0: i32, w: i32) {
        let (mut x, mut y, h, gap) = (x0, doc.y, px(TAB_H), px(4));
        let shown = self.shown();
        for i in 0..sftp::count() {
            let Some(s) = sftp::at(i) else { continue };
            if sftp::group(s) != self.repo {
                continue;
            }
            let d = TabData { label: sftp::label(s), active: Some(s) == shown, live: sftp::state(s) != SftpState::Closed };
            let tw = (text_width(&d.label, FontId::CaptionSemibold) + px(10 + 12 + TAB_CLOSE_W + 6)).clamp(px(110), px(240));
            if x > x0 && x + tw > x0 + w {
                x = x0;
                y += h + gap;
            }
            let tr = RECT { left: x, top: y, right: x + tw, bottom: y + h };
            let label = d.label.clone();
            let ti = doc.add(&tr, Paint::Custom(Box::new(move |doc, it, cv, rc| paint_tab(&d, doc, it, cv, rc))));
            if let Some(it) = doc.item_mut(ti) {
                it.action = self.base + A_TAB;
                it.arg = i as isize;
                it.hand = true;
                it.text = Some(label);
            }
            let ctop = y + (h - px(18)) / 2;
            let cr = RECT { left: tr.right - px(TAB_CLOSE_W) - px(2), top: ctop, right: tr.right - px(4), bottom: ctop + px(18) };
            let ci = doc.add(&cr, Paint::Custom(Box::new(paint_tab_close)));
            if let Some(it) = doc.item_mut(ci) {
                it.action = self.base + A_TAB_CLOSE;
                it.arg = i as isize;
                it.hand = true;
            }
            x += tw + gap;
        }
        doc.y = y + h;
    }
}
