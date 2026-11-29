//! Port of app/screen_mail_inbox_chrome.c: the pinned controls above the list (mailbox, search, sync state, refresh,
//! the People/Notifications/All split and the filter chips), their menus, and the text helpers the rows share.

use super::internal::*;
use super::list::{day_key, local_day_key};
use super::widgets::{add_chip, add_icon, add_painted, chip_span, menu_row, paint_chip, paint_mailbtn, paint_search};
use crate::common::now_seconds;
use crate::doc::Doc;
use crate::screens::Cx;
use crate::theme::{DT_END_ELLIPSIS, DT_RIGHT, DT_SINGLELINE, DT_VCENTER, FontId, format_relative, px, theme};
use briareus_core::mail::{MailAccount, MailMessage};
use briareus_core::mail_group::MailGroup;
use windows::Win32::Foundation::RECT;

fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
    RECT { left, top, right, bottom }
}

/// One of the filter chips; `anchor` 1 is the folder menu's, 2 the grouping menu's.
struct FilterChip<'a> {
    text: &'a str,
    shown: &'a str,
    on: bool,
    accent: bool,
    caret: bool,
    action: i32,
    arg: isize,
    anchor: u8,
    max_w: i32,
}

/// Up to two initials, uppercased, from the starts of words; "?" for none (C `screen_mail_inbox_initials_of`).
pub(crate) fn initials_of(name: &str) -> String {
    let mut out = String::new();
    let mut start = true;
    for &c in name.as_bytes() {
        if out.len() >= 2 {
            break;
        }
        if b" <@.-_".contains(&c) {
            start = true;
            continue;
        }
        if start && c.is_ascii_alphabetic() {
            out.push(c.to_ascii_uppercase() as char);
            start = false;
        }
    }
    if out.is_empty() {
        out.push('?');
    }
    out
}

/// A sender's display name and address (C `screen_mail_inbox_sender_parts`).
pub(crate) fn sender_parts(sender: &str) -> (String, String) {
    let lt = sender.find('<');
    let gt = lt.and_then(|lt| sender[lt..].find('>').map(|g| g + lt));
    let (mut name, email) = match (lt, gt) {
        (Some(lt), Some(gt)) if gt > lt + 1 => {
            let email = sender[lt + 1..gt].to_string();
            let n = sender[..lt].trim_end_matches([' ', '\t']);
            (if n.is_empty() { email.clone() } else { n.to_string() }, email)
        }
        _ => (if sender.is_empty() { "Unknown sender".to_string() } else { sender.to_string() }, sender.to_string()),
    };
    if name.is_empty() {
        name = if email.is_empty() { "Unknown sender".to_string() } else { email.clone() };
    }
    (name, email)
}

/// A short tag for the account: its label when that is a short word, else initials (C
/// `screen_mail_inbox_account_badge`).
pub(crate) fn account_badge(a: Option<&MailAccount>) -> String {
    let label = a.and_then(|a| a.label.as_deref()).filter(|l| !l.is_empty());
    if let Some(label) = label
        && label.len() <= 4
        && !label.contains(' ')
    {
        return label.to_ascii_uppercase();
    }
    initials_of(label.unwrap_or_else(|| a.map_or("", |a| a.email.as_str())))
}

/// The list's relative age without " ago" (C `screen_mail_inbox_list_age`).
pub(crate) fn list_age(ms: f64) -> String {
    if ms <= 0.0 {
        return String::new();
    }
    let rel = format_relative((ms / 1000.0) as i64);
    match rel.strip_suffix(" ago") {
        Some(short) if rel.len() > 4 => short.to_string(),
        _ => rel,
    }
}

/// C `screen_mail_inbox_subject_of`.
pub(crate) fn subject_of(m: &MailMessage) -> &str {
    m.subject.as_deref().filter(|s| !s.is_empty()).unwrap_or("(No subject)")
}

impl Inbox {
    /// Whether `m` is the selected message (C `screen_mail_inbox_row_open`).
    pub(crate) fn row_open(&self, m: &MailMessage) -> bool {
        self.selected_id.as_deref().is_some_and(|id| self.selected_account == m.account_id && id == m.id)
    }

    fn sync_label(&self) -> String {
        let (mut latest, mut syncing, mut any) = (0.0f64, false, false);
        for a in &self.accounts.accounts {
            if self.filter.account != 0 && a.id != self.filter.account {
                continue;
            }
            any = true;
            syncing |= a.syncing;
            if a.last_sync_at > latest {
                latest = a.last_sync_at;
            }
        }
        if !any {
            return if self.accounts_loaded { "Not synced" } else { "" }.to_string();
        }
        if syncing && latest <= 0.0 {
            return "Syncing...".to_string();
        }
        if latest <= 0.0 {
            return "Not synced".to_string();
        }
        let sec = (now_seconds() - (latest / 1000.0) as i64) as f64;
        if sec < 45.0 {
            return "Synced just now".to_string();
        }
        if sec < 3600.0 {
            let mins = ((sec / 60.0) as i32).max(1);
            return format!("Synced {mins} min ago");
        }
        format!("Synced {}", format_relative((latest / 1000.0) as i64))
    }

    fn unread_total(&self) -> i32 {
        self.accounts
            .accounts
            .iter()
            .filter(|a| self.filter.account == 0 || a.id == self.filter.account)
            .filter(|a| a.unread > 0)
            .map(|a| a.unread)
            .sum()
    }

    fn mailbox_caption(&self) -> String {
        if self.filter.account == 0 {
            return "All mailboxes".to_string();
        }
        let Some(a) = self.accounts.find(self.filter.account) else { return "All mailboxes".to_string() };
        match a.label.as_deref().filter(|l| !l.is_empty()) {
            Some(label) => label.to_string(),
            None => a.email.clone(),
        }
    }

    fn folder_caption(&self) -> String {
        if let Some(label) = self.filter.label.as_deref().filter(|l| !l.is_empty()) {
            return format!("Folder: {label}");
        }
        match self.filter.inbox {
            1 => "Folder: Inbox",
            0 => "Folder: Outside",
            _ => "Folder: Any",
        }
        .to_string()
    }

    fn group_caption(&self) -> &'static str {
        if self.filter.thread.as_deref().is_some_and(|t| !t.is_empty()) {
            return "Thread filter";
        }
        if self.group == GROUP_THREADS { "Group threads and duplicates" } else { "Separate messages" }
    }

    /// "Load yesterday" while the oldest loaded message is still from the local today (C
    /// `screen_mail_inbox_older_label`).
    pub(crate) fn older_label(&self) -> &'static str {
        if self.messages.messages.is_empty() || self.messages.next_cursor.is_none() {
            return "Load older messages";
        }
        let mut oldest = 0.0f64;
        for m in &self.messages.messages {
            let t = m.received_at;
            if t > 0.0 && (oldest <= 0.0 || t < oldest) {
                oldest = t;
            }
        }
        if day_key(oldest) == local_day_key(now_seconds()) { "Load yesterday" } else { "Load older messages" }
    }

    /// Unread, Starred, Folder, Grouping and Reset. They share the kind-chip line when the run fits, and wrap inside
    /// `w` when it does not. Returns the last line's top.
    #[allow(clippy::too_many_arguments)]
    fn layout_filters(&self, doc: &mut Doc, x: i32, w: i32, fy: i32, fh: i32, kind_w: i32, anchors: &mut Anchors) -> i32 {
        let folder = self.folder_caption();
        let group = self.group_caption();
        let label = self.filter.label.as_deref().is_some_and(|l| !l.is_empty());
        let chip = |text, shown, on, accent, caret, action, arg: i32, anchor, max_w| FilterChip { text, shown, on, accent, caret, action, arg: arg as isize, anchor, max_w };
        let specs = [
            chip("Unread only", "Unread only", self.filter.unread == 1, false, false, ACT_UNREAD, 0, 0, 0),
            chip("Starred", "Starred", self.filter.starred == 1, false, false, ACT_STARRED, 0, 0, 0),
            chip("Folder", &folder, self.menu == MENU_FOLDER || self.filter.inbox >= 0 || label, false, true, ACT_MENU, MENU_FOLDER, 1, px(220)),
            chip("Grouping", group, self.menu == MENU_GROUP, false, true, ACT_MENU, MENU_GROUP, 2, 0),
            chip("Reset filters", "Reset", false, true, false, ACT_RESET, 0, 0, 0),
        ];
        let gap = px(8);
        let mut widths = [0i32; 5];
        let mut filters = 0;
        for (i, s) in specs.iter().enumerate() {
            let mut span = chip_span(s.shown, s.accent, s.caret);
            if s.max_w > 0 && span > s.max_w {
                span = s.max_w;
            }
            if span > w {
                span = w;
            }
            widths[i] = span;
            filters += span;
        }
        filters += gap * (specs.len() as i32 - 1);
        let wrap = filters > w;
        let fx = x + w - filters;
        let same = !wrap && fx >= x + kind_w + px(16);
        let mut cy = if same { fy } else { fy + fh + gap };
        let mut cx = if wrap { x } else { fx };
        if cx < x {
            cx = x;
        }
        for (i, s) in specs.iter().enumerate() {
            if wrap && cx > x && cx + widths[i] > x + w {
                cx = x;
                cy += fh + gap;
            }
            let tw = add_chip(doc, cx, cy, fh, s.text, s.shown, s.on, s.accent, s.caret, s.action, s.arg, widths[i]);
            let r = rect(cx, cy, cx + tw, cy + fh);
            match s.anchor {
                1 => anchors.folder = r,
                2 => anchors.group = r,
                _ => {}
            }
            cx += tw + gap;
        }
        cy
    }

    /// C `screen_mail_inbox_layout_chrome`.
    pub(crate) fn layout_chrome(&self, doc: &mut Doc, x: i32, w: i32, rows: &[MailGroup], available: bool, anchors: &mut Anchors) {
        let t = theme();
        let notes = rows.iter().filter(|r| r.notification).count() as i32;
        let people = rows.len() as i32 - notes;
        let (h, y, gap) = (px(34), doc.y, px(8));
        let refresh_w = h;
        let (mut sync_w, mut box_w) = (px(156), px(210));
        let narrow = w < px(620);
        if narrow {
            box_w = w - refresh_w - gap;
            sync_w = 0;
        }
        let search_x = x + box_w + gap;
        let mut search_r = x + w - sync_w - refresh_w - gap * 2;
        if !narrow && search_r < search_x + px(120) {
            sync_w = px(120);
            search_r = x + w - sync_w - refresh_w - gap * 2;
        }
        if !narrow && search_r < search_x + px(40) {
            search_r = search_x + px(40);
        }
        let mb = MailBtn { shown: self.mailbox_caption(), unread: self.unread_total(), on: self.menu == MENU_MAILBOX };
        let mrc = rect(x, y, x + box_w, y + h);
        anchors.mailbox = mrc;
        let mi = add_painted(doc, &mrc, paint_mailbtn, Some(Box::new(mb)), Some("Mailbox".to_string()));
        {
            let it = &mut doc.items[mi];
            it.action = ACT_MENU;
            it.arg = MENU_MAILBOX as isize;
            it.hand = true;
        }
        let placeholder = if self.filter.account != 0 { "Search this mailbox" } else { "Search sender, subject or snippet" };
        let sd = SearchData { shown: self.filter.q.clone().unwrap_or_else(|| placeholder.to_string()), placeholder: self.filter.q.is_none() };
        let src = if narrow { rect(x, y + h + gap, x + w, y + h * 2 + gap) } else { rect(search_x, y, search_r, y + h) };
        let si = add_painted(doc, &src, paint_search, Some(Box::new(sd)), Some("Search".to_string()));
        {
            let it = &mut doc.items[si];
            it.action = ACT_Q;
            it.hand = true;
            it.tip = Some("Search sender, subject or snippet".to_string());
        }
        let sync = self.sync_label();
        let sy = rect(search_r + gap, y, x + w - refresh_w - gap, y + h);
        if !narrow {
            doc.text_at(&sy, &sync, FontId::Caption, t.muted, DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
        }
        let rr = rect(x + w - refresh_w, y, x + w, y + h);
        add_icon(doc, &rr, '\u{E72C}', false, !available, "Refresh", if available { ACT_SYNC } else { 0 }, Some("Refresh mail"));
        let caps = [format!("People {people}"), format!("Notifications {notes}"), format!("All {}", people + notes)];
        let names = ["People", "Notifications", "All"];
        let fh = px(30);
        let fy = y + h + px(10) + if narrow { h + gap } else { 0 };
        let widths: Vec<i32> = caps.iter().map(|c| chip_span(c, false, false)).collect();
        let total: i32 = widths.iter().sum();
        let mut sx = x;
        for i in 0..3 {
            let rc = rect(sx, fy, sx + widths[i], fy + fh);
            let d = ChipData { shown: caps[i].clone(), on: self.kind == i as i32, accent: false, caret: false };
            let ci = add_painted(doc, &rc, paint_chip, Some(Box::new(d)), Some(names[i].to_string()));
            let it = &mut doc.items[ci];
            it.action = ACT_KIND;
            it.arg = i as isize;
            it.hand = true;
            sx += widths[i] + px(4);
        }
        let filter_y = self.layout_filters(doc, x, w, fy, fh, total + px(8), anchors);
        doc.y = filter_y + fh + px(12);
    }

    /// The open menu under its anchor; the y below it (C `screen_mail_inbox_layout_menu`).
    pub(crate) fn layout_menu(&self, cx: &Cx, doc: &mut Doc, anchors: &Anchors) -> i32 {
        if self.menu == MENU_NONE {
            return self.chrome_bottom;
        }
        let t = theme();
        let anchor = match self.menu {
            MENU_MAILBOX => anchors.mailbox,
            MENU_FOLDER => anchors.folder,
            _ => anchors.group,
        };
        let mw = px(280);
        let mut x = anchor.left;
        if x + mw > doc.width - px(8) {
            x = doc.width - px(8) - mw;
        }
        if x < px(8) {
            x = px(8);
        }
        // Menu rows are scrolling items, after the pin. Their document y has to include the scroll offset or they
        // paint and hit above the pinned chrome. The page keeps the unshifted height; a scroll change dismisses the
        // menu.
        let scroll = cx.pane().map_or(0, |p| p.scroll_y().max(0));
        let top = self.chrome_bottom + scroll;
        let mut y = top + px(6);
        doc.y = top;
        let bx = doc.box_begin(x, mw, 0, t.raise, t.line, px(8));
        let (rx, rw) = (x + px(4), mw - px(8));
        let no_label = self.filter.label.as_deref().is_none_or(str::is_empty);
        if self.menu == MENU_MAILBOX {
            y += menu_row(doc, rx, y, rw, "All mailboxes", self.filter.account == 0, ACT_ACCOUNT, 0);
            for a in &self.accounts.accounts {
                let readable = self.accounts.readable(a.id);
                let shown = if readable { a.email.clone() } else { format!("{} \u{00B7} sign in", a.email) };
                y += menu_row(doc, rx, y, rw, &shown, a.id == self.filter.account, if readable { ACT_ACCOUNT } else { 0 }, a.id as isize);
            }
        } else if self.menu == MENU_FOLDER {
            y += menu_row(doc, rx, y, rw, "Any", self.filter.inbox < 0 && no_label, ACT_INBOX, -1);
            y += menu_row(doc, rx, y, rw, "Inbox", self.filter.inbox == 1 && no_label, ACT_INBOX, 1);
            y += menu_row(doc, rx, y, rw, "Outside inbox", self.filter.inbox == 0 && no_label, ACT_INBOX, 0);
            y += menu_row(doc, rx, y, rw, "Exact label...", !no_label, ACT_LABEL, 0);
        } else {
            // The thread id is a server filter and does not change group. Check the group the rows actually use.
            y += menu_row(doc, rx, y, rw, "Group threads and duplicates", self.group == GROUP_THREADS, ACT_GROUP, GROUP_THREADS as isize);
            y += menu_row(doc, rx, y, rw, "Separate messages", self.group == GROUP_EACH, ACT_GROUP, GROUP_EACH as isize);
            let thread = self.filter.thread.as_deref().is_some_and(|t| !t.is_empty());
            y += menu_row(doc, rx, y, rw, "Exact thread...", thread, ACT_THREAD, 0);
        }
        y += px(6);
        doc.y = y;
        doc.box_end(bx, 0);
        doc.y = y - scroll;
        doc.y
    }
}
