//! Port of app/screen_mail_wake_view.c: the page (route errors and cooldowns, the save interlock, caps and rules) and
//! the header with its Save button.

use super::internal::*;
use crate::canvas::font_height;
use crate::doc::{ButtonStyle, Doc};
use crate::screens::{HeaderButton, HeaderInfo};
use crate::theme::{DT_SINGLELINE, DT_WORDBREAK, FontId, px, theme};
use briareus_core::mail_wake::{
    MAIL_WAKE_CAP_LABELS, MAIL_WAKE_CAPS, MAIL_WAKE_FILTER_LABELS, MAIL_WAKE_FILTERS, MAIL_WAKE_LIMIT, mail_wake_active,
    mail_wake_mailbox_usable,
};
use windows::Win32::Foundation::RECT;

const HINTS: [&str; MAIL_WAKE_FILTERS] = [
    "One exact address in To/Cc; empty matches any.",
    "One exact sender address; empty matches any except this mailbox itself.",
    "Case-insensitive text in the subject; empty matches any. At most 320 UTF-16 characters.",
];
const NAMES: [&str; MW_ROUTES] = ["Wake rules", "Mailboxes", "Project mail tools", "Save"];

impl MailWakeScreen {
    /// A field's label and the box its Edit sits in; records where the Edit goes.
    fn field(&mut self, doc: &mut Doc, width: i32, index: usize, label: &str, hint: &str) {
        doc.field_label(0, width, label, theme().ink, Some(hint));
        doc.space(px(6));
        let paint = Box::new(|_: &Doc, _: &crate::doc::Item, cv: &mut crate::canvas::Canvas, rc: &RECT| {
            let t = theme();
            cv.fill_round_rect(rc, px(5), t.field, t.line_strong);
        });
        let id = doc.custom(0, width, px(36), paint, MW_FOCUS, index as isize);
        let r = doc.items[id].rc;
        let fh = font_height(FontId::Body);
        let top = r.top + (r.bottom - r.top - fh) / 2;
        self.rects[index] = RECT { left: r.left + px(10), top, right: r.right - px(10), bottom: top + fh };
        self.laid[index] = true;
        doc.space(px(14));
    }

    fn usable_count(&self) -> usize {
        self.accounts.accounts.iter().filter(|a| mail_wake_mailbox_usable(&self.accounts, a.id)).count()
    }

    fn rule(&mut self, doc: &mut Doc, width: i32, row: usize) {
        let t = theme();
        let r = self.draft.rules.at(row);
        let on = r.get("enabled").bool_is(true);
        let account = r.get("account").int_or(0);
        let label = format!("Rule {} \u{00B7} {}", row + 1, if on { "on" } else { "off" });
        doc.text(0, width, &label, FontId::BodySemibold, t.ink, DT_SINGLELINE);
        doc.space(px(8));
        let edit = self.editable();
        let usable = mail_wake_mailbox_usable(&self.accounts, account);
        let can_enable = self.fresh[MW_PROJECTS] && self.fresh[MW_ACCOUNTS] && self.tools == 1 && usable;
        let arg = row as isize;
        doc.button(0, 0, if on { "Turn off" } else { "Turn on" }, ButtonStyle::Bordered, MW_TOGGLE, arg, edit && (on || can_enable));
        doc.button(0, 0, "Remove rule", ButtonStyle::Plain, MW_REMOVE, arg, edit);
        doc.space(px(8));
        let mailbox = match self.accounts.find(account) {
            Some(a) => format!("Mailbox: {} ({})", a.label.as_deref().unwrap_or(&a.email), a.email),
            None if account != 0 => format!("Mailbox {account} (unavailable)"),
            None => "Choose a mailbox".to_string(),
        };
        doc.button(0, width, &mailbox, ButtonStyle::Bordered, MW_PICK, arg, edit && self.fresh[MW_ACCOUNTS]);
        if self.picker == row as i32 {
            for b in &self.accounts.accounts {
                if mail_wake_mailbox_usable(&self.accounts, b.id) {
                    doc.button(px(12), width - px(12), &b.email, ButtonStyle::Plain, MW_SELECT, b.id as isize, edit);
                }
            }
        }
        if account != 0 && !usable {
            doc.notice(
                0,
                width,
                "This mailbox cannot currently wake the session. Turn this rule off or choose another mailbox; its saved filters are retained.",
            );
        }
        for f in 0..MAIL_WAKE_FILTERS {
            self.field(doc, width, MAIL_WAKE_CAPS + row * MAIL_WAKE_FILTERS + f, MAIL_WAKE_FILTER_LABELS[f], HINTS[f]);
        }
        doc.space(px(10));
    }

    /// C `mail_wake_layout`.
    pub(crate) fn lay_out(&mut self, doc: &mut Doc) {
        let t = theme();
        self.laid = [false; MW_FIELDS];
        let w = doc.width;
        doc.space(px(16));
        if !self.current() {
            doc.notice(0, w, "This connection or token changed. Reopen Mail wake from the conversation.");
            return;
        }
        let now = now();
        for i in 0..MW_ROUTES {
            if let Some(error) = &self.errors[i] {
                doc.notice(0, w, &format!("{}: {error}", NAMES[i]));
            }
            if crate::store::is_pending(&self.requests[i]) {
                let text = if i == MW_WRITE { "Saving mail wake rules...".to_string() } else { format!("Reading {}...", NAMES[i]) };
                doc.loading(0, w, Some(&text));
            }
            if self.deadline(i) > now {
                doc.notice(0, w, "Retry-After is active. Refresh and Save respect this cooldown.");
            }
        }
        doc.button(0, 0, "Retry / Refresh", ButtonStyle::Bordered, MW_RETRY, 0, !crate::store::is_pending(&self.requests[MW_WRITE]));
        if let Some(notice) = &self.notice {
            doc.notice(0, w, notice);
        }
        let write = self.entry(MW_WRITE);
        let pending = write.get("pending").bool_is(true);
        if pending {
            doc.loading(0, w, Some("Waiting for the previous save to finish; no duplicate save will be sent."));
        }
        let uncertain = write.get("uncertain").bool_is(true);
        let stale = !pending && !self.draft.rules.is_null() && self.draft_epoch != write.get("epoch").num_or(0.0);
        if uncertain || stale {
            doc.notice(
                0,
                w,
                if uncertain {
                    "Save outcome is uncertain. Your draft is kept. Refresh the saved rules, then explicitly use them before saving again."
                } else {
                    "The saved rules changed in another editor. Your draft is kept. Refresh the saved rules, then explicitly use them before saving again."
                },
            );
            let enabled = self.read_current() && self.editable();
            doc.button(0, 0, "Discard draft and use refreshed rules", ButtonStyle::Bordered, MW_RECONCILE, 0, enabled);
            if let Some(record) = &self.record {
                doc.text(0, w, &record.pretty(), FontId::Mono, t.muted, DT_WORDBREAK);
            }
        }
        if self.draft.rules.is_null() {
            return;
        }
        doc.space(px(12));
        doc.text(
            0,
            w,
            "New inbox mail matching every filter of an enabled rule may wake this session. Mail waits behind running turns and questions; closed or failed sessions stay closed. Mail sent by the mailbox itself never wakes it.",
            FontId::Footnote,
            t.muted,
            DT_WORDBREAK,
        );
        doc.space(px(12));
        if self.tools == 0 {
            doc.notice(0, w, "This project's mail tools are off. Disable rules here, or enable tools in project settings.");
        }
        if self.tools < 0 {
            doc.notice(0, w, "Project mail tools could not be confirmed from Settings > Projects.");
        }
        if self.fresh[MW_ACCOUNTS] && self.usable_count() == 0 {
            doc.notice(0, w, "No usable mailbox. Connect and enable a mailbox with an available provider in Settings > Mail.");
        }
        self.field(doc, w, 0, MAIL_WAKE_CAP_LABELS[0], "From 1 to 600. Mail past the cap waits for the next hour.");
        self.field(
            doc,
            w,
            1,
            MAIL_WAKE_CAP_LABELS[1],
            "From 1 to 1000; zero is invalid. Wakes wait after this many automatic turns until an operator speaks.",
        );
        let count = self.draft.rules.count();
        if count == 0 {
            doc.notice(0, w, "No rules. Mail does not wake this session.");
        }
        for i in 0..count {
            self.rule(doc, w, i);
        }
        let add = self.editable()
            && self.fresh[MW_ACCOUNTS]
            && self.fresh[MW_PROJECTS]
            && self.tools == 1
            && self.usable_count() > 0
            && count < MAIL_WAKE_LIMIT;
        doc.button(0, 0, "Add rule", ButtonStyle::Bordered, MW_ADD, 0, add);
        doc.button(0, 0, "Discard changes", ButtonStyle::Plain, MW_DISCARD, 0, self.editable() && self.draft.dirty());
        doc.space(px(40));
    }

    /// C `mail_wake_header`.
    pub(crate) fn fill_header(&mut self, info: &mut HeaderInfo) {
        info.title = "\u{2709} Mail wake".to_string();
        if !self.current() {
            return;
        }
        let state = if crate::store::is_pending(&self.requests[MW_WRITE]) {
            "saving..."
        } else {
            match &self.record {
                None => "not loaded",
                Some(r) if mail_wake_active(r) => "on",
                Some(_) => "off",
            }
        };
        let unsaved = if self.draft.dirty() { " \u{00B7} unsaved" } else { "" };
        info.subtitle = format!("{} \u{00B7} {state}{unsaved}", self.session.display_title());
        info.buttons.push(HeaderButton {
            label: "Save".to_string(),
            glyph: '\u{E74E}',
            action: MW_SAVE,
            prominent: true,
            tip: Some("Save (Ctrl+S)".to_string()),
            enabled: self.savable(),
            ..Default::default()
        });
    }
}
