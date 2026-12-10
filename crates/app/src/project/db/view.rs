//! Port of app/project_db_view.c: the tree of servers, databases and tables, and the grid of the table chosen.

use super::internal::*;
use super::offered;
use crate::ssh_query::SqlTable;
use crate::canvas::{Canvas, text_width};
use crate::doc::{ButtonStyle, Doc, Paint};
use crate::screens::Cx;
use crate::theme::{
    DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_RIGHT, DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK, FontId, blend, px, theme,
};
use std::rc::Rc;
use windows::Win32::Foundation::RECT;

// MARK: - The tree

struct NodeData {
    name: String,
    sub: Option<String>,
    depth: i32,
    glyph: char,
    chevron: bool,
    open: bool,
    selected: bool,
    dim: bool,
}

fn paint_node(d: &NodeData, hovered: bool, cv: &mut Canvas, rc: &RECT) {
    let t = theme();
    if d.selected || hovered {
        cv.fill_round_rect(rc, px(6), t.raise, t.raise);
    }
    let x = rc.left + px(4) + d.depth * px(16);
    let chevron = RECT { left: x, top: rc.top, right: x + px(14), bottom: if d.sub.is_some() { rc.top + px(46) } else { rc.bottom } };
    if d.chevron {
        cv.draw_glyph(if d.open { '\u{E70D}' } else { '\u{E76C}' }, &chevron, FontId::IconSmall, t.muted);
    }
    let icon = RECT { left: chevron.right + px(2), top: chevron.top, right: chevron.right + px(22), bottom: chevron.bottom };
    cv.draw_glyph(d.glyph, &icon, FontId::IconSmall, if d.dim { t.secondary } else { t.accent });
    let tx = icon.right + px(6);
    let right = rc.right - px(8);
    let Some(sub) = &d.sub else {
        let mut r = RECT { left: tx, top: rc.top, right, bottom: rc.bottom };
        let font = if d.selected { FontId::FootnoteSemibold } else { FontId::Footnote };
        cv.draw_text(&d.name, &mut r, font, t.ink, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
        return;
    };
    let top = rc.top + px(5);
    let mut r = RECT { left: tx, top, right, bottom: top + px(20) };
    cv.draw_text(&d.name, &mut r, FontId::Subheadline, if d.dim { t.secondary } else { t.ink }, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
    let mut s = RECT { left: tx, top: top + px(20), right, bottom: top + px(36) };
    cv.draw_text(sub, &mut s, FontId::Caption2, t.muted, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
}

fn add_node(base: i32, doc: &mut Doc, x: i32, w: i32, d: NodeData, action: i32, arg: i64) {
    let h = if d.sub.is_some() { px(46) } else { px(26) };
    let name = d.name.clone();
    let i = doc.custom(x, w, h, Box::new(move |doc, it, cv, rc| paint_node(&d, doc.item_hovered(it), cv, rc)), base + action, arg as isize);
    if let Some(it) = doc.item_mut(i) {
        it.hand = true;
        it.text = Some(name);
    }
}

/// A line under an open node: loading, an error or nothing there, indented to its children.
fn node_note(doc: &mut Doc, x: i32, w: i32, depth: i32, text: &str, error: bool) {
    let t = theme();
    let ix = x + px(4) + depth * px(16) + px(22);
    if error {
        doc.text(ix, w - (ix - x), text, FontId::Caption, t.danger, DT_LEFT | DT_WORDBREAK);
    } else {
        doc.text(ix, w - (ix - x), text, FontId::Caption, t.muted, DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS);
    }
    doc.space(px(4));
}

impl ProjectDb {
    fn layout_tree(&self, doc: &mut Doc, x: i32, w: i32) {
        let t = theme();
        if let Some(error) = &self.error {
            doc.notice(x, w, error);
            doc.space(px(8));
        }
        if !self.loaded {
            doc.loading(x, w, Some("Loading servers\u{2026}"));
            return;
        }
        for (s, n) in self.servers.iter().enumerate() {
            let s = s as i32;
            let user = n.row.get("username").str().unwrap_or("");
            let host = n.row.get("host").str().unwrap_or("");
            let d = NodeData {
                name: server_name(&n.row),
                sub: Some(format!("{}@{}:{}", user, host, server_port(&n.row))),
                depth: 0,
                glyph: '\u{E1D3}',
                chevron: true,
                open: n.open,
                selected: false,
                dim: !n.row.get("hasDbCredentials").bool_is(true),
            };
            add_node(self.base, doc, x, w, d, A_SERVER, pack(s, -1, -1));
            if !n.open {
                continue;
            }
            if n.loading {
                node_note(doc, x, w, 1, "Connecting\u{2026}", false);
            }
            if let Some(error) = &n.error {
                node_note(doc, x, w, 1, error, true);
            }
            if n.loaded && n.dbs.is_empty() {
                node_note(doc, x, w, 1, "No databases.", false);
            }
            for (di, db) in n.dbs.iter().enumerate() {
                let di = di as i32;
                let dd = NodeData {
                    name: db.name.clone(),
                    sub: None,
                    depth: 1,
                    glyph: '\u{E8B7}',
                    chevron: true,
                    open: db.open,
                    selected: false,
                    dim: false,
                };
                add_node(self.base, doc, x, w, dd, A_DB, pack(s, di, -1));
                if !db.open {
                    continue;
                }
                if db.loading {
                    node_note(doc, x, w, 2, "Loading tables\u{2026}", false);
                }
                if let Some(error) = &db.error {
                    node_note(doc, x, w, 2, error, true);
                }
                if db.loaded && db.tables.is_empty() {
                    node_note(doc, x, w, 2, "No tables.", false);
                }
                for (ti, table) in db.tables.iter().enumerate() {
                    let ti = ti as i32;
                    let td = NodeData {
                        name: table.clone(),
                        sub: None,
                        depth: 2,
                        glyph: '\u{E8FD}',
                        chevron: false,
                        open: false,
                        selected: s == self.sel_server && di == self.sel_db && ti == self.sel_table,
                        dim: false,
                    };
                    add_node(self.base, doc, x, w, td, A_TABLE, pack(s, di, ti));
                }
            }
        }
        if self.servers.is_empty() && self.error.is_none() {
            doc.text(
                x + px(6),
                w - px(12),
                "No SSH servers for this project. Register one, with its database login, under \u{2699} Settings.",
                FontId::Footnote,
                t.muted,
                DT_WORDBREAK,
            );
        }
    }

    // MARK: - The grid

    fn measure_columns(&mut self) {
        if self.widths.is_some() || self.grid.cols == 0 {
            return;
        }
        let g = &self.grid;
        let widths = (0..g.cols)
            .map(|c| {
                let mut w = text_width(g.cell(0, c), FontId::CaptionSemibold);
                for r in 1..g.rows {
                    w = w.max(text_width(g.cell(r, c), FontId::Caption));
                    if w >= px(CELL_MAX_W) {
                        break;
                    }
                }
                w.min(px(CELL_MAX_W)) + px(12)
            })
            .collect();
        self.widths = Some(Rc::new(widths));
    }

    fn layout_grid(&mut self, doc: &mut Doc, x: i32, w: i32) {
        let t = theme();
        let table = self
            .db_at(self.sel_server, self.sel_db)
            .and_then(|db| usize::try_from(self.sel_table).ok().and_then(|i| db.tables.get(i)).map(|tb| format!("{}.{}", db.name, tb)));
        let Some(title) = table else {
            doc.space(px(40));
            doc.empty_state(
                x,
                w,
                '\u{E1D3}',
                "No table selected",
                Some(
                    "Click a server on the left to see its databases, a database to see its tables, and a table to see its rows here. \
                     The queries run on the server's own mysql client over SSH from this PC, with the database login stored for the server.",
                ),
            );
            return;
        };
        let top = doc.y;
        doc.text(x, w - px(120), &title, FontId::Headline, t.ink, DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS);
        let after = doc.y;
        doc.y = top;
        let bw = px(96);
        doc.button(x + w - bw, bw, "Reload", ButtonStyle::Bordered, self.base + A_RELOAD, 0, !self.grid_loading);
        if doc.y < after {
            doc.y = after;
        }
        doc.space(px(6));
        if self.grid_loading {
            doc.loading(x, w, Some("Running the query\u{2026}"));
            return;
        }
        if let Some(error) = &self.grid_error {
            doc.notice(x, w, error);
            return;
        }
        let rows = self.grid.rows.saturating_sub(1);
        let count = if rows >= ROW_LIMIT { format!("The first {ROW_LIMIT} rows") } else { format!("{} row{}", rows, if rows == 1 { "" } else { "s" }) };
        doc.text(x, w, &count, FontId::Caption, t.muted, DT_LEFT | DT_SINGLELINE);
        doc.space(px(8));
        if self.grid.rows == 0 {
            return;
        }
        self.measure_columns();
        let Some(widths) = self.widths.clone() else { return };
        for r in 0..self.grid.rows {
            let grid = self.grid.clone();
            let widths = widths.clone();
            let i = doc.custom(x, w, px(24), Box::new(move |_doc, _it, cv, rc| paint_grid_row(&grid, &widths, r, cv, rc)), 0, 0);
            if let Some(it) = doc.item_mut(i) {
                let cells: Vec<&str> = (0..self.grid.cols).map(|c| self.grid.cell(r, c)).collect();
                it.text = Some(cells.join("\t"));
            }
        }
    }

    /// C `project_db_layout`.
    pub(crate) fn layout_tab(&mut self, cx: &Cx, doc: &mut Doc, w: i32) {
        if !offered() {
            doc.text(
                0,
                w,
                "The SSH servers and their database logins are read from Settings, which needs an Admin token on a server that stores database logins. \
                 Ask an admin to issue one on the server with npm run create-token -- --label Desktop --permission admin, then connect with it.",
                FontId::Footnote,
                theme().muted,
                DT_WORDBREAK,
            );
            return;
        }
        self.load(cx);
        // The tabs stay at the top; beneath them the tree and the grid scroll apart: the grid with the page, the tree on
        // its own inside a window the view's height, as the Files tab's tree does.
        let count = doc.count();
        let y = doc.y;
        doc.pin(count, y);
        let view = cx.pane().map(|p| p.content_rect()).unwrap_or_default();
        let top = doc.y;
        let room = ((view.bottom - view.top) - top - px(14)).max(0);
        let lw = px(LIST_W).min(w / 3);
        let tree_first = doc.count();
        self.layout_tree(doc, 0, lw);
        // An unpainted spacer keeps the tree's window the view's height when the tree is shorter. It takes the unclamped
        // room, so in a short pane the group never outgrows its window; the px(240) minimum applies to the page alone.
        let spacer = RECT { left: lw + px(8), top, right: lw + px(9), bottom: top + room };
        doc.add(&spacer, Paint::None);
        let tree_last = doc.count();
        doc.y = top;
        let rx = lw + px(18);
        let rw = w - rx;
        self.layout_grid(doc, rx, rw);
        let least = room.max(px(240));
        if doc.y < top + least {
            doc.y = top + least;
        }
        // A rule between the tree and the grid, outside the tree's group so it does not scroll with the tree: it spans
        // the whole page and paints only the tree's window.
        let rule = RECT { left: lw + px(8), top, right: lw + px(9), bottom: doc.y };
        doc.add(&rule, Paint::Custom(Box::new(paint_rule)));
        let limit = doc.y;
        doc.sticky(tree_first, tree_last, limit);
    }
}

/// The rule beside the tree spans the tree's window, wherever the page and the tree have scrolled it.
fn paint_rule(doc: &Doc, it: &crate::doc::Item, cv: &mut Canvas, rc: &RECT) {
    let dy = rc.top - it.rc.top;
    let view = doc.sticky_view();
    let r = RECT { left: rc.left, top: view.top + dy, right: rc.right, bottom: view.bottom + dy };
    cv.fill_rect(&r, theme().line);
}

fn paint_grid_row(grid: &SqlTable, widths: &[i32], row: usize, cv: &mut Canvas, rc: &RECT) {
    let t = theme();
    if row >= grid.rows {
        return;
    }
    let header = row == 0;
    if header {
        cv.fill_rect(rc, t.raise);
    } else if row % 2 == 0 {
        cv.fill_rect(rc, blend(t.raise, t.canvas, 0.35));
    }
    cv.clip(rc);
    let mut x = rc.left;
    // The row's number first, as DBeaver's grid shows it.
    let nw = px(44);
    if !header {
        let mut nr = RECT { left: x, top: rc.top, right: x + nw - px(8), bottom: rc.bottom };
        cv.draw_text(&row.to_string(), &mut nr, FontId::Caption, t.muted, DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
    }
    x += nw;
    for (c, &cw) in widths.iter().enumerate().take(grid.cols) {
        if x >= rc.right {
            break;
        }
        let line = RECT { left: x, top: rc.top, right: x + 1, bottom: rc.bottom };
        cv.fill_rect(&line, t.line);
        let mut r = RECT { left: x + px(6), top: rc.top, right: x + cw - px(6), bottom: rc.bottom };
        let v = grid.cell(row, c);
        let null = !header && v == "NULL";
        let font = if header { FontId::CaptionSemibold } else { FontId::Caption };
        let color = if header { t.ink } else if null { t.muted } else { t.text };
        cv.draw_text(v, &mut r, font, color, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX);
        x += cw;
    }
    cv.unclip();
    let bottom = RECT { left: rc.left, top: rc.bottom - 1, right: rc.right, bottom: rc.bottom };
    cv.fill_rect(&bottom, t.line);
}
