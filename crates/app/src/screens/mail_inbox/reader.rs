//! Port of app/screen_mail_inbox_reader.c: the reader card, which shows the selected conversation oldest first with
//! the opened message's literal body, its attachments' metadata and the provider and reply commands.

use super::chrome::{account_badge, initials_of, sender_parts, subject_of};
use super::internal::*;
use super::widgets::{add_command, add_icon, add_painted, paint_avatar, paint_tag};
use crate::canvas::{Canvas, font_height, text_width};
use crate::doc::{ButtonStyle, Doc, Item};
use crate::screens::Cx;
use crate::store;
use crate::theme::{DT_END_ELLIPSIS, DT_LEFT, DT_RIGHT, DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK, FontId, format_relative, px, theme};
use briareus_core::mail::{MailAttachment, mail_message_web_url_safe};
use briareus_core::mail_group::MailGroup;
use windows::Win32::Foundation::RECT;

fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
    RECT { left, top, right, bottom }
}

const NO_BODY: &str = "No plain-text body is available in the synced copy.";
const TRUNCATED: &str = "The server truncated this body. Open at the provider to read the complete message.";

/// An attachment row's payload (C `AttachRow`).
struct AttachRow {
    name: String,
    meta: String,
}

fn paint_attach(_doc: &Doc, it: &Item, cv: &mut Canvas, rc: &RECT) {
    let t = theme();
    let Some(d) = it.data.as_ref().and_then(|d| d.downcast_ref::<AttachRow>()) else { return };
    let mut chip = *rc;
    chip.right = chip.left + px(36);
    chip.bottom = (chip.top + px(36)).min(rc.bottom);
    cv.fill_round_rect(&chip, px(6), t.field, t.line);
    cv.draw_glyph('\u{E8A5}', &chip, FontId::IconSmall, t.muted);
    let tx = chip.right + px(10);
    let mut n = rect(tx, rc.top, rc.right, rc.top + px(18));
    let nb = n.bottom;
    cv.draw_text(&d.name, &mut n, FontId::CaptionSemibold, t.ink, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
    let mut m = rect(tx, nb, rc.right, rc.bottom);
    cv.draw_text(&d.meta, &mut m, FontId::Caption2, t.muted, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
}

fn layout_attachment(doc: &mut Doc, x: i32, w: i32, a: &MailAttachment) {
    let name = a.name.as_deref().unwrap_or("Unnamed");
    let kind = a.mime_type.as_deref().unwrap_or("Unknown type");
    let d = AttachRow { name: name.to_string(), meta: format!("{kind}  \u{00B7}  {:.0} bytes", a.size) };
    let i = doc.custom(x, w, px(36), Box::new(paint_attach), 0, 0);
    let it = &mut doc.items[i];
    it.data = Some(Box::new(d));
    it.text = Some(format!("{name} | {kind} | {:.0} bytes", a.size));
}

/// Makes item `i` open message `index` (C `action = ACT_SELECT; arg = index; hand = true`).
fn selects(doc: &mut Doc, i: usize, index: usize) {
    let it = &mut doc.items[i];
    it.action = ACT_SELECT;
    it.arg = index as isize;
    it.hand = true;
}

impl Inbox {
    fn layout_block(&mut self, doc: &mut Doc, x: i32, w: i32, index: usize) {
        let t = theme();
        let m = self.messages.messages[index].clone();
        let selected = self.row_open(&m);
        if selected {
            self.reader_block_y = doc.y;
            self.reader_block_first = self.reader_blocks == 0;
        }
        self.reader_blocks += 1;
        let opened = if selected { self.body.clone() } else { None };
        let full = opened.as_ref().unwrap_or(&m);
        let (name, email) = sender_parts(if full.sender.is_empty() { &m.sender } else { &full.sender });
        let account = self.accounts.find(m.account_id);
        let mine = account.is_some_and(|a| !a.email.is_empty() && !email.is_empty() && email.eq_ignore_ascii_case(&a.email));
        let (y, av) = (doc.y, px(32));
        let initials = initials_of(&name);
        let ar = rect(x, y, x + av, y + av);
        let ai = add_painted(doc, &ar, paint_avatar, Some(Box::new(Avatar { initials: initials.clone(), mine })), Some(initials));
        let can_select = !selected && store::supports("mail_message");
        if can_select {
            selects(doc, ai, index);
        }
        let when = if full.received_at != 0.0 { full.received_at } else { m.received_at };
        let age = if when != 0.0 { format_relative((when / 1000.0) as i64) } else { String::new() };
        let age_w = if age.is_empty() { 0 } else { text_width(&age, FontId::Caption) };
        let who = if email.is_empty() || email == name { name.clone() } else { format!("{name}   {email}") };
        let nr = rect(x + av + px(10), y, x + w - if age_w != 0 { age_w + px(8) } else { 0 }, y + px(18));
        let ni = doc.text_at(&nr, &who, FontId::BodySemibold, t.ink, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
        if can_select {
            selects(doc, ni, index);
        }
        if age_w != 0 {
            let tr = rect(x + w - age_w, y, x + w, y + px(18));
            doc.text_at(&tr, &age, FontId::Caption, t.muted, DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
        }
        let to = (!full.to.is_empty()).then(|| full.to.clone());
        if let Some(to) = &to {
            let lr = rect(nr.left, y + px(18), x + w, y + px(36));
            doc.text_at(&lr, &format!("to {to}"), FontId::Caption, t.muted, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
        }
        doc.y = y + if to.is_some() { px(44) } else { px(36) };
        if let Some(body) = opened {
            self.reader_body_y = doc.y;
            let text = body.text.as_deref().filter(|s| !s.is_empty()).unwrap_or(NO_BODY);
            doc.text(x, w, text, FontId::Body, t.ink, DT_WORDBREAK);
            self.reader_body_bottom = doc.y;
            if !body.cc.is_empty() {
                doc.space(px(6));
                doc.text(x, w, &format!("Cc  {}", body.cc), FontId::Caption, t.muted, DT_WORDBREAK);
            }
            if !body.reply_to.is_empty() {
                doc.text(x, w, &format!("Reply-To  {}", body.reply_to), FontId::Caption, t.muted, DT_WORDBREAK);
            }
            if body.truncated {
                doc.space(px(8));
                doc.notice(x, w, TRUNCATED);
            }
            if !body.attachments.is_empty() {
                doc.space(px(12));
                doc.section(x, w, "Attachments");
                doc.space(px(6));
            }
            for a in &body.attachments {
                layout_attachment(doc, x, w, a);
                doc.space(px(6));
            }
        } else {
            let preview = m.snippet.as_deref().filter(|s| !s.is_empty()).unwrap_or("Open this message");
            let i = doc.text(x, w, preview, FontId::Body, t.muted, DT_WORDBREAK);
            if store::supports("mail_message") {
                selects(doc, i, index);
            }
        }
    }

    /// C `screen_mail_inbox_layout_reader`.
    pub(crate) fn layout_reader(&mut self, cx: &Cx, doc: &mut Doc, rows: &[MailGroup], x: i32, w: i32, available: bool) {
        let t = theme();
        let pad = px(20);
        let bx = doc.box_begin(x, w, pad, t.raise, t.line, px(12));
        let (ix, iw) = (x + pad, w - pad * 2);
        if self.selected_id.is_none() {
            doc.text(ix, iw, "Select a conversation", FontId::BodySemibold, t.ink, DT_LEFT | DT_SINGLELINE);
            doc.space(px(4));
            doc.text(ix, iw, "Opening a message here leaves it unread at the provider.", FontId::Footnote, t.muted, DT_WORDBREAK);
            doc.box_end(bx, pad);
            doc.space(px(12));
            return;
        }
        let (mut bar, bh) = (doc.y, px(32));
        let mut right = ix + iw;
        let close_rc = rect(ix, bar, ix + bh, bar + bh);
        add_icon(doc, &close_rc, '\u{E711}', false, false, "Close message", ACT_CLOSE, Some("Close message"));
        let url = self.body.as_ref().is_some_and(|b| mail_message_web_url_safe(b.web_url.as_deref()));
        if url {
            right -= bh;
            let rc = rect(right, bar, right + bh, bar + bh);
            add_icon(doc, &rc, '\u{E8A7}', false, false, "Open at provider", ACT_PROVIDER, Some("Open at provider"));
        }
        let native_delete = self.body.is_some() && store::supports("delete_mail_message");
        if url || native_delete {
            let label = if native_delete { "Delete message" } else { "Delete at provider" };
            let bw = text_width(label, FontId::Caption) + px(36);
            // Put the command on its own row in a stacked/narrow reader.
            let mut command_y = bar;
            if bw + bh * 2 + px(16) > iw {
                command_y += bh + px(8);
                right = ix + iw;
            }
            let rc = rect(right - px(8) - bw, command_y, right - px(8), command_y + bh);
            let (action, tip) = if native_delete {
                (if available { ACT_DELETE } else { 0 }, "Move only the selected message to trash")
            } else {
                (
                    ACT_DELETE_PROVIDER,
                    "Open this message in your mailbox to delete it; after the next mail sync, click Refresh to update this list.",
                )
            };
            add_command(doc, &rc, '\u{E74D}', label, action, Some(tip));
            bar = command_y;
        }
        doc.y = bar + bh + px(12);
        if store::is_pending(&self.deletion) {
            doc.loading(ix, iw, Some("Moving message to trash..."));
            doc.space(px(8));
        }
        if let Some(e) = &self.body_error {
            doc.notice(ix, iw, e);
        }
        if store::is_pending(&self.body_read) {
            doc.loading(ix, iw, Some("Loading message body..."));
        } else if self.body.is_none() {
            doc.button(ix, 0, "Retry message", ButtonStyle::Bordered, ACT_RETRY_BODY, 0, available && store::supports("mail_message"));
        }
        if let Some(body) = self.body.clone() {
            let c = self.convo_for_selection(rows);
            let head = c.map_or(&body, |c| &self.messages.messages[c.primary]);
            doc.text(ix, iw, subject_of(head), FontId::Title, t.ink, DT_WORDBREAK);
            doc.space(px(6));
            let badge = account_badge(self.accounts.find(body.account_id));
            let count = c.map_or(1, |c| c.members.len());
            let meta = format!("{count} message{}", if count == 1 { "" } else { "s" });
            let (y, mh) = (doc.y, font_height(FontId::Caption));
            let bw = (text_width(&badge, FontId::TinySemibold) + px(12)).max(px(24));
            let br = rect(ix, y, ix + bw, y + mh);
            add_painted(doc, &br, paint_tag, None, Some(badge));
            let mr = rect(ix + bw + px(8), y, ix + iw, y + mh);
            doc.text_at(&mr, &meta, FontId::Caption, t.muted, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
            doc.y = y + mh + px(10);
            if !body.is_read {
                doc.text(ix, iw, "Unread at provider \u{00B7} Reading here does not mark it read.", FontId::Caption, t.muted, DT_WORDBREAK);
                doc.space(px(10));
            }
            doc.rule(ix, iw);
            doc.space(px(12));
            if let Some(c) = c {
                let members = c.members.clone();
                for (i, &k) in members.iter().enumerate() {
                    self.layout_block(doc, ix, iw, k);
                    if i + 1 < members.len() {
                        doc.space(px(10));
                        doc.rule(ix, iw);
                        doc.space(px(10));
                    }
                }
            } else {
                let index = self.messages.messages.iter().position(|m| self.row_open(m));
                if let Some(index) = index {
                    self.layout_block(doc, ix, iw, index);
                } else {
                    let text = body.text.as_deref().filter(|s| !s.is_empty()).unwrap_or(NO_BODY);
                    doc.text(ix, iw, text, FontId::Body, t.ink, DT_WORDBREAK);
                    if body.truncated {
                        doc.space(px(8));
                        doc.notice(ix, iw, TRUNCATED);
                    }
                    for a in &body.attachments {
                        layout_attachment(doc, ix, iw, a);
                        doc.space(px(6));
                    }
                }
            }
            doc.space(px(20));
            doc.rule(ix, iw);
            doc.space(px(12));
            self.reply_layout(cx, doc, ix, iw);
            doc.text(ix, iw, "Forward, archive and star messages in your mailbox.", FontId::Caption, t.muted, DT_WORDBREAK);
            doc.space(px(8));
            doc.button(ix, 0, "Reply at provider", ButtonStyle::Bordered, ACT_PROVIDER, 0, url);
        }
        if let Some(note) = &self.limit_note {
            doc.space(px(8));
            doc.text(ix, iw, note, FontId::Footnote, t.muted, DT_WORDBREAK);
        }
        doc.box_end(bx, pad);
        doc.space(px(12));
    }
}
