//! Port of app/screen_conversation_events.c: one transcript event, the summaries of folded blocks, the steps of a tool
//! block, and a turn's footer.

use super::{ACT_ANSWER, ConversationScreen};
use crate::canvas::{Canvas, text_width};
use crate::doc::{ButtonSpec, ButtonStyle, Doc, Item};
use crate::theme::{
    Color, DT_EDITCONTROL, DT_END_ELLIPSIS, DT_LEFT, DT_RIGHT, DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK, FontId, format_event_time,
    format_tokens, px, theme,
};
use briareus_core::models::Event;
use windows::Win32::Foundation::RECT;

/// The dashboard's `#messages`: `mx-auto max-w-[860px] px-6 pt-[18px] pb-[30px]`.
pub fn column_x(width: i32) -> i32 {
    let col = width.min(px(860));
    (width - col) / 2 + px(24)
}
pub fn column_w(width: i32) -> i32 {
    width.min(px(860)) - px(48)
}

/// `.ev-log`: a 12px mono line in the muted colour.
pub(crate) fn ev_log(doc: &mut Doc, x: i32, w: i32, text: &str, color: Color) {
    doc.space(px(1));
    doc.text(x, w, text, FontId::MonoSmall, color, DT_WORDBREAK | DT_EDITCONTROL);
    doc.space(px(1));
}

/// A `<details>` summary: 13px muted, `▸`/`▾` before it, ink on hover.
pub(crate) fn doc_summary(doc: &mut Doc, x: i32, w: i32, text: &str, open: bool, action: i32, arg: isize) {
    let label = format!("{} {text}", if open { "\u{25BE}" } else { "\u{25B8}" });
    let shown = label.clone();
    let paint = move |doc: &Doc, item: &Item, cv: &mut Canvas, rc: &RECT| {
        let t = theme();
        let mut r = *rc;
        let color = if doc.item_hovered(item) { t.ink } else { t.muted };
        cv.draw_text(&shown, &mut r, FontId::Footnote, color, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
    };
    let i = doc.custom(x, w, px(18), Box::new(paint), action, arg);
    if let Some(item) = doc.item_mut(i) {
        item.text = Some(label);
    }
}

pub(crate) fn paint_left_border(doc: &mut Doc, rc: &RECT) {
    let paint = |_: &Doc, _: &Item, cv: &mut Canvas, rc: &RECT| {
        let r = RECT { right: rc.left + px(2), ..*rc };
        cv.fill_rect(&r, theme().line);
    };
    doc.add(rc, crate::doc::Paint::Custom(Box::new(paint)));
}

/// C `screen_conversation_tool_title`.
pub(crate) fn tool_title(e: &Event) -> &str {
    if let Some(name) = e.name().filter(|n| !n.is_empty()) {
        return name;
    }
    match e.kind() {
        Some("cmd") => "Command",
        Some("git") => "Git",
        Some("tool_error") => "Tool error",
        _ => "Tool",
    }
}

fn first_line(text: &str) -> String {
    text.trim().lines().next().unwrap_or("").trim().to_string()
}

/// One step of a tool block: the tool's name in a chip, then what it did, in mono, on one line.
pub(crate) fn layout_step(doc: &mut Doc, x: i32, w: i32, e: &Event) {
    let name = tool_title(e).to_string();
    let summary = first_line(e.detail().unwrap_or(""));
    let error = e.kind() == Some("tool_error");
    let text = format!("{name} {summary}");
    let paint = move |_: &Doc, _: &Item, cv: &mut Canvas, rc: &RECT| {
        let t = theme();
        let cw = px(6) * 2 + text_width(&name, FontId::Caption) + 2;
        let ch = px(19);
        let top = rc.top + (rc.bottom - rc.top - ch) / 2;
        let chip = RECT { left: rc.left, top, right: rc.left + cw, bottom: top + ch };
        cv.fill_round_rect(&chip, px(5), t.raise, if error { t.danger } else { t.line });
        let mut n = RECT { left: chip.left + px(6), right: chip.right - px(6) + 2, ..chip };
        cv.draw_text(&name, &mut n, FontId::Caption, if error { t.danger } else { t.ink }, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
        let mut s = RECT { left: chip.right + px(8), ..*rc };
        cv.draw_text(&summary, &mut s, FontId::MonoSmall, t.muted, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
    };
    doc.space(px(3));
    let i = doc.custom(x, w, px(19), Box::new(paint), 0, 0);
    if let Some(item) = doc.item_mut(i) {
        item.text = Some(text);
    }
    doc.space(px(3));
}

pub(crate) fn is_tool(e: &Event) -> bool {
    matches!(e.kind(), Some("tool") | Some("tool_error"))
}

/// `setup` is a setup command's own output; a failed step's last lines are there.
pub(crate) fn is_prep_line(e: &Event) -> bool {
    matches!(e.kind(), Some("info") | Some("cmd") | Some("git") | Some("setup") | Some("stdout")) && e.text().is_some()
}

/// Info lines that belong to the conversation rather than to workspace preparation.
pub(crate) fn prep_closed(e: &Event) -> bool {
    let t = e.text().unwrap_or("");
    if t.starts_with("Starting ") || t.starts_with("Started worker ") || t.starts_with("Worker ") {
        return true;
    }
    briareus_core::strutil::icontains(t, "session started")
}

fn add_time(doc: &mut Doc, x: i32, w: i32, e: &Event, right: bool) {
    let Some(when) = e.time() else { return };
    doc.space(px(6));
    doc.text(x, w, &format_event_time(when), FontId::Caption2, theme().muted, (if right { DT_RIGHT } else { DT_LEFT }) | DT_SINGLELINE);
}

/// "— $2.9565 · 455s · 57 turns · 5.6M in / 36.4k out · 151.6k context", above a dashed rule.
fn layout_turn_footer(doc: &mut Doc, x: i32, w: i32, e: &Event) {
    let mut bits: Vec<String> = Vec::new();
    if e.has_cost {
        bits.push(format!("${:.4}", e.cost_usd));
    }
    if e.has_duration {
        bits.push(format!("{}s", (e.duration_ms / 1000.0) as i32));
    }
    if let Some(n) = e.raw.get("numTurns").num() {
        bits.push(format!("{} turns", n as i32));
    }
    let (input, output) = (e.raw.get("inputTokens").num(), e.raw.get("outputTokens").num());
    if input.is_some() || output.is_some() {
        bits.push(format!("{} in / {} out", format_tokens(input.unwrap_or(0.0)), format_tokens(output.unwrap_or(0.0))));
    }
    if let Some(n) = e.raw.get("tokens").num() {
        bits.push(format!("{} context", format_tokens(n)));
    }
    let text = format!("\u{2014} {}", if bits.is_empty() { "turn done".to_string() } else { bits.join(" \u{B7} ") });
    let t = theme();
    let color = if e.is_error == 1 { t.danger } else { t.muted };
    doc.space(px(10));
    let shown = text.clone();
    let paint = move |_: &Doc, _: &Item, cv: &mut Canvas, rc: &RECT| {
        cv.draw_dashed_line(rc.left, rc.top, rc.right, rc.top, theme().line);
        let mut r = RECT { top: rc.top + px(8), ..*rc };
        cv.draw_text(&shown, &mut r, FontId::Caption, color, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
    };
    let i = doc.custom(x, w, px(8) + px(20), Box::new(paint), 0, 0);
    if let Some(item) = doc.item_mut(i) {
        item.text = Some(text);
        item.color = color;
    }
    doc.space(px(4));
}

impl ConversationScreen {
    /// C `screen_conversation_layout_event`.
    pub(crate) fn layout_event(&self, doc: &mut Doc, x: i32, w: i32, e: &Event) {
        let t = theme();
        match e.kind() {
            Some("user") => {
                // `rounded-xl border border-line bg-raise px-3.5 py-2.5`, the time right-aligned under the text.
                doc.space(px(18));
                let b = doc.box_begin(x, w, px(10), t.raise, t.line, px(12));
                if let Some(item) = doc.item_mut(b) {
                    item.hover_fill = false;
                }
                doc.text(x + px(14), w - px(28), e.text().unwrap_or(""), FontId::Body, t.ink, DT_WORDBREAK | DT_EDITCONTROL);
                if let Some(attachments) = e.attachments() {
                    for a in attachments.items() {
                        doc.space(px(6));
                        let label = format!("\u{1F4CE} {}", a.get("name").str().unwrap_or("Attachment"));
                        doc.text(x + px(14), w - px(28), &label, FontId::Caption, t.muted, DT_SINGLELINE | DT_END_ELLIPSIS);
                    }
                }
                if let Some(when) = e.time() {
                    doc.space(px(6));
                    doc.text(x + px(14), w - px(28), &format_event_time(when), FontId::Caption2, t.muted, DT_RIGHT | DT_SINGLELINE);
                }
                doc.box_end(b, px(10));
                doc.space(px(14));
            }
            Some("text") => {
                doc.space(px(10));
                doc.markdown(x, w, e.text().unwrap_or(""), FontId::Body);
                add_time(doc, x, w, e, false);
                doc.space(px(10));
            }
            Some("btw" | "btw_answer") => {
                let label = if e.kind() == Some("btw") { "/btw question" } else { super::tools::side_answer_label(e.is_error == 1) };
                super::tools::layout_side_question(doc, x, w, label, e.text().unwrap_or(""));
            }
            Some("ask") => {
                doc.space(px(10));
                let b = doc.box_begin(x, w, px(12), t.raise, t.accent, px(12));
                if let Some(item) = doc.item_mut(b) {
                    item.hover_fill = false;
                }
                let (ix, iw) = (x + px(14), w - px(28));
                doc.text(ix, iw, "Your input is needed", FontId::Caption, t.accent, DT_SINGLELINE);
                doc.space(px(8));
                doc.markdown(ix, iw, e.question().or(e.text()).unwrap_or(""), FontId::Body);
                if self.can_message() {
                    let options = e.options().map(|o| o.items().to_vec()).unwrap_or_default();
                    if !options.is_empty() {
                        doc.space(px(8));
                    }
                    let buttons: Vec<ButtonSpec> = options
                        .iter()
                        .enumerate()
                        .filter_map(|(i, o)| {
                            o.get("label").str().map(|label| ButtonSpec {
                                glyph: '\0',
                                text: label.to_string(),
                                style: ButtonStyle::Bordered,
                                action: ACT_ANSWER,
                                arg: ((e.seq as isize) << 8) | i as isize,
                                enabled: true,
                            })
                        })
                        .collect();
                    if !buttons.is_empty() {
                        doc.button_row(ix, iw, &buttons);
                    }
                }
                doc.box_end(b, px(12));
                doc.space(px(10));
            }
            Some("result") => layout_turn_footer(doc, x, w, e),
            kind => {
                if let Some(text) = e.text() {
                    if kind == Some("cmd") {
                        ev_log(doc, x, w, &format!("$ {text}"), t.muted);
                    } else {
                        ev_log(doc, x, w, text, if kind == Some("stderr") { t.danger } else { t.muted });
                    }
                }
            }
        }
    }
}
