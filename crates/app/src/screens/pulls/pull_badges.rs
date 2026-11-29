//! Port of app/screen_pulls_pull_badges.c: the boxes, columns, pills, stack overview and wrapped text runs the pull
//! request and issue screens share.

use super::internal::*;
use crate::canvas::{font_height, text_width};
use crate::doc::{Doc, ItemPaint, Paint};
use crate::theme::{
    Color, DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK, FontId, blend, draw_chip,
    px, theme,
};
use briareus_core::board::{board_link_parse, board_link_reference, stack_position_label, stack_position_top_first};
use briareus_core::json::Json;
use briareus_core::strutil;
use windows::Win32::Foundation::RECT;

/// The check counts ✓ n ● n ✕ n, painted into a custom item (C `screen_pulls_paint_counts`).
pub(crate) fn paint_counts(d: CountsData) -> ItemPaint {
    Box::new(move |_doc, _item, cv, rc| {
        let t = theme();
        let mut x = rc.left;
        let parts = [('\u{E930}', d.passed, t.success), ('\u{E823}', d.pending, t.warning), ('\u{EA39}', d.failed, t.danger)];
        for (glyph, n, color) in parts {
            let g = RECT { left: x, top: rc.top, right: x + px(18), bottom: rc.bottom };
            cv.draw_glyph(glyph, &g, FontId::IconSmall, color);
            let n = n.to_string();
            let nw = text_width(&n, FontId::SubheadlineSemibold);
            let mut r = RECT { left: x + px(20), top: rc.top, right: x + px(20) + nw, bottom: rc.bottom };
            cv.draw_text(&n, &mut r, FontId::SubheadlineSemibold, color, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
            x += px(20) + nw + px(14);
        }
    })
}

/// A box that does not tint when hovered.
fn plain_box(doc: &mut Doc, x: i32, w: i32) -> usize {
    let t = theme();
    let b = doc.box_begin(x, w, px(12), t.raise, t.line, px(8));
    doc.items[b].hover_fill = false;
    b
}

/// A section's box across `w` (C `screen_pulls_section_box`); close it with `doc.box_end`.
pub(crate) fn section_box(doc: &mut Doc, w: i32) -> usize {
    plain_box(doc, 0, w)
}

/// C `screen_pulls_col_make`.
pub(crate) fn col_make(x: i32, w: i32) -> Col {
    Col { x, w, ix: x + px(12), iw: w - px(24) }
}

/// A box across the column (C `screen_pulls_col_box`).
pub(crate) fn col_box(doc: &mut Doc, c: Col) -> usize {
    plain_box(doc, c.x, c.w)
}

/// `.prv-state`: a filled pill at (`x`, `y`), capitalised, green for open, the accent for merged, red for closed, grey
/// for a draft; its width (C `screen_pulls_doc_pill`).
pub(crate) fn doc_pill(doc: &mut Doc, x: i32, y: i32, text: &str, color: Color) -> i32 {
    let text = strutil::capitalized(text);
    let w = px(12) * 2 + text_width(&text, FontId::FootnoteSemibold) + 2;
    let h = px(26);
    let rc = RECT { left: x, top: y, right: x + w, bottom: y + h };
    doc.add(
        &rc,
        Paint::Custom(Box::new(move |_doc, _item, cv, rc| {
            cv.fill_round_rect(rc, (rc.bottom - rc.top) / 2, color, color);
            let mut t = *rc;
            cv.draw_text(&text, &mut t, FontId::FootnoteSemibold, theme().canvas, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        })),
    );
    w
}

/// GitHub's stack button beside the state: the stack glyph and `2/3` in a bordered pill, pressed while the overview is
/// open; its width (C `screen_pulls_doc_stack_pill`).
pub(crate) fn doc_stack_pill(doc: &mut Doc, x: i32, y: i32, text: &str, open: bool) -> i32 {
    let w = px(10) * 2 + px(16) + px(4) + text_width(text, FontId::FootnoteSemibold) + 2;
    let h = px(26);
    let rc = RECT { left: x, top: y, right: x + w, bottom: y + h };
    let label = text.to_string();
    let i = doc.add(
        &rc,
        Paint::Custom(Box::new(move |doc, item, cv, rc| {
            let t = theme();
            let hovered = doc.item_hovered(item);
            let fill = if open {
                blend(t.accent, t.canvas, 0.18)
            } else if hovered {
                t.raise
            } else {
                t.canvas
            };
            cv.fill_round_rect(rc, (rc.bottom - rc.top) / 2, fill, if open { t.accent } else { t.line });
            let g = RECT { left: rc.left + px(10), top: rc.top, right: rc.left + px(10) + px(16), bottom: rc.bottom };
            cv.draw_glyph('\u{E81E}', &g, FontId::IconSmall, t.accent);
            let mut r = RECT { left: g.right + px(4), top: rc.top, right: rc.right - px(10), bottom: rc.bottom };
            cv.draw_text(&label, &mut r, FontId::FootnoteSemibold, t.ink, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
        })),
    );
    let it = &mut doc.items[i];
    it.action = ACT_STACK_TOGGLE;
    it.arg = open as isize;
    it.hand = true;
    w
}

/// One pull request of the overview: the pull request glyph, its title, and `#number · branch` under it, as GitHub's
/// popover rows.
fn paint_stack_row(title: String, sub: String, current: bool) -> ItemPaint {
    Box::new(move |doc, item, cv, rc| {
        let t = theme();
        let hovered = item.action != 0 && doc.item_hovered(item);
        if hovered || current {
            let fill = if current { blend(t.accent, t.raise, 0.10) } else { t.canvas };
            cv.fill_round_rect(rc, px(6), fill, fill);
        }
        if current {
            let bar = RECT { left: rc.left, top: rc.top + px(6), right: rc.left + px(3), bottom: rc.bottom - px(6) };
            cv.fill_round_rect(&bar, px(1), t.accent, t.accent);
        }
        let mut x = rc.left + px(10);
        let g = RECT { left: x, top: rc.top, right: x + px(18), bottom: rc.top + px(22) };
        cv.draw_glyph('\u{E81E}', &g, FontId::IconSmall, if current { t.ink } else { t.accent });
        x += px(18) + px(8);
        let mut r = RECT { left: x, top: rc.top + px(2), right: rc.right - px(8), bottom: rc.top + px(22) };
        let color = if current {
            t.ink
        } else if hovered {
            t.accent
        } else {
            t.ink
        };
        cv.draw_text(&title, &mut r, FontId::FootnoteSemibold, color, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
        // The rail of the stack: a thin line under the glyph joining the rows.
        let rail = rc.left + px(10) + px(9);
        cv.draw_line(rail, rc.top + px(22), rail, rc.bottom, t.line);
        let mut u = RECT { left: x, top: rc.top + px(22), right: rc.right - px(8), bottom: rc.bottom - px(2) };
        cv.draw_text(&sub, &mut u, FontId::MonoCaption2, t.secondary, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
    })
}

/// The base the bottom merges into, as GitHub closes its popover: a hollow dot and the branch in a chip.
fn paint_stack_base(base: Option<String>) -> ItemPaint {
    Box::new(move |_doc, _item, cv, rc| {
        let t = theme();
        let cx = rc.left + px(10) + px(9);
        let cy = rc.top + (rc.bottom - rc.top) / 2;
        cv.draw_line(cx, rc.top, cx, cy - px(5), t.line);
        cv.stroke_circle(cx, cy, px(4), t.muted, 1);
        let x = rc.left + px(10) + px(18) + px(8);
        match &base {
            Some(base) => {
                draw_chip(Some(cv), x, cy - px(10), base, t.accent, t.raise);
            }
            None => {
                let mut r = RECT { left: x, top: rc.top, right: rc.right - px(8), bottom: rc.bottom };
                let flags = DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS;
                cv.draw_text("base branch not on the board", &mut r, FontId::Caption, t.secondary, flags);
            }
        }
    })
}

/// GitHub's stack popover, laid out under the title: the stack top first, this pull request marked, and the base
/// branch at the bottom (C `screen_pulls_layout_stack_overview`).
pub(crate) fn layout_stack_overview(s: &PullScreen, doc: &mut Doc, c: Col) {
    let t = theme();
    let stack = s.stack.clone().unwrap_or_default();
    let w = c.iw.min(px(520));
    let bx = doc.box_begin(c.ix, w, px(10), t.raise, t.line, px(10));
    let (ix, iw) = (c.ix + px(12), w - px(24));
    let title = format!("Stack \u{B7} {}", stack_position_label(&stack, s.number));
    doc.text(ix + px(4), iw - px(4), &title, FontId::FootnoteSemibold, t.ink, DT_SINGLELINE | DT_END_ELLIPSIS);
    doc.space(px(6));
    doc.rule(ix, iw);
    doc.space(px(6));
    for k in stack_position_top_first(&stack) {
        let item = &stack.chain[k];
        let current = item.number == s.number;
        let mut sub = format!("#{}", item.number);
        if let Some(branch) = &item.branch {
            sub.push_str(" \u{B7} ");
            sub.push_str(branch);
        }
        if item.draft {
            sub.push_str(" \u{B7} draft");
        }
        let action = if current { 0 } else { ACT_STACK_ITEM };
        doc.custom(ix, iw, px(44), paint_stack_row(item.title.clone(), sub, current), action, item.number as isize);
    }
    if stack.chain.is_empty() {
        doc.text(ix + px(4), iw - px(4), "The board did not list the stack's pull requests.", FontId::Caption, t.secondary, DT_WORDBREAK);
    }
    doc.custom(ix, iw, px(30), paint_stack_base(stack.base.clone()), 0, 0);
    doc.space(px(4));
    let note = if stack.partial {
        "Only part of this stack is on the board; it may be longer. Merge from the bottom up."
    } else {
        "Merge from the bottom up."
    };
    doc.text(ix + px(4), iw - px(4), note, FontId::Caption, t.secondary, DT_WORDBREAK);
    doc.box_end(bx, px(10));
}

/// C `screen_pulls_flow_new`.
pub(crate) fn flow_new(line_h: i32) -> FlowData {
    FlowData { runs: Vec::new(), line_h }
}

fn flow_push(d: &mut FlowData, text: &str, font: FontId, color: Color, chip: bool) {
    d.runs.push(FlowRun { text: text.to_string(), font, color, chip, x: 0, y: 0, w: 0 });
}

/// Plain text goes in word by word, each word keeping its trailing space; a chip goes in whole (C `screen_pulls_flow_add`).
pub(crate) fn flow_add(d: &mut FlowData, text: &str, font: FontId, color: Color, chip: bool) {
    if chip {
        flow_push(d, text, font, color, true);
        return;
    }
    let bytes = text.as_bytes();
    let mut p = 0;
    while p < bytes.len() {
        let mut e = p;
        while e < bytes.len() && bytes[e] != b' ' {
            e += 1;
        }
        while e < bytes.len() && bytes[e] == b' ' {
            e += 1;
        }
        flow_push(d, &text[p..e], font, color, false);
        p = e;
    }
}

fn paint_flow(d: FlowData) -> ItemPaint {
    Box::new(move |_doc, _item, cv, rc| {
        let t = theme();
        for r in &d.runs {
            let mut tr = RECT { left: rc.left + r.x, top: rc.top + r.y, right: rc.left + r.x + r.w, bottom: rc.top + r.y + d.line_h };
            if r.chip {
                // `.commit-ref`: the branch in small mono type on a tint of the accent.
                let ch = font_height(r.font) + px(6);
                let top = tr.top + (d.line_h - ch) / 2;
                let mut c = RECT { left: tr.left, top, right: tr.right, bottom: top + ch };
                let tint = blend(t.accent, t.canvas, 0.16);
                cv.fill_round_rect(&c, px(6), tint, tint);
                let flags = DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX;
                cv.draw_text(&r.text, &mut c, r.font, t.accent, flags);
            } else {
                let flags = DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX;
                cv.draw_text(&r.text, &mut tr, r.font, r.color, flags);
            }
        }
    })
}

/// Lays the runs out in `w`, the first line starting `indent` in, as one item; its index (C `screen_pulls_doc_flow`).
pub(crate) fn doc_flow(doc: &mut Doc, x: i32, w: i32, indent: i32, mut d: FlowData) -> usize {
    let (mut cx, mut cy) = (indent, 0);
    for r in &mut d.runs {
        r.w = text_width(&r.text, r.font) + if r.chip { px(12) } else { 0 };
        if cx > 0 && cx + r.w > w {
            cx = 0;
            cy += d.line_h;
        }
        if r.w > w {
            r.w = w;
        }
        r.x = cx;
        r.y = cy;
        cx += r.w + if r.chip { px(5) } else { 0 };
    }
    let rc = RECT { left: x, top: doc.y, right: x + w, bottom: doc.y + cy + d.line_h };
    // The runs also travel as the item's data (the C's `it->data`), where tests and handlers read them.
    let data = d.clone();
    let i = doc.add(&rc, Paint::Custom(paint_flow(d)));
    if let Some(it) = doc.item_mut(i) {
        it.data = Some(Box::new(data));
    }
    doc.y = rc.bottom;
    i
}

/// A timeline event's round badge, painted into a custom item (C `screen_pulls_paint_event_badge`).
pub(crate) fn paint_event_badge(b: EventBadge) -> ItemPaint {
    Box::new(move |_doc, _item, cv, rc| {
        let t = theme();
        cv.fill_round_rect(rc, (rc.bottom - rc.top) / 2, t.raise, t.line);
        cv.draw_glyph(b.glyph, rc, FontId::IconSmall, b.color);
    })
}

/// C `screen_pulls_flow_strong`: `text` and a space, semibold; nothing for `None`.
pub(crate) fn flow_strong(f: &mut FlowData, text: Option<&str>) {
    if let Some(text) = text {
        flow_add(f, &format!("{text} "), FontId::FootnoteSemibold, theme().ink, false);
    }
}

/// C `screen_pulls_flow_muted`.
pub(crate) fn flow_muted(f: &mut FlowData, text: &str) {
    flow_add(f, text, FontId::Footnote, theme().muted, false);
}

/// An issue or pull request an event points to: `#12 Its title`, or `owner/name#12` from another repository
/// (C `screen_pulls_flow_ref`).
pub(crate) fn flow_ref(f: &mut FlowData, r: &Json, repo: &str) {
    let Some(link) = board_link_parse(r) else { return };
    let t = theme();
    flow_add(f, &format!("{} ", board_link_reference(&link, repo)), FontId::FootnoteSemibold, t.accent, false);
    flow_add(f, &format!("{} ", link.title), FontId::Footnote, t.ink, false);
}
