//! The SSH sessions tab's layout and header (port of app/project_ssh_view.c): the servers down the left, a rule, and
//! the sessions as tabs over the terminal's area on the right.

use super::internal::*;
use super::{ProjectSsh, offered, server_port, session_count};
use crate::canvas::{Canvas, text_width};
use crate::doc::{Doc, Item, Paint};
use crate::screens::{Cx, HeaderButton, HeaderInfo};
use crate::store;
use crate::terminal as term;
use crate::theme::{
    DT_END_ELLIPSIS, DT_LEFT, DT_RIGHT, DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK, FontId, blend, px, theme,
};
use briareus_core::ssh_servers::{ssh_server_key, ssh_server_name};
use windows::Win32::Foundation::RECT;

/// A server row: its name, user@host:port, and its open sessions.
struct ServerRowData {
    name: String,
    target: String,
    sessions: usize,
    live: bool,
    enabled: bool,
    selected: bool,
}

/// A session's tab.
struct TabData {
    label: String,
    active: bool,
    live: bool,
}

fn paint_server(d: &ServerRowData, doc: &Doc, it: &Item, cv: &mut Canvas, rc: &RECT) {
    let t = theme();
    if d.selected || doc.item_hovered(it) {
        cv.fill_round_rect(rc, px(7), t.raise, if d.selected { t.accent_dim } else { t.raise });
    }
    let x = rc.left + px(6);
    let top = rc.top + (rc.bottom - rc.top - px(40)) / 2;
    let icon = RECT { left: x, top: rc.top, right: x + px(20), bottom: rc.bottom };
    cv.draw_glyph('\u{E7F4}', &icon, FontId::IconSmall, if d.live { t.accent } else { t.secondary });
    let mut right = rc.right - px(8);
    if d.sessions > 0 {
        // A dot and how many sessions are open: green while one is connected.
        let n = d.sessions.to_string();
        let nw = text_width(&n, FontId::Caption);
        let mut cr = RECT { left: right - nw, top: rc.top, right, bottom: rc.bottom };
        cv.draw_text(&n, &mut cr, FontId::Caption, t.muted, DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
        let left = right - nw;
        cv.draw_status_dot(left - px(8), (rc.top + rc.bottom) / 2, if d.live { "idle" } else { "closed" });
        right = left - px(16);
    }
    let tx = rc.left + px(SERVER_TEXT_INSET);
    let flags = DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS;
    let mut tr = RECT { left: tx, top, right, bottom: top + px(20) };
    cv.draw_text(&d.name, &mut tr, FontId::Subheadline, if d.enabled { t.ink } else { t.secondary }, flags);
    let mut sub = RECT { left: tx, top: top + px(20), right, bottom: top + px(36) };
    cv.draw_text(&d.target, &mut sub, FontId::Caption, t.secondary, flags);
}

fn paint_rule(_doc: &Doc, _it: &Item, cv: &mut Canvas, rc: &RECT) {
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

impl ProjectSsh {
    /// A server's row (C `project_ssh_layout_server`).
    pub(crate) fn layout_server(&self, doc: &mut Doc, x: i32, w: i32, i: usize) {
        let row = self.rows.at(i);
        let key = ssh_server_key(row);
        let shown = self.shown_term();
        let d = ServerRowData {
            name: ssh_server_name(row),
            target: format!("{}@{}:{}", row.get("username").str_or(""), row.get("host").str_or(""), server_port(row)),
            enabled: !row.get("enabled").bool_is(false),
            sessions: term::count_for(&key),
            live: (0..term::count()).filter_map(term::at).any(|t| term::key(t) == key && term::running(t)),
            selected: shown.is_some_and(|t| term::key(t) == key),
        };
        let name = d.name.clone();
        let height = if self.global { px(44) } else { px(58) };
        let index = doc.custom(x, w, height, Box::new(move |doc, it, cv, rc| paint_server(&d, doc, it, cv, rc)), self.base + A_SERVER, i as isize);
        if let Some(it) = doc.item_mut(index) {
            // What find, copy and tests see.
            it.text = Some(name);
        }
    }

    /// The servers down the left, each with its name, user@host:port and its open sessions.
    fn layout_list(&mut self, doc: &mut Doc, x: i32, w: i32) {
        if let Some(error) = &self.error {
            doc.notice(x, w, error);
            doc.space(px(8));
        }
        if !self.loaded {
            doc.loading(x, w, Some("Loading servers\u{2026}"));
            return;
        }
        if self.global {
            if store::supports("ssh_servers") {
                if let Some(error) = &self.resource_error {
                    doc.notice(x, w, error);
                    doc.space(px(8));
                } else if self.resources.is_none() && !offered() {
                    doc.loading(x, w, Some("Loading resources…"));
                    return;
                }
            }
            self.global_list(doc, w);
            return;
        }
        for i in 0..self.rows.count() {
            self.layout_server(doc, x, w, i);
        }
        if self.rows.count() == 0 && self.error.is_none() {
            let t = theme();
            doc.text(x + px(6), w - px(12), "No SSH servers for this project. Register one under \u{2699} Settings.", FontId::Footnote, t.muted, DT_WORDBREAK);
        }
    }

    /// The project's sessions as tabs, wrapping, from `x0` across `w`.
    fn layout_tabs(&mut self, doc: &mut Doc, x0: i32, w: i32) {
        let (mut x, mut y, h, gap) = (x0, doc.y, px(TAB_H), px(4));
        let shown = self.shown_term();
        for i in 0..term::count() {
            let Some(t) = term::at(i) else { continue };
            if !self.global && term::group(t) != self.repo {
                continue;
            }
            let d = TabData { label: self.tab_label(t), active: Some(t) == shown, live: term::running(t) };
            let mut tw = text_width(&d.label, FontId::CaptionSemibold) + px(10 + 12 + TAB_CLOSE_W + 6);
            tw = tw.min(w).min(px(240));
            if tw < px(110) && w >= px(110) {
                tw = px(110);
            }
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

    /// The tab's page, `w` wide (C `project_ssh_layout`).
    pub fn layout(&mut self, cx: &Cx, doc: &mut Doc, w: i32) {
        self.attach(cx);
        self.check_scope(cx);
        self.term_rc = RECT::default();
        let registry = offered();
        if !(registry || (self.global && store::supports("ssh_servers"))) {
            let t = theme();
            doc.text(0, w, "The SSH servers are read from Settings, which needs an Admin token. Ask an admin to issue one on the server with npm run create-token -- --label Desktop --permission admin, then connect with it.", FontId::Footnote, t.muted, DT_WORDBREAK);
            return;
        }
        self.load(cx);
        if !registry {
            doc.space(px(16));
            self.layout_list(doc, 0, w);
            return;
        }
        let view = cx.pane().map(|p| p.content_rect()).unwrap_or_default();
        doc.space(px(16));
        let top = doc.y;
        let bottom = (top + (view.bottom - view.top) - top - px(14)).max(top);
        let mut lw = if self.global { px(320) } else { px(LIST_W) };
        if lw > w * 2 / 5 {
            lw = w * 2 / 5;
        }
        let first = doc.count();
        self.layout_list(doc, 0, lw - px(10));
        let list_view = RECT { left: 0, top, right: lw, bottom };
        let (last, list_bottom) = (doc.count(), doc.y);
        doc.region(first, last, &list_view, list_bottom);
        // A rule between the list and the sessions.
        let rule = RECT { left: lw + px(8), top, right: lw + px(9), bottom };
        doc.add(&rule, Paint::Custom(Box::new(paint_rule)));
        let (rx, rw) = (lw + px(18), w - (lw + px(18)));
        doc.y = top;
        let sessions = if self.global { term::count() } else { session_count(&self.repo) };
        if sessions == 0 {
            doc.space(px(40));
            doc.empty_state(
                rx,
                rw,
                '\u{E7F4}',
                "No open sessions",
                Some(
                    "Click a server on the left to open an SSH session here. It connects from this PC straight to the server with your own \
                     OpenSSH client, so your keys, ssh-agent and ~/.ssh/config apply, though a new server\u{2019}s host key is saved without \
                     asking, and password prompts appear in the terminal.",
                ),
            );
        } else {
            self.layout_tabs(doc, rx, rw);
            doc.space(px(8));
            self.term_rc = RECT { left: rx, top: doc.y, right: w, bottom };
        }
        doc.y = bottom;
    }

    /// The shown session's subtitle and buttons, added to the host's (C `project_ssh_header`).
    pub fn header(&mut self, cx: &Cx, info: &mut HeaderInfo) {
        self.attach(cx);
        if !self.current() || !offered() {
            return;
        }
        let Some(t) = self.shown_term() else { return };
        let running = term::running(t);
        let title = term::title(t).filter(|s| !s.is_empty());
        info.subtitle = format!(
            "SSH {} \u{00B7} {}{}",
            term::target(t),
            if running { "connected" } else { "closed" },
            title.map(|s| format!(" \u{00B7} {s}")).unwrap_or_default()
        );
        info.status = if running { "idle" } else { "closed" }.to_string();
        info.buttons.push(HeaderButton {
            glyph: '\u{E72C}',
            action: self.base + A_RECONNECT,
            enabled: !running,
            tip: Some("Connect this session again".into()),
            label: "Reconnect".into(),
            ..Default::default()
        });
        info.buttons.push(HeaderButton {
            glyph: '\u{E711}',
            action: self.base + A_CLOSE,
            enabled: true,
            tip: Some("Close this session".into()),
            ..Default::default()
        });
    }
}
