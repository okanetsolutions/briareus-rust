//! Port of app/screen_dashboard_charts.c: the bucket bars and the share rings.

use super::breakdown::{bucket_name, cost_text, count_of, num, plural, tokens_text};
use super::internal::{ACT_BAR, Ring, SERIES_SLOTS};
use crate::canvas::{Canvas, font_height};
use crate::doc::{Doc, Item, Paint};
use crate::theme::{
    Color, DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_NOCLIP, DT_RIGHT, DT_SINGLELINE, DT_TOP, DT_VCENTER, FontId, blend, px,
    rgb_hex, theme,
};
use crate::tokens::chart_series_color;
use briareus_core::json::Json;
use windows::Win32::Foundation::RECT;

// MARK: - Bars

/// One column of a chart; hovering it names its bucket in the chart's heading, as the web's title tooltip does.
struct BarData {
    chart: i32,
    value: f64,
    max: f64,
    tip: String,
}

fn paint_bar(doc: &Doc, it: &Item, cv: &mut Canvas, rc: &RECT) {
    let Some(d) = it.data.as_ref().and_then(|d| d.downcast_ref::<BarData>()) else { return };
    let t = theme();
    let hovered = doc.item_hovered(it);
    if hovered {
        cv.fill_rect(rc, blend(t.ink, t.raise, 0.04));
    }
    if d.value <= 0.0 || d.max <= 0.0 {
        return;
    }
    let full = rc.bottom - rc.top;
    let h = ((d.value / d.max * full as f64 + 0.5) as i32).max(px(3));
    let bar = RECT { top: rc.bottom - h, ..*rc };
    let color = if hovered { t.accent } else { blend(t.accent, t.raise, 0.75) };
    let r = px(4);
    if rc.right - rc.left < r * 2 || h < r * 2 {
        cv.fill_rect(&bar, color);
        return;
    }
    cv.fill_round_rect(&bar, r, color, color);
    // `rounded-t-[4px]`: only the top is rounded.
    let square = RECT { top: bar.top + r, ..bar };
    cv.fill_rect(&square, color);
}

fn paint_chart_title(doc: &Doc, cv: &mut Canvas, rc: &RECT, chart: i32, title: &str) {
    let t = theme();
    let mut tr = *rc;
    cv.draw_text(title, &mut tr, FontId::Caption, t.muted, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
    let hovered = doc.hover.and_then(|h| doc.item(h)).and_then(|h| h.data.as_ref()).and_then(|d| d.downcast_ref::<BarData>());
    if let Some(bar) = hovered.filter(|b| b.chart == chart) {
        let mut r = *rc;
        cv.draw_text(&bar.tip, &mut r, FontId::Caption, t.ink, DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
    }
}

fn paint_axis_label(_doc: &Doc, it: &Item, cv: &mut Canvas, rc: &RECT) {
    let mut tr = *rc;
    let text = it.text.as_deref().unwrap_or("");
    cv.draw_text(text, &mut tr, FontId::Caption2, theme().muted, DT_LEFT | DT_TOP | DT_SINGLELINE | DT_NOCLIP);
}

/// bucketChart: one bar per bucket the server's calendar has reached, `metric` high. False when there is nothing to
/// plot (C `screen_dashboard_chart`).
pub(crate) fn chart(doc: &mut Doc, x: i32, w: i32, u: &Json, chart_id: i32, metric: &str, title: &str) -> bool {
    let t = theme();
    let buckets = u.get("buckets");
    let month = u.get("unit").str() == Some("month");
    // The server's today, as far as a bucket's key goes: a month's "2026-08", a day's "2026-08-03".
    let ahead: String = u.get("today").str().map_or(String::new(), |today| today.chars().take(if month { 7 } else { 15 }).collect());
    let reached = |b: &Json| match b.get("date").str() {
        Some(date) if !ahead.is_empty() => date <= ahead.as_str(),
        _ => true,
    };
    let shown: Vec<&Json> = buckets.items().iter().filter(|b| reached(b)).collect();
    let n = buckets.count();
    let visible = shown.len();
    let max = shown.iter().map(|b| num(b, metric)).fold(0.0, f64::max);
    if visible == 0 || max <= 0.0 {
        return false;
    }
    doc.space(px(12));
    let pad = px(12);
    let (ix, iw) = (x + px(14), w - px(28));
    let bx = doc.box_begin(x, w, pad, t.raise, t.line, px(12));
    let title = title.to_string();
    doc.custom(
        ix,
        iw,
        font_height(FontId::Caption) + px(2),
        Box::new(move |doc, _, cv, rc| paint_chart_title(doc, cv, rc, chart_id, &title)),
        0,
        0,
    );
    doc.space(px(10));
    let gap = px(2);
    let plot = px(112);
    let top = doc.y;
    let every = if month { if n > 12 { 3 } else { 1 } } else { 7 };
    let bw = (iw - gap * (visible as i32 - 1)) as f64 / visible as f64;
    let label_y = top + plot + px(4);
    let label_w = px(70);
    let label_h = font_height(FontId::Caption2);
    for (k, b) in shown.into_iter().enumerate() {
        let date = b.get("date").str();
        let left = ix + (k as f64 * (bw + gap as f64)) as i32;
        let mut right = ix + (k as f64 * (bw + gap as f64) + bw) as i32;
        if right <= left {
            right = left + 1;
        }
        let name = bucket_name(date, month);
        let turns = count_of(b, "turns");
        let mut tip = format!("{name}: ");
        if turns == 0 {
            tip.push_str("no usage");
        } else {
            tip.push_str(&format!("{} tok \u{B7} {} turn{}", tokens_text(num(b, "totalTokens")), turns, plural(turns)));
            if let Some(cost) = cost_text(b) {
                tip.push_str(&format!(" \u{B7} {cost}"));
            }
        }
        let data = BarData { chart: chart_id, value: num(b, metric), max, tip };
        let rc = RECT { left, top, right, bottom: top + plot };
        let bi = doc.add(&rc, Paint::Custom(Box::new(paint_bar)));
        if let Some(it) = doc.item_mut(bi) {
            it.data = Some(Box::new(data));
            it.action = ACT_BAR;
        }
        // A label under every nth column, and none that would run off the right edge.
        if k % every == 0 && (k == 0 || ix + iw - left >= label_w) {
            let lr = RECT { left, top: label_y, right: (left + label_w).min(ix + iw), bottom: label_y + label_h };
            let li = doc.add(&lr, Paint::Custom(Box::new(paint_axis_label)));
            if let Some(it) = doc.item_mut(li) {
                it.text = Some(name);
            }
        }
    }
    doc.y = label_y + label_h;
    doc.box_end(bx, pad);
    true
}

fn series_color(i: usize) -> Color {
    rgb_hex(chart_series_color(i as i32))
}

/// The ring of a breakdown and each row's colour (None for none); the bool is whether there is a ring at all
/// (C `screen_dashboard_share_series`).
pub(crate) fn share_series(rows: &Json) -> (bool, Ring, Vec<Option<Color>>) {
    let n = rows.count();
    let mut colors = vec![None; n];
    let mut ring = Ring::default();
    let total: f64 = (0..n).map(|i| num(rows.at(i), "totalTokens")).sum();
    if total <= 0.0 {
        return (false, ring, colors);
    }
    let mut spent = 0;
    let mut tail = 0.0;
    for (i, color) in colors.iter_mut().enumerate() {
        let t = num(rows.at(i), "totalTokens");
        if t <= 0.0 {
            continue;
        }
        if spent < SERIES_SLOTS {
            *color = Some(series_color(spent));
            ring.share[spent] = t / total;
            ring.color[spent] = series_color(spent);
        } else {
            *color = Some(series_color(SERIES_SLOTS));
            tail += t;
        }
        spent += 1;
    }
    ring.count = spent.min(SERIES_SLOTS);
    if tail > 0.0 {
        ring.share[ring.count] = tail / total;
        ring.color[ring.count] = series_color(SERIES_SLOTS);
        ring.count += 1;
    }
    if ring.count < 3 {
        return (false, ring, vec![None; n]);
    }
    (true, ring, colors)
}

fn paint_ring(cv: &mut Canvas, rc: &RECT, ring: &Ring) {
    // The web's 100-unit viewBox: radius 40, stroke 13, a 2-unit gap of surface between the arcs, starting at twelve.
    let size = rc.right - rc.left;
    let (cx, cy) = (rc.left + size / 2, rc.top + size / 2);
    let scale = size as f64 / 100.0;
    let gap = 2.0 / (2.0 * std::f64::consts::PI * 40.0) * 360.0;
    let r = (40.0 * scale + 0.5) as i32;
    let stroke = (13.0 * scale + 0.5) as i32;
    let mut at = 0.0;
    for i in 0..ring.count {
        let sweep = ring.share[i] * 360.0 - gap;
        cv.stroke_arc(cx, cy, r, ring.color[i], stroke, -90.0 + at * 360.0, sweep.max(0.0));
        at += ring.share[i];
    }
}

/// The ring and its caption, `132px` square; advances (C `screen_dashboard_ring_at`).
pub(crate) fn ring_at(doc: &mut Doc, x: i32, ring: &Ring) {
    let size = px(132);
    let ring = *ring;
    doc.custom(x, size, size, Box::new(move |_, _, cv, rc| paint_ring(cv, rc, &ring)), 0, 0);
    doc.space(px(6));
    doc.text(x, size, "share of tokens", FontId::Caption2, theme().muted, DT_CENTER | DT_SINGLELINE);
}
