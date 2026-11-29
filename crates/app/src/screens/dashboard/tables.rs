//! Port of app/screen_dashboard_tables.c: the breakdown tables, each row painted whole.

use super::breakdown::{cost_or_dash, count_of, duration_or_dash, num, tokens_text};
use crate::canvas::{Canvas, font_height, text_width};
use crate::doc::{Doc, Item};
use crate::theme::{
    Color, DT_END_ELLIPSIS, DT_LEFT, DT_RIGHT, DT_SINGLELINE, DT_VCENTER, FontId, TextFlags, blend, px, theme,
};
use briareus_core::json::Json;
use windows::Win32::Foundation::RECT;

/// One row of a table, painted whole: the cells in their columns, a swatch before the first, and in the project table
/// a bar of its share of the busiest project before the total.
#[derive(Clone, Debug, Default)]
pub(crate) struct RowData {
    pub(crate) x: Vec<i32>,
    pub(crate) w: Vec<i32>,
    pub(crate) align: Vec<TextFlags>,
    pub(crate) cell: Vec<String>,
    pub(crate) color: Vec<Color>,
    pub(crate) font: Vec<FontId>,
    /// A second line under the first cell (the session table's repository).
    pub(crate) sub: Option<String>,
    pub(crate) swatch: Option<Color>,
    pub(crate) bar_col: Option<usize>,
    pub(crate) bar: f64,
    pub(crate) bar_color: Color,
    pub(crate) head: bool,
    pub(crate) on: bool,
}

/// A table being built: its heads, then rows of owned cells, laid out once every width is known.
pub(crate) struct Table {
    pub(crate) head: Vec<&'static str>,
    pub(crate) align: Vec<TextFlags>,
    /// A share of the width in %, else 0.
    pub(crate) fixed: Vec<i32>,
    pub(crate) rows: Vec<RowData>,
    pub(crate) head_font: FontId,
    pub(crate) head_color: Color,
    pub(crate) row_h: i32,
    /// The column that takes what the others leave.
    pub(crate) flex: usize,
}

fn paint_row(doc: &Doc, it: &Item, cv: &mut Canvas, rc: &RECT, d: &RowData) {
    let t = theme();
    let hovered = it.action != 0 && doc.item_hovered(it);
    if d.on || hovered {
        cv.fill_rect(rc, if d.on { t.sunken } else { blend(t.sunken, t.raise, 0.6) });
    }
    if !d.head {
        cv.draw_line(rc.left, rc.top, rc.right, rc.top, t.line);
    }
    let line = font_height(d.font[0]);
    for i in 0..d.cell.len() {
        let mut c = RECT { left: rc.left + d.x[i], top: rc.top, right: rc.left + d.x[i] + d.w[i], bottom: rc.bottom };
        if i == 0
            && let Some(swatch) = d.swatch
        {
            let s = px(8);
            let cy = (rc.top + rc.bottom) / 2;
            let sw = RECT { left: c.left, top: cy - s / 2, right: c.left + s, bottom: cy - s / 2 + s };
            cv.fill_round_rect(&sw, px(2), swatch, swatch);
            c.left += s + px(8);
        }
        if d.bar_col == Some(i) {
            // `flex items-center gap-2`: the track takes what the number leaves.
            let nw = text_width(&d.cell[i], d.font[i]);
            let mut tr = RECT { left: c.right - nw, ..c };
            cv.draw_text(&d.cell[i], &mut tr, d.font[i], d.color[i], DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
            let cy = (rc.top + rc.bottom) / 2;
            let th = px(6);
            let track = RECT { left: c.left, top: cy - th / 2, right: c.right - nw - px(8), bottom: cy - th / 2 + th };
            if track.right - track.left > th {
                cv.fill_round_rect(&track, th / 2, t.sunken, t.sunken);
                let fw = ((track.right - track.left) as f64 * d.bar + 0.5) as i32;
                if fw > 0 {
                    let fill = RECT { right: track.left + fw.max(th), ..track };
                    cv.fill_round_rect(&fill, th / 2, d.bar_color, d.bar_color);
                }
            }
            continue;
        }
        if i == 0
            && let Some(sub) = &d.sub
        {
            let sub_h = font_height(FontId::Caption);
            let total = line + px(2) + sub_h;
            let top = (rc.top + rc.bottom - total) / 2;
            let mut a = RECT { left: c.left, top, right: c.right, bottom: top + line };
            cv.draw_text(&d.cell[i], &mut a, d.font[i], d.color[i], DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS);
            let mut b = RECT { left: c.left, top: a.bottom + px(2), right: c.right, bottom: a.bottom + px(2) + sub_h };
            cv.draw_text(sub, &mut b, FontId::Caption, t.muted, DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS);
            continue;
        }
        cv.draw_text(&d.cell[i], &mut c, d.font[i], d.color[i], d.align[i] | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
    }
}

fn add_row(doc: &mut Doc, x: i32, w: i32, h: i32, d: RowData, action: i32, arg: isize) {
    doc.custom(x, w, h, Box::new(move |doc, it, cv, rc| paint_row(doc, it, cv, rc, &d)), action, arg);
}

impl Table {
    /// C `screen_dashboard_table_init`.
    pub(crate) fn new(heads: &[&'static str], aligns: &[TextFlags]) -> Table {
        Table {
            head: heads.to_vec(),
            align: aligns.to_vec(),
            fixed: vec![0; heads.len()],
            rows: Vec::new(),
            head_font: FontId::Caption2,
            head_color: theme().muted,
            row_h: px(30),
            flex: 0,
        }
    }

    fn n(&self) -> usize {
        self.head.len()
    }

    /// A new row with every cell in the body type; the caller sets the cells (C `screen_dashboard_table_row`).
    pub(crate) fn row(&mut self) -> &mut RowData {
        let n = self.n();
        self.rows.push(RowData {
            x: vec![0; n],
            w: vec![0; n],
            align: self.align.clone(),
            cell: vec![String::new(); n],
            color: vec![theme().ink; n],
            font: vec![FontId::Footnote; n],
            ..Default::default()
        });
        self.rows.last_mut().expect("a row was just pushed")
    }

    /// Lays the table out at the cursor: each column as wide as its widest cell, the flexible one taking the rest
    /// (C `screen_dashboard_table_emit`). `actions` and `args` are per row.
    pub(crate) fn emit(self, doc: &mut Doc, x: i32, w: i32, actions: &[i32], args: &[isize]) {
        let n = self.n();
        let gap = px(12);
        let mut width = vec![0; n];
        for i in 0..n {
            if self.fixed[i] != 0 {
                width[i] = w * self.fixed[i] / 100;
                continue;
            }
            if i == self.flex {
                continue;
            }
            let head = text_width(self.head[i], self.head_font);
            width[i] = self.rows.iter().map(|r| text_width(&r.cell[i], r.font[i])).fold(head, i32::max);
        }
        let used: i32 = (0..n).map(|i| width[i] + if i + 1 < n { gap } else { 0 }).sum();
        width[self.flex] = (w - used).max(px(80));
        let mut xs = vec![0; n];
        let mut cx = 0;
        for i in 0..n {
            xs[i] = cx;
            cx += width[i] + gap;
        }
        let head = RowData {
            x: xs.clone(),
            w: width.clone(),
            align: self.align.clone(),
            cell: self.head.iter().map(|h| h.to_string()).collect(),
            color: vec![self.head_color; n],
            font: vec![self.head_font; n],
            head: true,
            ..Default::default()
        };
        add_row(doc, x, w, font_height(self.head_font) + px(10), head, 0, 0);
        let row_h = self.row_h;
        for (r, mut d) in self.rows.into_iter().enumerate() {
            d.x = xs.clone();
            d.w = width.clone();
            let action = actions.get(r).copied().unwrap_or(0);
            add_row(doc, x, w, row_h, d, action, args.get(r).copied().unwrap_or(0));
        }
    }
}

/// The columns every breakdown ends with: sessions, turns, tokens in / out, (total,) time and cost
/// (C `screen_dashboard_usage_cells`).
pub(crate) fn usage_cells(d: &mut RowData, from: usize, u: &Json, total: bool) {
    d.cell[from] = count_of(u, "sessions").to_string();
    d.cell[from + 1] = count_of(u, "turns").to_string();
    d.cell[from + 2] = format!("{} / {}", tokens_text(num(u, "inputTokens")), tokens_text(num(u, "outputTokens")));
    let mut k = from + 3;
    if total {
        d.cell[k] = tokens_text(num(u, "totalTokens"));
        k += 1;
    }
    d.cell[k] = duration_or_dash(num(u, "durationMs"));
    d.cell[k + 1] = cost_or_dash(u);
}
