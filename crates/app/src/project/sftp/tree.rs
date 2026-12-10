//! The session on show: its status line, its connecting and failed states, and the tree of the server's folders; and
//! the tab's layout (port of app/project_sftp_tree.c).

use super::connections::{paint_columns, paint_row, paint_rule, twisty_left};
use super::internal::*;
use super::{ProjectSftp, offered};
use crate::canvas::{Canvas, text_width};
use crate::doc::{ButtonStyle, Doc, Item, Paint};
use crate::screens::Cx;
use crate::sftp_session::{self as sftp, SessionId, SftpNode, SftpSession, SftpState};
use crate::theme::{
    Color, DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_RIGHT, DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK, FontId, px, theme,
};
use briareus_core::sftp::sftp_format_size;
use windows::Win32::Foundation::RECT;

/// One line over the tree, always there so the rows do not move: what runs now, how the last transfer or change went
/// (with "Show in folder" after a download), else how to move files.
struct StatusData {
    text: String,
    glyph: Option<char>,
    color: Color,
    show: bool,
}

fn paint_status(d: &StatusData, doc: &Doc, it: &Item, cv: &mut Canvas, rc: &RECT) {
    let t = theme();
    let mut right = rc.right - px(4);
    if d.show {
        let link = "Show in folder";
        let lw = text_width(link, FontId::CaptionSemibold);
        let mut lr = RECT { left: right - lw, top: rc.top, right, bottom: rc.bottom };
        let color = if doc.item_hovered(it) { t.ink } else { t.accent };
        cv.draw_text(link, &mut lr, FontId::CaptionSemibold, color, DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
        right = right - lw - px(16);
    }
    let g = RECT { left: rc.left, top: rc.top, right: rc.left + px(18), bottom: rc.bottom };
    if let Some(glyph) = d.glyph {
        cv.draw_glyph(glyph, &g, FontId::IconSmall, d.color);
    }
    let left = if d.glyph.is_some() { g.right + px(6) } else { rc.left + px(6) };
    let mut tr = RECT { left, top: rc.top, right, bottom: rc.bottom };
    cv.draw_text(&d.text, &mut tr, FontId::Caption, d.color, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
}

impl ProjectSftp {
    /// Forgets the tree's rows as last laid out (C `project_sftp_forget_rows`).
    pub(crate) fn forget_rows(&mut self) {
        self.laid.clear();
    }

    /// A folder's open entries under it, depth first.
    fn layout_node(&mut self, s: &SftpSession, doc: &mut Doc, x: i32, w: i32, n: &SftpNode, depth: i32) {
        let t = theme();
        let folder = n.dir || (n.link && (!n.loaded || !n.kids.is_empty()));
        let d = RowData {
            name: n.name.clone(),
            depth,
            folder,
            open: folder && n.expanded,
            link: n.link,
            selected: s.selected() == Some(n.path.as_str()),
            home: s.home() == Some(n.path.as_str()),
            size: (!folder).then(|| sftp_format_size(n.size)),
            when: n.when.clone(),
        };
        let top = doc.y;
        let index = self.laid.len();
        self.laid.push(LaidRow { path: n.path.clone(), top, bottom: top + px(ROW_H) });
        let name = d.name.clone();
        let item = doc.custom(x, w, px(ROW_H), Box::new(move |doc, it, cv, rc| paint_row(&d, doc, it, cv, rc)), self.base + A_ROW, index as isize);
        if let Some(it) = doc.item_mut(item) {
            // What find, copy and tests see.
            it.text = Some(name);
        }
        if folder {
            // The twisty opens and closes without selecting.
            let left = twisty_left(&RECT { left: x, top, right: x + w, bottom: top }, depth);
            let tw = RECT { left: left - px(4), top, right: left + px(18), bottom: top + px(ROW_H) };
            let ti = doc.add(&tw, Paint::None);
            if let Some(it) = doc.item_mut(ti) {
                it.action = self.base + A_TWISTY;
                it.arg = index as isize;
                it.hand = true;
            }
        }
        if !folder || !n.expanded {
            return;
        }
        let inner = x + (depth + 1) * px(INDENT) + px(28);
        if n.loading && n.kids.is_empty() {
            doc.text(inner, w - (inner - x), "Loading\u{2026}", FontId::Caption, t.muted, DT_SINGLELINE);
            doc.space(px(4));
        }
        if let Some(error) = &n.error {
            doc.text(inner, w - (inner - x), error, FontId::Caption, t.danger, DT_WORDBREAK);
            doc.space(px(4));
        } else if n.loaded && !n.loading && n.kids.is_empty() {
            doc.text(inner, w - (inner - x), "Empty folder", FontId::Caption, t.tertiary, DT_SINGLELINE);
            doc.space(px(4));
        }
        for k in &n.kids {
            self.layout_node(s, doc, x, w, k, depth + 1);
        }
    }

    fn layout_status(&mut self, s: SessionId, doc: &mut Doc, x: i32, w: i32) {
        let t = theme();
        let d = if let Some((busy, queued)) = sftp::busy(s) {
            let text = if queued > 0 { format!("{busy} \u{00B7} {queued} more waiting") } else { busy };
            StatusData { text, glyph: Some('\u{E895}'), color: t.accent, show: false }
        } else if let Some((status, failed)) = sftp::status(s) {
            // Several complaints share the line.
            let show = !failed && sftp::last_download(s).is_some() && status.starts_with("Downloaded ");
            StatusData {
                text: status.replace('\n', " \u{00B7} "),
                glyph: Some(if failed { '\u{E783}' } else { '\u{E73E}' }),
                color: if failed { t.danger } else { t.secondary },
                show,
            }
        } else {
            let text = if sftp::state(s) == SftpState::Ready {
                "Drop files or folders from Explorer onto a folder to upload them there; double-click a file to download it; right-click for more."
            } else {
                "Not connected."
            };
            StatusData { text: text.into(), glyph: None, color: t.tertiary, show: false }
        };
        let action = if d.show { self.base + A_SHOW_DOWNLOAD } else { 0 };
        let text = d.text.clone();
        let i = doc.custom(x, w, px(24), Box::new(move |doc, it, cv, rc| paint_status(&d, doc, it, cv, rc)), action, 0);
        if let Some(it) = doc.item_mut(i) {
            it.text = Some(text);
        }
        doc.space(px(4));
    }

    fn layout_session(&mut self, s: SessionId, doc: &mut Doc, x: i32, w: i32) {
        let t = theme();
        let state = sftp::state(s);
        if state != SftpState::Connecting {
            self.layout_status(s, doc, x, w);
        }
        if state == SftpState::Connecting {
            doc.space(px(30));
            doc.loading(x, w, Some(&format!("Connecting to {}\u{2026}", sftp::target(s))));
            doc.space(px(8));
            let note = "A new server\u{2019}s host key is saved automatically. A password, or a jump host to trust, is asked for in a window of its own.";
            doc.text(x, w, note, FontId::Caption, t.muted, DT_CENTER | DT_WORDBREAK);
            return;
        }
        if sftp::with_session(s, |s| s.root().is_none()).unwrap_or(true) {
            let log = sftp::with_session(s, SftpSession::connect_log).flatten();
            let message = format!("Could not connect to {}.{}", sftp::target(s), log.map(|l| format!("\n{l}")).unwrap_or_default());
            doc.notice(x, w, &message);
            doc.space(px(8));
            doc.button(x, 0, "Connect again", ButtonStyle::Bordered, self.base + A_RECONNECT, 0, true);
            return;
        }
        if state == SftpState::Closed {
            doc.text(x, w, "The session is closed; Reconnect opens it again.", FontId::Caption, t.muted, DT_WORDBREAK);
            doc.space(px(6));
        }
        doc.custom(x, w, px(22), Box::new(paint_columns), 0, 0);
        doc.rule(x, w);
        doc.space(px(2));
        sftp::with_session(s, |session| {
            if let Some(root) = session.root() {
                self.layout_node(session, doc, x, w, root, 0);
            }
        });
        doc.space(px(10));
    }

    /// Lays the tab out `w` wide at the doc's cursor (C `project_sftp_layout`).
    pub fn layout(&mut self, cx: &Cx, doc: &mut Doc, w: i32) {
        self.attach(cx);
        self.forget_rows();
        let t = theme();
        if !offered() {
            let text = "The SSH servers are read from Settings, which needs an Admin token. Ask an admin to issue one on the server with npm run create-token -- --label Desktop --permission admin, then connect with it.";
            doc.text(0, w, text, FontId::Footnote, t.muted, DT_WORDBREAK);
            return;
        }
        self.load(cx);
        let view = cx.pane().map(|p| p.content_rect()).unwrap_or_default();
        let top = doc.y;
        let mut bottom = top + (view.bottom - view.top) - top - px(14);
        if bottom < top + px(240) {
            bottom = top + px(240);
        }
        let lw = px(LIST_W).min(w / 3);
        self.layout_list(doc, 0, lw);
        let list_bottom = doc.y;
        let (rx, rw) = (lw + px(18), w - lw - px(18));
        doc.y = top;
        match self.shown() {
            None => {
                doc.space(px(40));
                let detail = "Click a server on the left to browse its files here, and upload and download them. It connects from this PC straight to the server with your own OpenSSH client, so your keys, ssh-agent and ~/.ssh/config apply, though a new server\u{2019}s host key is saved without asking; passwords are asked for in a window.";
                doc.empty_state(rx, rw, '\u{E8B7}', "No open sessions", Some(detail));
            }
            Some(s) => {
                self.layout_tabs(doc, rx, rw);
                doc.space(px(10));
                self.layout_session(s, doc, rx, rw);
            }
        }
        bottom = bottom.max(doc.y);
        // A rule between the list and the sessions.
        let rule = RECT { left: lw + px(8), top, right: lw + px(9), bottom };
        doc.add(&rule, Paint::Custom(Box::new(paint_rule)));
        doc.y = bottom.max(list_bottom);
    }
}
