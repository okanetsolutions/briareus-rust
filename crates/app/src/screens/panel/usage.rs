//! Port of app/screen_panel_usage.c: the panel's context usage, what the session consumed, and the compaction
//! controls (the dashboard's `usageSection`).

use super::internal::{ACT_AUTO_COMPACT, ACT_CLEAR, ACT_COMPACT, ACT_INSTRUCTIONS, PanelScreen};
use crate::canvas::text_width;
use crate::doc::{ButtonSpec, ButtonStyle, Doc, ItemPaint, Paint};
use crate::store;
use crate::theme::{
    Color, DT_END_ELLIPSIS, DT_LEFT, DT_RIGHT, DT_SINGLELINE, DT_VCENTER, FontId, format_duration_ms, format_event_time,
    format_tokens, px, rgb_hex, theme,
};
use crate::tokens::{CONTEXT_DARK, CONTEXT_LIGHT, context_color as palette_color};
use briareus_core::json::Json;
use briareus_core::models::{Session, board_date_parse};
use briareus_core::strutil;
use windows::Win32::Foundation::RECT;

/// The bar's colours, keyed on the category names claude's /context report uses (briareus_tokens.h), dark or light as
/// the app is: deferred and buffer rows a dim step above free space, which is the track's own line colour.
fn context_color(name: Option<&str>) -> Color {
    let folded = strutil::fold(name.unwrap_or(""));
    let palette = if theme().dark { &CONTEXT_DARK } else { &CONTEXT_LIGHT };
    rgb_hex(palette_color(palette, Some(&folded)))
}

/// `flex h-1.5 overflow-hidden rounded-full bg-sunken`, one segment per category.
fn paint_bar(colors: Vec<Color>, pct: Vec<f64>) -> ItemPaint {
    Box::new(move |_doc, _it, cv, rc| {
        let h = rc.bottom - rc.top;
        let w = (rc.right - rc.left) as f64;
        cv.clip_round(rc, h / 2);
        cv.fill_rect(rc, theme().sunken);
        let mut x = rc.left as f64;
        for (color, pct) in colors.iter().zip(&pct) {
            let next = x + w * pct.clamp(0.0, 100.0) / 100.0;
            let seg = RECT { left: (x + 0.5) as i32, top: rc.top, right: (next + 0.5) as i32, bottom: rc.bottom };
            if seg.right > seg.left {
                cv.fill_rect(&seg, *color);
            }
            x = next;
        }
        cv.unclip();
    })
}

/// `<input type="checkbox" class="accent-accent">`, checked while the item's arg is non-zero.
fn paint_checkbox() -> Paint {
    Paint::Custom(Box::new(|_doc, it, cv, rc| {
        let t = theme();
        let on = it.arg != 0;
        cv.fill_round_rect(rc, px(3), if on { t.accent } else { t.field }, if on { t.accent } else { t.line_strong });
        if on {
            cv.draw_check_mark(rc, t.on_accent);
        }
    }))
}

fn paint_swatch(color: Color) -> Paint {
    Paint::Custom(Box::new(move |_doc, _it, cv, rc| cv.fill_round_rect(rc, px(3), color, color)))
}

/// `flex justify-between text-[12px] text-muted`: the label, and the value in ink at the right.
fn usage_row(doc: &mut Doc, w: i32, label: &str, value: &str) {
    let t = theme();
    let (y, h) = (doc.y, px(18));
    let vw = text_width(value, FontId::Caption) + 2;
    let vr = RECT { left: w - vw, top: y, right: w, bottom: y + h };
    let lr = RECT { left: 0, top: y, right: w - vw - px(6), bottom: y + h };
    doc.text_at(&lr, label, FontId::Caption, t.muted, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
    doc.text_at(&vr, value, FontId::Caption, t.ink, DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
    doc.y = y + h + px(2);
}

fn num_at(object: &Json, key: &str) -> Option<f64> {
    object.get(key).num()
}

/// What the session spent with everything it ordered, or its own figures from a server without `usage`.
fn usage_of(raw: &Json) -> &Json {
    let u = raw.get("usage");
    if u.is_object() { u } else { raw }
}

/// The tokens used and the window (0 when unknown); `None` without a context size.
fn context_size(raw: &Json) -> Option<(f64, f64)> {
    let cu = raw.get("contextUsage");
    let window = num_at(cu, "window").or_else(|| num_at(raw, "contextWindow")).unwrap_or(0.0);
    let used = num_at(cu, "tokens").or_else(|| num_at(raw, "contextTokens"))?;
    Some((used, window))
}

fn can_op(operation: &str) -> bool {
    store::supports(operation) && store::can_manage()
}

fn auto_compact_shown(raw: &Json) -> bool {
    num_at(raw, "autoCompactAt").is_some_and(|at| at > 0.0) && can_op("rename")
}

fn instructions_shown(raw: &Json) -> bool {
    (raw.get("compactTakesInstructions").bool_is(true) || raw.get("compactInstructions").str_nonempty().is_some())
        && can_op("rename")
}

fn compact_shown(raw: &Json) -> bool {
    (raw.get("canCompact").bool_is(true) || raw.get("compacting").bool_is(true)) && can_op("compact")
}

fn usage_rows_present(raw: &Json) -> bool {
    let u = usage_of(raw);
    ["inputTokens", "outputTokens", "durationMs", "costUsd"].iter().any(|k| num_at(u, k).is_some())
}

/// Whether `session` has anything for the panel to show (C `session_panel_wanted`).
pub fn wanted(session: &Session) -> bool {
    if session.pull_number() != 0 && session.repo().is_some() && store::supports("pull") {
        return true;
    }
    let raw = &session.raw;
    context_size(raw).is_some()
        || usage_rows_present(raw)
        || compact_shown(raw)
        || auto_compact_shown(raw)
        || instructions_shown(raw)
}

/// An ISO time as the transcript words it ("2:13 PM", or with the day when not today).
fn usage_time(value: &Json) -> Option<String> {
    board_date_parse(value.str()?).map(format_event_time)
}

/// How much of the model's window is used, as a bar split into claude's /context categories when the server has them
/// and used-vs-free otherwise, then what the session consumed, and the compaction controls (C
/// `screen_panel_usage_layout`).
pub(crate) fn usage_layout(s: &PanelScreen, doc: &mut Doc, w: i32, after_pr: bool) {
    let t = theme();
    let raw = &s.session.raw;
    let cu = raw.get("contextUsage");
    let u = usage_of(raw);
    let context = context_size(raw);
    let active = s.session.is_active();
    let compacting = raw.get("compacting").bool_is(true);
    let clear = can_op("clear") && raw.get("kind").str() == Some("devchat") && !active && !compacting;
    let auto_shown = auto_compact_shown(raw);
    let keep_shown = instructions_shown(raw);
    let compact = compact_shown(raw);
    if context.is_none() && !usage_rows_present(raw) && !compact && !auto_shown && !keep_shown {
        return;
    }

    if after_pr {
        doc.space(px(10));
        doc.rule(0, w);
        doc.space(px(10));
    }
    // "Context usage", with the Auto-compact checkbox at the right of the same line.
    let (y, h) = (doc.y, px(20));
    let mut label_right = w;
    if auto_shown {
        let at = num_at(raw, "autoCompactAt").unwrap_or(0.0);
        let label = format!("Auto-compact {}k", (at / 1000.0 + 0.5) as i32);
        let on = raw.get("autoCompact").bool_is(true);
        let lw = text_width(&label, FontId::Caption) + 2;
        let bs = px(12);
        let x = w - lw - bs - px(5);
        let br = RECT { left: x, top: y + (h - bs) / 2, right: x + bs, bottom: y + (h - bs) / 2 + bs };
        let bi = doc.add(&br, paint_checkbox());
        let it = &mut doc.items[bi];
        it.arg = isize::from(on);
        it.action = ACT_AUTO_COMPACT;
        it.hand = true;
        let lr = RECT { left: w - lw, top: y, right: w, bottom: y + h };
        let li = doc.text_at(&lr, &label, FontId::Caption, t.muted, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
        doc.items[li].action = ACT_AUTO_COMPACT;
        doc.items[li].hand = true;
        label_right = x - px(6);
    }
    let hr = RECT { left: 0, top: y, right: label_right, bottom: y + h };
    doc.text_at(&hr, "Context usage", FontId::Caption, t.muted, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
    doc.y = y + h + px(4);
    // Instructions (accented by a ✓ while some are set), Compact and Clear.
    let button = |text: &str, action: i32, enabled: bool| ButtonSpec {
        text: text.to_string(),
        style: ButtonStyle::Bordered,
        action,
        enabled,
        ..Default::default()
    };
    let mut buttons = Vec::new();
    if keep_shown {
        let set = raw.get("compactInstructions").str_nonempty().is_some();
        buttons.push(button(if set { "Instructions \u{2713}" } else { "Instructions" }, ACT_INSTRUCTIONS, true));
    }
    if compact {
        buttons.push(button(if compacting { "Compacting\u{2026}" } else { "Compact" }, ACT_COMPACT, !compacting));
    }
    // Takes the transcript off the screen only: the agent's context and the stored log stay as they are.
    if clear {
        buttons.push(button("Clear", ACT_CLEAR, true));
    }
    if !buttons.is_empty() {
        doc.button_row(0, w, &buttons);
        doc.space(px(8));
    }

    if let Some((used, window)) = context {
        let headline = if window > 0.0 {
            format!("{} / {} ({}%)", format_tokens(used), format_tokens(window), (used / window * 100.0 + 0.5) as i32)
        } else {
            format!("{} tokens", format_tokens(used))
        };
        usage_row(doc, w, "Context", &headline);
        // Categories come from the claude /context probe; the other providers still get a bar, just an undivided one.
        let cats: Vec<&Json> = cu.get("categories").items().iter().filter(|c| num_at(c, "tokens").is_some()).collect();
        let (colors, pct): (Vec<Color>, Vec<f64>) = if !cats.is_empty() {
            cats.iter().map(|c| (context_color(c.get("name").str()), c.get("pct").num_or(0.0))).unzip()
        } else if window > 0.0 {
            let share = used / window * 100.0;
            (vec![context_color(Some("context")), context_color(Some("free space"))], vec![share, 100.0 - share])
        } else {
            (Vec::new(), Vec::new())
        };
        if !colors.is_empty() {
            doc.space(px(2));
            doc.custom(0, w, px(6), paint_bar(colors, pct), 0, 0);
            doc.space(px(6));
        }
        for c in &cats {
            let v = num_at(c, "tokens").unwrap_or(0.0);
            let name = c.get("name").str();
            let tokens = format_tokens(v);
            let pct = format!("{:.1}%", c.get("pct").num_or(0.0));
            let (ry, rh, sq) = (doc.y, px(18), px(8));
            let pw = px(44);
            let tw = text_width(&tokens, FontId::Caption) + 2;
            let sw = RECT { left: 0, top: ry + (rh - sq) / 2, right: sq, bottom: ry + (rh - sq) / 2 + sq };
            let color = context_color(name);
            let si = doc.add(&sw, paint_swatch(color));
            doc.items[si].arg = color as isize;
            let nr = RECT { left: sq + px(6), top: ry, right: w - pw - tw - px(6), bottom: ry + rh };
            doc.text_at(&nr, name.unwrap_or(""), FontId::Caption, t.muted, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
            let tr = RECT { left: w - pw - tw, top: ry, right: w - pw, bottom: ry + rh };
            doc.text_at(&tr, &tokens, FontId::Caption, t.muted, DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
            let pr = RECT { left: w - pw, top: ry, right: w, bottom: ry + rh };
            doc.text_at(&pr, &pct, FontId::Caption, t.ink, DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
            doc.y = ry + rh;
        }
    }
    let rows = usage_rows_present(raw) || num_at(u, "sessions").is_some() || cu.get("compactedAt").str().is_some();
    if !rows {
        return;
    }
    if context.is_some() {
        doc.space(px(6));
        doc.rule(0, w);
        doc.space(px(6));
    }
    if let Some(v) = num_at(u, "inputTokens") {
        usage_row(doc, w, "Input tokens", &format_tokens(v));
    }
    if let Some(v) = num_at(u, "outputTokens") {
        usage_row(doc, w, "Output tokens", &format_tokens(v));
    }
    if let Some(v) = num_at(u, "durationMs") {
        usage_row(doc, w, "Agent time", &format_duration_ms(v));
    }
    if let Some(v) = num_at(u, "costUsd") {
        // `+`: some turns carry no price at all, so the total is a floor.
        let unpriced = num_at(u, "unpricedTurns").unwrap_or(0.0);
        usage_row(doc, w, "Cost", &format!("${v:.2}{}", if unpriced > 0.0 { "+" } else { "" }));
    }
    // An orchestrator's figures cover its workers, a task's the reviews its loop ran.
    if let Some(v) = num_at(u, "sessions").filter(|v| *v > 0.0) {
        let n = v as i32;
        usage_row(doc, w, "Includes", &format!("{n} session{} it started", if n == 1 { "" } else { "s" }));
    }
    if cu.get("source").str() == Some("codex") {
        if let Some(v) = num_at(cu, "cachedInputTokens") {
            usage_row(doc, w, "Thread cached input", &format_tokens(v));
        }
        if let Some(v) = num_at(cu, "reasoningOutputTokens") {
            usage_row(doc, w, "Thread reasoning output", &format_tokens(v));
        }
        if let Some(t) = usage_time(cu.get("at")) {
            usage_row(doc, w, "Context updated", &t);
        }
    }
    if let Some(t) = usage_time(cu.get("compactedAt")) {
        usage_row(doc, w, "Last compact", &t);
    }
}
