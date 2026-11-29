//! Port of app/screen_mail_inbox_widgets.c: the inbox's painted controls (search field, mailbox button, chips,
//! icons, commands, dots, counts, tags, avatars and menu rows). Each painter reads its payload from `item.data`.

use super::internal::{Avatar, ChipData, MailBtn, MenuRow, SearchData};
use crate::canvas::{Canvas, text_width};
use crate::doc::{Doc, Item, Paint};
use crate::theme::{DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_SINGLELINE, DT_VCENTER, FontId, blend, px, theme};
use windows::Win32::Foundation::RECT;

/// An icon or command's payload (C `IconData`).
struct IconData {
    glyph: char,
    on: bool,
    muted: bool,
}

fn data<T: 'static>(it: &Item) -> Option<&T> {
    it.data.as_ref().and_then(|d| d.downcast_ref::<T>())
}

fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
    RECT { left, top, right, bottom }
}

pub(crate) fn paint_search(doc: &Doc, it: &Item, cv: &mut Canvas, rc: &RECT) {
    let t = theme();
    let d = data::<SearchData>(it);
    let hot = doc.item_hovered(it);
    cv.fill_round_rect(rc, px(8), t.field, if hot { t.line_strong } else { t.line });
    let g = rect(rc.left + px(6), rc.top, rc.left + px(28), rc.bottom);
    cv.draw_glyph('\u{E721}', &g, FontId::IconSmall, t.muted);
    let mut slash = rect(rc.right - px(28), rc.top + px(6), rc.right - px(8), rc.bottom - px(6));
    if slash.left < g.right {
        slash.left = g.right;
    }
    cv.fill_round_rect(&slash, px(4), t.raise, t.line);
    let mut s = slash;
    cv.draw_text("/", &mut s, FontId::Caption2, t.muted, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
    let mut tr = rect(g.right + px(2), rc.top, slash.left - px(4), rc.bottom);
    let shown = d.map_or("", |d| d.shown.as_str());
    let color = if d.is_some_and(|d| d.placeholder) { t.muted } else { t.ink };
    cv.draw_text(shown, &mut tr, FontId::Caption, color, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
}

pub(crate) fn paint_mailbtn(doc: &Doc, it: &Item, cv: &mut Canvas, rc: &RECT) {
    let t = theme();
    let d = data::<MailBtn>(it);
    let hot = doc.item_hovered(it);
    let on = d.is_some_and(|d| d.on);
    cv.fill_round_rect(rc, (rc.bottom - rc.top) / 2, if hot || on { t.field } else { t.canvas }, t.line);
    let mut left = rc.left + px(12);
    let unread = d.map_or(0, |d| d.unread);
    if unread > 0 {
        cv.fill_circle(left + px(4), (rc.top + rc.bottom) / 2, px(4), t.accent);
        left += px(16);
    }
    let mut tr = rect(left, rc.top, rc.right - px(28), rc.bottom);
    if unread > 0 {
        let num = unread.min(999).to_string();
        let nw = text_width(&num, FontId::Caption2) + px(12);
        let mut b = rect(rc.right - px(28) - nw, rc.top + px(7), rc.right - px(26), rc.bottom - px(7));
        if b.left < left {
            b.left = left;
        }
        cv.fill_round_rect(&b, (b.bottom - b.top) / 2, t.raise, t.line);
        let mut nb = b;
        cv.draw_text(&num, &mut nb, FontId::Caption2, t.ink, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        tr.right = b.left - px(4);
    }
    let shown = d.map_or("", |d| d.shown.as_str());
    cv.draw_text(shown, &mut tr, FontId::Caption, t.ink, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
    let chev = rect(rc.right - px(24), rc.top, rc.right - px(4), rc.bottom);
    cv.draw_glyph('\u{E70D}', &chev, FontId::IconSmall, t.muted);
}

pub(crate) fn paint_chip(doc: &Doc, it: &Item, cv: &mut Canvas, rc: &RECT) {
    let t = theme();
    let d = data::<ChipData>(it);
    let hot = doc.item_hovered(it) && it.action != 0;
    let (on, accent, caret) = d.map_or((false, false, false), |d| (d.on, d.accent, d.caret));
    let ink = if accent {
        t.accent
    } else if on {
        t.ink
    } else {
        t.muted
    };
    if !accent {
        let fill = if on { t.field } else { t.canvas };
        let border = if on || hot { t.line_strong } else { t.line };
        cv.fill_round_rect(rc, (rc.bottom - rc.top) / 2, fill, border);
    }
    let pad = if caret { px(22) } else { px(12) };
    let mut tr = rect(rc.left + px(12), rc.top, rc.right - pad, rc.bottom);
    let shown = d.map_or("", |d| d.shown.as_str());
    cv.draw_text(shown, &mut tr, FontId::Caption, ink, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
    if caret {
        let g = rect(rc.right - px(22), rc.top, rc.right - px(2), rc.bottom);
        cv.draw_glyph('\u{E70D}', &g, FontId::IconSmall, t.muted);
    }
}

fn paint_icon(doc: &Doc, it: &Item, cv: &mut Canvas, rc: &RECT) {
    let t = theme();
    let d = data::<IconData>(it);
    let hot = doc.item_hovered(it) && it.action != 0;
    if hot {
        cv.fill_round_rect(rc, px(8), t.field, t.line);
    }
    let ink = if d.is_some_and(|d| d.on) {
        t.accent
    } else if it.action == 0 || d.is_some_and(|d| d.muted) {
        t.muted
    } else {
        t.ink
    };
    cv.draw_glyph(d.map_or('\0', |d| d.glyph), rc, FontId::IconSmall, ink);
}

fn paint_command(doc: &Doc, it: &Item, cv: &mut Canvas, rc: &RECT) {
    let t = theme();
    let d = data::<IconData>(it);
    let hot = doc.item_hovered(it) && it.action != 0;
    cv.fill_round_rect(rc, px(8), if hot { t.field } else { t.raise }, t.line);
    let glyph = d.map_or('\0', |d| d.glyph);
    let g = rect(rc.left + px(6), rc.top, rc.left + px(26), rc.bottom);
    if glyph != '\0' {
        cv.draw_glyph(glyph, &g, FontId::IconSmall, t.ink);
    }
    let mut tr = rect(rc.left + if glyph != '\0' { px(26) } else { px(10) }, rc.top, rc.right - px(8), rc.bottom);
    let color = if it.action != 0 { t.ink } else { t.muted };
    cv.draw_text(it.text.as_deref().unwrap_or(""), &mut tr, FontId::Caption, color, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
}

pub(crate) fn paint_dot(_doc: &Doc, _it: &Item, cv: &mut Canvas, rc: &RECT) {
    cv.fill_circle((rc.left + rc.right) / 2, (rc.top + rc.bottom) / 2, px(3), theme().accent);
}

pub(crate) fn paint_count(_doc: &Doc, it: &Item, cv: &mut Canvas, rc: &RECT) {
    let t = theme();
    cv.fill_round_rect(rc, px(8), t.field, t.line);
    let mut tr = *rc;
    cv.draw_text(it.text.as_deref().unwrap_or(""), &mut tr, FontId::Caption2, t.muted, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
}

pub(crate) fn paint_tag(_doc: &Doc, it: &Item, cv: &mut Canvas, rc: &RECT) {
    let t = theme();
    let fill = blend(t.accent, t.canvas, if t.dark { 0.28 } else { 0.16 });
    cv.fill_round_rect(rc, px(4), fill, fill);
    let mut tr = *rc;
    cv.draw_text(it.text.as_deref().unwrap_or(""), &mut tr, FontId::TinySemibold, t.accent, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
}

pub(crate) fn paint_avatar(_doc: &Doc, it: &Item, cv: &mut Canvas, rc: &RECT) {
    let t = theme();
    let a = data::<Avatar>(it);
    let (cx, cy, rad) = ((rc.left + rc.right) / 2, (rc.top + rc.bottom) / 2, (rc.right - rc.left) / 2);
    let mine = a.is_some_and(|a| a.mine);
    cv.fill_circle(cx, cy, rad, if mine { t.accent } else { t.field });
    let mut tr = *rc;
    let initials = a.map_or("?", |a| a.initials.as_str());
    cv.draw_text(initials, &mut tr, FontId::CaptionSemibold, if mine { t.on_accent } else { t.ink }, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
}

fn paint_menu_row(doc: &Doc, it: &Item, cv: &mut Canvas, rc: &RECT) {
    let t = theme();
    let on = data::<MenuRow>(it).is_some_and(|d| d.on);
    let hot = doc.item_hovered(it);
    if on || hot {
        cv.fill_round_rect(rc, px(6), t.field, t.field);
    }
    let mut tr = rect(rc.left + px(10), rc.top, rc.right - px(10), rc.bottom);
    let color = if it.action != 0 { t.ink } else { t.muted };
    cv.draw_text(it.text.as_deref().unwrap_or(""), &mut tr, FontId::Caption, color, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
}

/// Adds a custom-painted item at `rc` with a payload; its index.
pub(crate) fn add_painted(
    doc: &mut Doc,
    rc: &RECT,
    paint: fn(&Doc, &Item, &mut Canvas, &RECT),
    data: Option<Box<dyn std::any::Any>>,
    text: Option<String>,
) -> usize {
    let i = doc.add(rc, Paint::Custom(Box::new(paint)));
    let it = &mut doc.items[i];
    it.data = data;
    it.text = text;
    i
}

fn clickable(doc: &mut Doc, i: usize, action: i32, arg: isize, tip: Option<&str>) {
    let it = &mut doc.items[i];
    if action != 0 {
        it.action = action;
        it.arg = arg;
        it.hand = true;
    }
    if let Some(tip) = tip {
        it.tip = Some(tip.to_string());
    }
}

/// C `screen_mail_inbox_add_icon`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn add_icon(doc: &mut Doc, rc: &RECT, glyph: char, on: bool, muted: bool, text: &str, action: i32, tip: Option<&str>) {
    let d = IconData { glyph, on, muted };
    let i = add_painted(doc, rc, paint_icon, Some(Box::new(d)), Some(text.to_string()));
    clickable(doc, i, action, 0, tip);
}

/// C `screen_mail_inbox_add_command`.
pub(crate) fn add_command(doc: &mut Doc, rc: &RECT, glyph: char, text: &str, action: i32, tip: Option<&str>) {
    let d = IconData { glyph, on: false, muted: false };
    let i = add_painted(doc, rc, paint_command, Some(Box::new(d)), Some(text.to_string()));
    clickable(doc, i, action, 0, tip);
}

/// C `screen_mail_inbox_chip_span`: a chip's width for its shown text.
pub(crate) fn chip_span(shown: &str, accent: bool, caret: bool) -> i32 {
    let mut tw = text_width(shown, FontId::Caption) + px(24) + if caret { px(14) } else { 0 };
    if caret && tw > px(280) {
        tw = px(280);
    }
    if !accent && tw < px(36) {
        tw = px(36);
    }
    tw
}

/// C `screen_mail_inbox_add_chip`: `max_w` clamps a chip that would otherwise paint past the row; 0 leaves the
/// measured width. Returns the width.
#[allow(clippy::too_many_arguments)]
pub(crate) fn add_chip(
    doc: &mut Doc,
    x: i32,
    y: i32,
    h: i32,
    text: &str,
    shown: &str,
    on: bool,
    accent: bool,
    caret: bool,
    action: i32,
    arg: isize,
    max_w: i32,
) -> i32 {
    let mut tw = chip_span(shown, accent, caret);
    if max_w > 0 && tw > max_w {
        tw = max_w;
    }
    let rc = rect(x, y, x + tw, y + h);
    let d = ChipData { shown: shown.to_string(), on, accent, caret };
    let i = add_painted(doc, &rc, paint_chip, Some(Box::new(d)), Some(text.to_string()));
    clickable(doc, i, action, arg, None);
    tw
}

/// C `screen_mail_inbox_menu_row`: one row of an open menu; its height.
#[allow(clippy::too_many_arguments)]
pub(crate) fn menu_row(doc: &mut Doc, x: i32, y: i32, w: i32, text: &str, on: bool, action: i32, arg: isize) -> i32 {
    let rc = rect(x, y, x + w, y + px(28));
    let i = add_painted(doc, &rc, paint_menu_row, Some(Box::new(MenuRow { on })), Some(text.to_string()));
    clickable(doc, i, action, arg, None);
    px(28)
}
