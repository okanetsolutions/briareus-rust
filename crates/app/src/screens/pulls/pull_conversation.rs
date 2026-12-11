//! Port of app/screen_pulls_pull_conversation.c: the description and the Conversation tab's timeline (conversation
//! comments, reviews and the line comments they carry), in GitHub's comment boxes.

use super::internal::*;
use super::pull_header::{conv_read, pull_author};
use super::pull_loading::board_row;
use crate::canvas::{Canvas, text_width};
use crate::doc::{ButtonStyle, Doc};
use crate::screens::Cx;
use crate::store::supports;
use crate::theme::{
    Color, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK, FontId, blend, format_relative, px,
    theme,
};
use briareus_core::board::safe_web_url;
use briareus_core::json::Json;
use briareus_core::markdown::{md_block_images, md_parse, visible_markdown};
use briareus_core::pull_conversation::{
    PullConversationFeed, pull_conversation_time, pull_conversation_timeline, pull_thread_review, pull_thread_root,
};
use windows::Win32::Foundation::RECT;

fn paint_comment_head(d: &CommentHeadData, cv: &mut Canvas, rc: &RECT) {
    let t = theme();
    let tint = blend(t.accent, t.raise, 0.10);
    cv.fill_round_rect(rc, px(7), tint, tint);
    let low = RECT { left: rc.left, top: (rc.top + rc.bottom) / 2, right: rc.right, bottom: rc.bottom };
    cv.fill_rect(&low, tint);
    cv.draw_line(rc.left, rc.bottom - 1, rc.right, rc.bottom - 1, t.line);
    let mut x = rc.left + px(16);
    if let Some(glyph) = d.glyph {
        let g = RECT { left: x, top: rc.top, right: x + px(18), bottom: rc.bottom };
        cv.draw_glyph(glyph, &g, FontId::IconSmall, d.glyph_color);
        x += px(24);
    }
    if !d.author.is_empty() {
        let aw = text_width(&d.author, FontId::FootnoteSemibold);
        let mut a = RECT { left: x, top: rc.top, right: x + aw + px(2), bottom: rc.bottom };
        cv.draw_text(&d.author, &mut a, FontId::FootnoteSemibold, t.ink, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
        x += aw + px(5);
    }
    let mut w = RECT { left: x, top: rc.top, right: rc.right - px(16), bottom: rc.bottom };
    cv.draw_text(&d.when, &mut w, FontId::Footnote, t.muted, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
}

/// Opens a comment box with its header strip; `(box, ix, iw)`: the box to close with `doc.box_end` and its inside
/// (C `screen_pulls_comment_begin`). A header with an action opens the comment on GitHub. An empty `h.author` draws
/// none (the C's NULL).
pub(crate) fn comment_begin(doc: &mut Doc, c: Col, h: CommentHeadData, action: i32, arg: isize) -> (usize, i32, i32) {
    let t = theme();
    let (x, w) = (c.x, c.w);
    let bx = doc.box_begin(x, w, 0, t.raise, t.line, px(8));
    doc.items[bx].hover_fill = false;
    let hi = doc.custom(x + 1, w - 2, px(38), Box::new(move |_, _, cv, rc| paint_comment_head(&h, cv, rc)), action, arg);
    doc.items[hi].hover_fill = false;
    doc.space(px(14));
    (bx, x + px(16), w - px(32))
}

/// The description in its comment box (C `screen_pulls_layout_description`): the pull request's description as GitHub
/// shows it, read from the server's file list when `pull` leaves it out.
pub(crate) fn layout_description(s: &mut PullScreen, _cx: &Cx, doc: &mut Doc, c: Col) {
    let s: &PullScreen = s;
    let t = theme();
    let body = s.pr.get("body").str().or(s.body.as_deref());
    let loading = body.is_none() && !s.body_read && supports("pull_description");
    if body.is_none() && !loading {
        return;
    }
    let author = pull_author(s);
    let did = if author.is_some() { "commented" } else { "Description" };
    let when = match board_row(s).and_then(|r| r.updated_at) {
        Some(at) => format!("{did} \u{00B7} updated {}", format_relative(at)),
        None => did.to_string(),
    };
    let h = CommentHeadData { author: author.unwrap_or("").to_string(), when, glyph: None, glyph_color: Color::default() };
    let (bx, ix, iw) = comment_begin(doc, c, h, 0, 0);
    match body {
        None => {
            doc.text(ix, iw, "Loading the description\u{2026}", FontId::Callout, t.secondary, DT_SINGLELINE);
        }
        Some(body) => {
            let trimmed = visible_markdown(body);
            if !trimmed.is_empty() {
                doc.markdown(ix, iw, &trimmed, FontId::Callout);
            } else {
                doc.text(ix, iw, "No description provided.", FontId::CalloutItalic, t.secondary, DT_WORDBREAK);
            }
        }
    }
    doc.box_end(bx, px(16));
}

// The Conversation tab: GitHub's timeline of conversation comments, reviews and the line comments they carry.

/// A review's verdict as its header words it, with its glyph; `None` for a plain comment review.
fn review_verdict(review: &Json) -> (Option<&'static str>, char, Color) {
    let t = theme();
    let state = review.get("state").str().map(str::to_ascii_lowercase);
    match state.as_deref() {
        Some("approved") => (Some("approved these changes"), '\u{E73E}', t.success),
        Some("changes_requested") => (Some("requested changes"), '\u{E7BA}', t.danger),
        Some("dismissed") => (Some("reviewed (dismissed)"), '\u{E711}', t.secondary),
        _ => (None, '\u{E8BD}', t.muted),
    }
}

fn conv_arg(feed: usize, i: usize) -> isize {
    ((feed as isize) << 24) | i as isize
}

/// The header of a timeline entry: `author did · 3h ago`.
fn conv_head(v: &Json, did: &str, time_field: &str) -> CommentHeadData {
    let at = pull_conversation_time(v, time_field);
    let when = if at != 0 { format!("{did} \u{00B7} {}", format_relative(at)) } else { did.to_string() };
    CommentHeadData { author: v.get("author").str().unwrap_or("Someone").to_string(), when, glyph: None, glyph_color: Color::default() }
}

/// A comment's markdown as GitHub shows it; whether there was any.
fn layout_comment_body(doc: &mut Doc, x: i32, w: i32, v: &Json) -> bool {
    let t = visible_markdown(v.get("body").str().unwrap_or(""));
    let any = !t.is_empty();
    if any {
        doc.markdown(x, w, &t, FontId::Callout);
    }
    any
}

/// A line comment thread: the file and line, then each comment in it with its author and time.
fn layout_thread(lines: &Json, doc: &mut Doc, x: i32, w: i32, root: usize) {
    let t = theme();
    let first = lines.at(root);
    let bx = doc.box_begin(x, w, 0, t.canvas, t.line, px(6));
    doc.items[bx].hover_fill = false;
    doc.space(px(8));
    let path = first.get("path").str().unwrap_or("");
    let line = first.get("line").num().or_else(|| first.get("originalLine").num());
    let place = match line {
        Some(line) => format!("{path}:{}", line as i32),
        None => path.to_string(),
    };
    let pi = doc.text(x + px(12), w - px(24), &place, FontId::MonoSmall, t.secondary, DT_SINGLELINE | DT_END_ELLIPSIS);
    if first.get("url").str().is_some_and(safe_web_url) {
        let it = &mut doc.items[pi];
        it.action = ACT_CONV_URL;
        it.arg = conv_arg(CONV_REVIEW_COMMENTS, root);
        it.hand = true;
    }
    doc.space(px(8));
    doc.rule(x, w);
    for i in 0..lines.count() {
        if pull_thread_root(lines, i) != root {
            continue;
        }
        let cm = lines.at(i);
        doc.space(px(10));
        let (y, h, ix, iw) = (doc.y, px(20), x + px(12), w - px(24));
        let author = cm.get("author").str().unwrap_or("Someone");
        let aw = text_width(author, FontId::FootnoteSemibold).min(iw);
        let a = RECT { left: ix, top: y, right: ix + aw + px(2), bottom: y + h };
        let flags = DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS;
        doc.text_at(&a, author, FontId::FootnoteSemibold, t.ink, flags);
        let at = pull_conversation_time(cm, "createdAt");
        if at != 0 {
            let r = RECT { left: ix + aw + px(8), top: y, right: ix + iw, bottom: y + h };
            doc.text_at(&r, &format_relative(at), FontId::Footnote, t.muted, flags);
        }
        doc.y = y + h + px(4);
        layout_comment_body(doc, ix, iw, cm);
    }
    doc.space(px(10));
    doc.box_end(bx, 0);
}

fn feed_index(feed: PullConversationFeed) -> usize {
    match feed {
        PullConversationFeed::Comments => CONV_COMMENTS,
        PullConversationFeed::Reviews => CONV_REVIEWS,
        _ => CONV_REVIEW_COMMENTS,
    }
}

/// The Conversation tab (C `screen_pulls_layout_conversation`).
pub(crate) fn layout_conversation(s: &mut PullScreen, _cx: &Cx, doc: &mut Doc, c: Col) {
    s.qa_videos.clear();
    let t = theme();
    if let Some(e) = s.conv.iter().find_map(|f| f.error.as_deref()) {
        doc.notice(c.x, c.w, e);
        doc.space(px(12));
    }
    if !conv_read(s) {
        doc.loading(c.x, c.w, Some("Loading the conversation\u{2026}"));
        return;
    }
    let null = Json::Null;
    let (conv, recordings) = (&s.conv, &mut s.qa_videos);
    let items = |k: usize| conv[k].items.as_ref().unwrap_or(&null);
    let (comments, reviews, lines) = (items(CONV_COMMENTS), items(CONV_REVIEWS), items(CONV_REVIEW_COMMENTS));
    let entries = pull_conversation_timeline(comments, reviews, lines);
    for (e, en) in entries.iter().enumerate() {
        let feed = feed_index(en.feed);
        let v = items(feed).at(en.i);
        let action = if v.get("url").str().is_some_and(safe_web_url) { ACT_CONV_URL } else { 0 };
        let arg = conv_arg(feed, en.i);
        if e > 0 {
            doc.space(px(16));
        }
        let bx;
        if feed == CONV_COMMENTS {
            let (b, ix, iw) = comment_begin(doc, c, conv_head(v, "commented", "createdAt"), action, arg);
            bx = b;
            if !layout_comment_body(doc, ix, iw, v) {
                doc.text(ix, iw, "No description provided.", FontId::CalloutItalic, t.secondary, DT_WORDBREAK);
            }
            if crate::screens::video::qa_offered() {
                let body = visible_markdown(v.get("body").str().unwrap_or(""));
                for file in md_parse(&body).iter().flat_map(md_block_images).filter_map(|image| crate::screens::video::qa_file(&image.url)) {
                    if !recordings.contains(&file) {
                        let name = file.rsplit('/').next().unwrap_or(&file);
                        doc.space(px(6));
                        doc.button(ix, 0, &format!("Play {name}"), ButtonStyle::Bordered, ACT_CONV_VIDEO, recordings.len() as isize, true);
                        recordings.push(file);
                    }
                }
            }
        } else if feed == CONV_REVIEWS {
            let (verdict, glyph, color) = review_verdict(v);
            let mut h = conv_head(v, verdict.unwrap_or("reviewed"), "submittedAt");
            h.glyph = Some(glyph);
            h.glyph_color = color;
            let (b, ix, iw) = comment_begin(doc, c, h, action, arg);
            bx = b;
            let mut any = layout_comment_body(doc, ix, iw, v);
            for i in 0..lines.count() {
                if pull_thread_root(lines, i) != i || pull_thread_review(lines, reviews, i) != Some(en.i) {
                    continue;
                }
                if any {
                    doc.space(px(10));
                }
                layout_thread(lines, doc, ix, iw, i);
                any = true;
            }
            if !any {
                doc.space(-px(14));
            }
        } else {
            let (b, ix, iw) = comment_begin(doc, c, conv_head(v, "commented on a line", "createdAt"), action, arg);
            bx = b;
            layout_thread(lines, doc, ix, iw, en.i);
        }
        doc.box_end(bx, px(14));
    }
    if entries.is_empty() {
        doc.text(c.x, c.w, "No comments yet", FontId::Callout, t.secondary, DT_SINGLELINE);
    }
}
