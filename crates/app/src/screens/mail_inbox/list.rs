//! Port of app/screen_mail_inbox_list.c: the conversation list, grouped by day.

use super::chrome::{account_badge, list_age, sender_parts, subject_of};
use super::internal::*;
use super::widgets::{add_painted, paint_count, paint_dot, paint_tag};
use crate::canvas::{font_height, text_width};
use crate::common::now_seconds;
use crate::doc::{ButtonStyle, Doc};
use crate::store;
use crate::theme::{DT_END_ELLIPSIS, DT_LEFT, DT_RIGHT, DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK, FontId, blend, px, theme};
use briareus_core::mail_group::{MailGroup, mail_groups_build};
use windows::Win32::Foundation::{FILETIME, RECT, SYSTEMTIME};

fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
    RECT { left, top, right, bottom }
}

/// The latest second the C runtime's `localtime` represents (23:59:59, December 31, 3000, UTC); it returns NULL past
/// it and before the epoch.
const LOCALTIME_MAX: i64 = 32_535_215_999;

/// The local calendar day of a Unix second as yyyymmdd, 0 where `localtime` cannot represent it.
pub(crate) fn local_day_key(when: i64) -> i32 {
    use windows::Win32::System::Time::{
        DYNAMIC_TIME_ZONE_INFORMATION, FileTimeToSystemTime, GetDynamicTimeZoneInformation, SystemTimeToTzSpecificLocalTimeEx,
    };
    if !(0..=LOCALTIME_MAX).contains(&when) {
        return 0;
    }
    let u = (when as u64) * 10_000_000 + 116_444_736_000_000_000;
    let ft = FILETIME { dwLowDateTime: u as u32, dwHighDateTime: (u >> 32) as u32 };
    let (mut utc, mut local) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    let mut tz = DYNAMIC_TIME_ZONE_INFORMATION::default();
    // SAFETY: plain structs on the stack.
    unsafe {
        if FileTimeToSystemTime(&ft, &mut utc).is_err() {
            return 0;
        }
        GetDynamicTimeZoneInformation(&mut tz);
        if SystemTimeToTzSpecificLocalTimeEx(Some(&tz), &utc, &mut local).is_err() {
            local = utc;
        }
    }
    i32::from(local.wYear) * 10000 + i32::from(local.wMonth) * 100 + i32::from(local.wDay)
}

/// C `screen_mail_inbox_day_key`: a finite receivedAt past year 3000 still parses, and lays out as undated.
pub(crate) fn day_key(ms: f64) -> i32 {
    if ms <= 0.0 {
        return 0;
    }
    local_day_key((ms / 1000.0) as i64)
}

fn day_title(key: i32) -> String {
    if key == 0 {
        return "UNDATED".to_string();
    }
    let now = now_seconds();
    if key == local_day_key(now) {
        return "TODAY".to_string();
    }
    if key == local_day_key(now - 86400) {
        return "YESTERDAY".to_string();
    }
    const MON: [&str; 12] = ["JAN", "FEB", "MAR", "APR", "MAY", "JUN", "JUL", "AUG", "SEP", "OCT", "NOV", "DEC"];
    let (month, day) = ((key / 100) % 100, key % 100);
    if !(1..=12).contains(&month) {
        return "UNDATED".to_string();
    }
    format!("{} {day}", MON[(month - 1) as usize])
}

fn layout_day(doc: &mut Doc, x: i32, w: i32, day: i32, convos: i32, messages: i32) {
    let t = theme();
    let title = day_title(day);
    let meta = format!(
        "{convos} conversation{}, {messages} message{}",
        if convos == 1 { "" } else { "s" },
        if messages == 1 { "" } else { "s" }
    );
    let (y, h) = (doc.y, font_height(FontId::Caption));
    let tw = text_width(&title, FontId::CaptionSemibold) + px(10);
    let tr = rect(x + px(8), y, x + px(8) + tw, y + h);
    doc.text_at(&tr, &title, FontId::CaptionSemibold, t.muted, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
    let mr = rect(tr.right, y, x + w, y + h);
    doc.text_at(&mr, &meta, FontId::Caption, t.muted, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
    doc.y = y + h + px(6);
}

impl Inbox {
    /// The groups of the loaded messages as the current grouping makes them.
    pub(crate) fn groups(&self) -> Vec<MailGroup> {
        mail_groups_build(&self.messages.messages, self.group == GROUP_THREADS)
    }

    /// Whether the People/Notifications/All split shows the conversation (C `screen_mail_inbox_convo_shown`).
    pub(crate) fn convo_shown(&self, c: &MailGroup) -> bool {
        match self.kind {
            KIND_ALL => true,
            KIND_NOTES => c.notification,
            _ => !c.notification,
        }
    }

    fn convo_open(&self, c: &MailGroup) -> bool {
        let Some(id) = self.selected_id.as_deref() else { return false };
        c.members.iter().any(|&k| {
            let m = &self.messages.messages[k];
            m.account_id == self.selected_account && m.id == id
        })
    }

    /// The primary of the conversation holding message `message` (C `screen_mail_inbox_convo_primary_for`).
    pub(crate) fn convo_primary_for(&self, message: usize) -> usize {
        let mut primary = message;
        for g in self.groups() {
            if g.members.contains(&message) {
                primary = g.primary;
            }
        }
        primary
    }

    /// C `screen_mail_inbox_convo_for_selection`.
    pub(crate) fn convo_for_selection<'a>(&self, rows: &'a [MailGroup]) -> Option<&'a MailGroup> {
        rows.iter().find(|c| self.convo_open(c))
    }

    fn layout_row(&mut self, doc: &mut Doc, x: i32, w: i32, c: &MailGroup) {
        let t = theme();
        let m = &self.messages.messages[c.primary];
        let open = self.convo_open(c);
        let focused = self.focus_message == c.primary as i32;
        let fill = if open { blend(t.accent, t.canvas, if t.dark { 0.20 } else { 0.10 }) } else { t.canvas };
        let border = if open {
            t.line_strong
        } else if focused {
            t.accent_dim
        } else {
            fill
        };
        let top = doc.y;
        let sender_h = font_height(FontId::Body);
        let subject_h = sender_h;
        let snippet = m.snippet.as_deref().filter(|s| !s.is_empty());
        let snip_h = if snippet.is_some() { font_height(FontId::Footnote) } else { 0 };
        let row_h = px(10) + sender_h + px(2) + subject_h + if snippet.is_some() { px(2) + snip_h } else { 0 } + px(10);
        let chip = (c.members.len() > 1).then(|| format!("{} in thread", c.members.len()));
        let chip_w = chip.as_deref().map_or(0, |c| text_width(c, FontId::Caption2) + px(12));
        let bx = doc.box_begin(x, w, 0, fill, border, px(10));
        // The subject item has to follow the box immediately: selecting a row clicks the item before its subject.
        let (ix, iw) = (x + px(22), w - px(34));
        let subject_y = top + px(10) + sender_h + px(2);
        let sr = rect(ix, subject_y, ix + iw - if chip_w != 0 { chip_w + px(6) } else { 0 }, subject_y + subject_h);
        let bold = if open || c.unread { FontId::BodySemibold } else { FontId::Body };
        doc.text_at(&sr, subject_of(m), bold, t.ink, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
        let (name, _) = sender_parts(&m.sender);
        let age = list_age(m.received_at);
        let age_w = if age.is_empty() { 0 } else { text_width(&age, FontId::Caption) };
        let nr = rect(ix, top + px(8), ix + iw - if age_w != 0 { age_w + px(8) } else { 0 }, top + px(8) + sender_h);
        let name_font = if c.unread || open { FontId::BodySemibold } else { FontId::Body };
        doc.text_at(&nr, &name, name_font, t.ink, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
        if age_w != 0 {
            let ar = rect(ix + iw - age_w, nr.top, ix + iw, nr.bottom);
            doc.text_at(&ar, &age, FontId::Caption, t.muted, DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
        }
        if c.unread {
            let dr = rect(x + px(6), nr.top, x + px(18), nr.bottom);
            add_painted(doc, &dr, paint_dot, None, None);
        }
        if let Some(chip) = chip {
            let cr = rect(ix + iw - chip_w, subject_y + px(1), ix + iw, subject_y + subject_h - px(1));
            add_painted(doc, &cr, paint_count, None, Some(chip));
        }
        if let Some(snippet) = snippet {
            let badge = account_badge(self.accounts.find(m.account_id));
            let bw = (text_width(&badge, FontId::TinySemibold) + px(10)).max(px(24));
            let sy = subject_y + subject_h + px(2);
            let br = rect(ix, sy, ix + bw, sy + snip_h);
            add_painted(doc, &br, paint_tag, None, Some(badge));
            let sn = rect(ix + bw + px(6), sy, ix + iw, sy + snip_h);
            doc.text_at(&sn, snippet, FontId::Footnote, t.muted, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
        }
        if focused {
            self.focus_y = top;
        }
        if open {
            self.open_y = top;
        }
        doc.y = top + row_h;
        doc.box_end(bx, 0);
        if store::supports("mail_message") {
            doc.box_action(bx, ACT_SELECT, c.primary as isize);
        }
        doc.y += px(4);
    }

    /// C `screen_mail_inbox_layout_list`.
    pub(crate) fn layout_list(&mut self, doc: &mut Doc, rows: &[MailGroup], x: i32, w: i32, available: bool) {
        let t = theme();
        let reading = store::is_pending(&self.list_read);
        if let Some(e) = &self.list_error {
            doc.notice(x, w, e);
            doc.button(x, 0, "Retry list", ButtonStyle::Bordered, ACT_RETRY_LIST, 0, available && !reading);
            doc.space(px(8));
        }
        if reading {
            doc.loading(x, w, Some("Loading messages..."));
            doc.space(px(6));
        }
        if self.loaded && self.messages.messages.is_empty() {
            let text = if self.messages.next_cursor.is_some() {
                "No readable messages on the loaded pages. Load older messages to keep looking."
            } else {
                "No synced messages match these filters."
            };
            doc.text(x, w, text, FontId::Body, t.muted, DT_WORDBREAK);
            doc.space(px(8));
        }
        let mut last_day = -2;
        for i in 0..rows.len() {
            if !self.convo_shown(&rows[i]) {
                continue;
            }
            let day = day_key(self.messages.messages[rows[i].primary].received_at);
            if day != last_day {
                let (mut convos, mut messages) = (0, 0);
                // A hidden conversation between two shown ones on this day is skipped. The tally stops only when the
                // day changes.
                for r in &rows[i..] {
                    if day_key(self.messages.messages[r.primary].received_at) != day {
                        break;
                    }
                    if !self.convo_shown(r) {
                        continue;
                    }
                    convos += 1;
                    messages += r.members.len() as i32;
                }
                layout_day(doc, x, w, day, convos, messages);
                last_day = day;
            }
            self.layout_row(doc, x, w, &rows[i]);
        }
        if self.messages.next_cursor.is_some() {
            let label = self.older_label();
            let bw = text_width(label, FontId::Footnote) + px(28);
            let bx = (x + (w - bw) / 2).max(x);
            doc.space(px(8));
            doc.button(bx, 0, label, ButtonStyle::Bordered, ACT_MORE, 0, available && !reading);
        }
    }
}
