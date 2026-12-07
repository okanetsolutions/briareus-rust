//! Port of app/stat_components.c and app/stat_components.h: shared Resources drawing (stat tiles, a gauge, a chart)
//! for session and server figures. Inputs are borrowed, except the chart's series, which the chart keeps.
//!
//! These are `Doc` methods (C `doc_stat_tiles(doc, ..)` is `doc.stat_tiles(..)`), defined here beside their painters.

use crate::canvas::{Canvas, font_height, text_width};
use crate::doc::Doc;
use crate::theme::{Color, DT_END_ELLIPSIS, DT_LEFT, DT_RIGHT, DT_SINGLELINE, DT_WORDBREAK, FontId, px, rgb_hex, theme};
use crate::tokens::chart_series_color;
use briareus_core::stats::{StatNumber, StatTile, StatTone, StatsSeries, stats_axis, stats_time, stats_tone};
use windows::Win32::Foundation::RECT;

fn tone_color(fraction: StatNumber) -> Color {
    let t = theme();
    match stats_tone(fraction) {
        StatTone::Ok => t.success,
        StatTone::Warn => t.warning,
        StatTone::Danger => t.danger,
        StatTone::Muted => t.muted,
    }
}

fn paint_gauge(fraction: StatNumber, cv: &mut Canvas, rc: &RECT) {
    let t = theme();
    cv.fill_round_rect(rc, px(2), t.line, t.line);
    let mut fill = *rc;
    fill.right = fill.left + ((rc.right - rc.left) as f64 * fraction.value) as i32;
    if fill.right > fill.left {
        let c = tone_color(fraction);
        cv.fill_round_rect(&fill, px(2), c, c);
    }
}

fn paint_series(s: &StatsSeries, cv: &mut Canvas, rc: &RECT) {
    let t = theme();
    let (left, right, top, bottom) = (rc.left + px(82), rc.right, rc.top, rc.bottom - px(22));
    if right <= left || bottom <= top {
        return;
    }
    let maximum = if s.maximum > 0.0 { s.maximum } else { 1.0 };
    for i in 0..=3 {
        let y = bottom - (bottom - top) * i / 3;
        cv.draw_line(left, y, right, y, t.line);
        let label = stats_axis(s.unit, StatNumber::known(maximum * (i as f64 / 3.0)));
        let mut text = RECT { left: rc.left, top: y - px(7), right: left - px(6), bottom: y + px(9) };
        cv.draw_text(&label, &mut text, FontId::Caption2, t.muted, DT_RIGHT | DT_SINGLELINE);
    }
    let color = rgb_hex(chart_series_color(s.slot));
    let (mut previous, mut old_x, mut old_y) = (false, 0, 0);
    for (i, p) in s.points.iter().enumerate() {
        if !p.number.present {
            previous = false;
            continue;
        }
        if i > 0 && s.gap_ms > 0.0 && p.at_ms - s.points[i - 1].at_ms > s.gap_ms {
            previous = false;
        }
        let share = (p.at_ms - s.first_ms) / (s.last_ms - s.first_ms);
        let x = left + (share * (right - left) as f64) as i32;
        let y = bottom - (p.number.value / maximum * (bottom - top) as f64) as i32;
        if previous {
            cv.draw_thick_line(old_x, old_y, x, y, color, px(2));
        } else {
            cv.draw_line(x, y, x + 1, y, color);
        }
        (previous, old_x, old_y) = (true, x, y);
    }
    let first = stats_time(StatNumber::known(s.first_ms));
    let last = stats_time(StatNumber::known(s.last_ms));
    let mut begin = RECT { left, top: bottom + px(6), right, bottom: rc.bottom };
    let mut end = begin;
    cv.draw_text(&first, &mut begin, FontId::Caption2, t.muted, DT_LEFT | DT_SINGLELINE);
    cv.draw_text(&last, &mut end, FontId::Caption2, t.muted, DT_RIGHT | DT_SINGLELINE);
}

impl Doc {
    /// A quota window's bar (the Mac app's `QuotaBar`): its label and `right` above a 5px track filled to `pct` used,
    /// green, amber from 70% and red from 90%. The item carries "label: right" for find, copy and tests. Advances.
    pub fn quota_bar(&mut self, x: i32, w: i32, label: String, right: String, pct: f64) {
        let h = font_height(FontId::Caption) + px(9);
        let text = format!("{label}: {right}");
        let paint: crate::doc::ItemPaint = Box::new(move |_doc, _item, cv, rc| {
            let t = theme();
            let th = font_height(FontId::Caption);
            let rw = text_width(&right, FontId::Caption) + 2;
            let mut r = RECT { left: (rc.right - rw).max(rc.left), top: rc.top, right: rc.right, bottom: rc.top + th };
            cv.draw_text(&right, &mut r, FontId::Caption, t.muted, DT_RIGHT | DT_SINGLELINE | DT_END_ELLIPSIS);
            let lr = (rc.right - rw - px(8)).max(rc.left);
            let mut l = RECT { left: rc.left, top: rc.top, right: lr, bottom: rc.top + th };
            cv.draw_text(&label, &mut l, FontId::Caption, t.muted, DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS);
            let top = rc.top + th + px(4);
            let track = RECT { left: rc.left, top, right: rc.right, bottom: top + px(5) };
            cv.fill_round_rect(&track, px(3), t.sunken, t.sunken);
            let pct = pct.clamp(0.0, 100.0);
            let mut fill = track;
            fill.right = track.left + ((track.right - track.left) as f64 * pct / 100.0) as i32;
            let c = if pct >= 90.0 {
                t.danger
            } else if pct >= 70.0 {
                t.warn
            } else {
                t.ok
            };
            if fill.right > fill.left {
                cv.fill_round_rect(&fill, px(3), c, c);
            }
        });
        let i = self.custom(x, w, h, paint, 0, 0);
        self.items[i].text = Some(text);
    }

    /// A thin gauge of a fraction (0...1) in its tone; nothing when the fraction is unknown.
    pub fn stat_gauge(&mut self, x: i32, w: i32, fraction: StatNumber) {
        if !fraction.present {
            return;
        }
        self.custom(x, w, px(4), Box::new(move |_, _, cv, rc| paint_gauge(fraction, cv, rc)), 0, 0);
    }

    /// Stat tiles in a grid of 4, 2 or 1 columns as the width allows; the tiles of a row share its height.
    pub fn stat_tiles(&mut self, x: i32, w: i32, tiles: &[StatTile]) {
        let t = theme();
        let cols = if w >= px(640) {
            4
        } else if w >= px(320) {
            2
        } else {
            1
        };
        let (gap, pad) = (px(8), px(12));
        let tw = (w - gap * (cols as i32 - 1)) / cols as i32;
        for row in tiles.chunks(cols) {
            let top = self.y;
            let mut bottom = top;
            let mut boxes = Vec::with_capacity(cols);
            for (k, tile) in row.iter().enumerate() {
                let tx = x + k as i32 * (tw + gap);
                self.y = top;
                let b = self.box_begin(tx, tw, pad, t.raise, t.line, px(12));
                let (ix, iw) = (tx + pad, tw - pad * 2);
                self.text(ix, iw, &tile.label, FontId::Caption, t.muted, DT_SINGLELINE | DT_END_ELLIPSIS);
                self.space(px(4));
                self.text(ix, iw, &tile.value, FontId::Stat, t.ink, DT_SINGLELINE | DT_END_ELLIPSIS);
                self.text(ix, iw, &tile.detail, FontId::Caption, t.muted, DT_WORDBREAK);
                self.space(px(6));
                self.stat_gauge(ix, iw, tile.fraction);
                self.box_end(b, pad);
                boxes.push(b);
                bottom = bottom.max(self.y);
            }
            for b in boxes {
                if let Some(item) = self.item_mut(b) {
                    item.rc.bottom = bottom;
                }
            }
            self.y = bottom + gap;
        }
    }

    /// A boxed chart of a series over time, titled with its latest figure; a note instead while it has fewer than
    /// two points. The chart keeps the series.
    pub fn stats_chart(&mut self, x: i32, w: i32, series: StatsSeries) {
        let t = theme();
        let pad = px(12);
        let b = self.box_begin(x, w, pad, t.raise, t.line, px(12));
        let (ix, iw) = (x + pad, w - pad * 2);
        let title = format!("{} · {} {}", series.title, series.label, stats_axis(series.unit, series.latest));
        self.text(ix, iw, &title, FontId::Subheadline, t.ink, DT_WORDBREAK);
        self.space(px(8));
        if series.valid_count < 2 || series.last_ms <= series.first_ms {
            self.text(ix, iw, "The history fills in as the server samples.", FontId::Footnote, t.muted, DT_WORDBREAK);
        } else {
            self.custom(ix, iw, px(162), Box::new(move |_, _, cv, rc| paint_series(&series, cv, rc)), 0, 0);
        }
        self.box_end(b, pad);
        self.space(px(8));
    }
}
