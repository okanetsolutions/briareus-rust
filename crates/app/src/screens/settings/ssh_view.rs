//! Port of app/screen_settings_ssh_view.c: the SSH form's tabs, boxes and pickers, and its header.

use super::internal::*;
use super::ssh::SshForm;
use super::ssh_fields::{field_text, mode_title};
use super::{SSH_FIELDS, g_ssh_tab, ssh_unavailable};
use crate::canvas::font_height;
use crate::common::doc_tab;
use crate::doc::{ButtonStyle, Doc, Paint};
use crate::screens::{Cx, HeaderButton, HeaderInfo};
use crate::store;
use crate::theme::{DT_END_ELLIPSIS, DT_LEFT, DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK, FontId, edit_line_height, px, theme};
use windows::Win32::Foundation::RECT;

struct SshTab {
    title: &'static str,
    glyph: char,
}

const SSH_TABS: [SshTab; ST_COUNT] = [SshTab { title: "SSH server", glyph: '\u{E968}' }, SshTab { title: "Database", glyph: '\u{E1D3}' }];

impl SshForm {
    /// A labelled box with its edit, the hint behind a help icon beside the label; advances.
    fn field(&mut self, doc: &mut Doc, x: i32, w: i32, f: usize) {
        if (f == S_PASSWORD || f == S_SUDO_PASSWORD) && !self.secrets.fields[f - S_PASSWORD].offered {
            return;
        }
        let d = &SSH_FIELDS[f];
        doc.field_label(x, w, d.label, theme().ink, d.hint);
        doc.space(px(6));
        let fid = if d.mono { FontId::Mono } else { FontId::Body };
        let (fh, h) = (edit_line_height(fid), px(36));
        let bx = RECT { left: x, top: doc.y, right: x + w, bottom: doc.y + h };
        let focused = self.focused.clone();
        let paint = Box::new(move |_doc: &Doc, _it: &crate::doc::Item, cv: &mut crate::canvas::Canvas, rc: &RECT| {
            let t = theme();
            cv.fill_round_rect(rc, px(6), t.raise, if focused.get() == f as isize { t.accent_dim } else { t.line });
        });
        let i = doc.add(&bx, Paint::Custom(paint));
        if let Some(it) = doc.item_mut(i) {
            it.arg = f as isize;
            it.action = ACT_SSH_FOCUS;
        }
        let top = bx.top + (h - fh) / 2;
        self.rects[f] = RECT { left: x + px(10), top, right: x + w - px(10), bottom: top + fh };
        self.laid[f] = true;
        doc.y = bx.bottom;
        if f == S_PASSWORD || f == S_SUDO_PASSWORD {
            let secret = f - S_PASSWORD;
            let v = &self.secrets.fields[secret];
            if v.stored || v.remove {
                doc.space(px(6));
                let text = if v.remove { "Undo removal on save" } else { "Remove stored password on save" };
                doc.button(x, w, text, ButtonStyle::Plain, ACT_SSH_SECRET, secret as isize, true);
            }
        }
        doc.space(px(14));
    }

    /// A labelled picker, as the web's `<select>`; advances.
    fn select(&self, doc: &mut Doc, x: i32, w: i32, p: usize, label: &str, hint: &str) {
        doc.field_label(x, w, label, theme().ink, Some(hint));
        doc.space(px(6));
        let bx = RECT { left: x, top: doc.y, right: x + w, bottom: doc.y + px(36) };
        let v = self.picks[p].as_deref();
        let text = if p == SP_MODE {
            mode_title(v)
        } else {
            v.filter(|v| !v.is_empty()).unwrap_or("Choose a project")
        };
        add_select(doc, &bx, text, true, ACT_SSH_PICK, p as isize);
        doc.y = bx.bottom;
        doc.space(px(14));
    }

    fn cell(&mut self, doc: &mut Doc, x: i32, w: i32, cell: usize) {
        match cell {
            C_LABEL => self.field(doc, x, w, S_LABEL),
            C_REPO => self.select(doc, x, w, SP_REPO, "Project", "Only this project's sessions see the server, through their SSH tool."),
            C_HOST => self.field(doc, x, w, S_HOST),
            C_PORT => self.field(doc, x, w, S_PORT),
            C_USER => self.field(doc, x, w, S_USER),
            C_KEY => self.field(doc, x, w, S_KEY),
            C_ENABLED => {
                // Level with the boxes beside it: below where their label sits, centred on their height.
                doc.space(font_height(FontId::Footnote) + px(6));
                let enabled = self.enabled;
                let paint = Box::new(move |doc: &Doc, it: &crate::doc::Item, cv: &mut crate::canvas::Canvas, rc: &RECT| {
                    let t = theme();
                    let hovered = doc.item_hovered(it);
                    let size = px(15);
                    let top = rc.top + (rc.bottom - rc.top - size) / 2;
                    let b = RECT { left: rc.left, top, right: rc.left + size, bottom: top + size };
                    let border = if enabled {
                        t.accent
                    } else if hovered {
                        t.accent_dim
                    } else {
                        t.line_strong
                    };
                    cv.fill_round_rect(&b, px(3), if enabled { t.accent } else { t.field }, border);
                    if enabled {
                        cv.draw_glyph('\u{E73E}', &b, FontId::IconSmall, t.on_accent);
                    }
                    let mut tr = RECT { left: b.right + px(8), top: rc.top, right: rc.right, bottom: rc.bottom };
                    cv.draw_text(
                        "Available to sessions on this project",
                        &mut tr,
                        FontId::Footnote,
                        t.ink,
                        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                    );
                });
                doc.custom(x, w, px(36), paint, ACT_SSH_TOGGLE, 0);
                doc.space(px(14));
            }
            C_MODE => self.select(
                doc,
                x,
                w,
                SP_MODE,
                "Permission mode",
                "Ask shows the exact command in the dashboard for approval. Don't ask anything sends every command immediately.",
            ),
            C_DBHOST => self.field(doc, x, w, S_DBHOST),
            C_DBPORT => self.field(doc, x, w, S_DBPORT),
            C_DBUSER => self.field(doc, x, w, S_DBUSER),
            C_DBPASS => self.field(doc, x, w, S_DBPASS),
            _ => {}
        }
    }

    /// Two cells side by side, each half the width, as the web's `.field-row`; the row is as tall as its taller cell.
    fn row(&mut self, doc: &mut Doc, x: i32, col: i32, left: usize, right: usize) {
        let gap = px(14);
        let half = (col - gap) / 2;
        let top = doc.y;
        self.cell(doc, x, half, left);
        let bottom = doc.y;
        doc.y = top;
        self.cell(doc, x + half + gap, col - half - gap, right);
        if doc.y < bottom {
            doc.y = bottom;
        }
    }

    /// C `screen_settings_ssh_layout`.
    pub(crate) fn layout_form(&mut self, _cx: &Cx, doc: &mut Doc) {
        self.laid = [false; S_COUNT];
        let (col, x) = (doc.width, 0);
        let t = theme();
        if !self.current() {
            doc.notice_box(x, col, "Reopen SSH settings on the current connection.");
            return;
        }
        doc.space(px(8));
        if let Some(why) = ssh_unavailable() {
            doc.space(px(10));
            doc.text(x, col, &why, FontId::Footnote, t.muted, DT_LEFT | DT_WORDBREAK);
            doc.space(px(12));
            return;
        }
        // The tabs, drawn as the other settings forms draw theirs, each with the dot when something on it is not saved
        // yet.
        let (h, mut tx, mut ty) = (px(42), x, doc.y);
        self.tab_dot = false;
        let open = g_ssh_tab();
        for (tab, def) in SSH_TABS.iter().enumerate() {
            let changed = self.dirty && self.tab_changed(tab);
            self.tab_dot |= changed;
            let title = if changed { format!("{} \u{2022}", def.title) } else { def.title.to_string() };
            doc_tab(doc, &mut tx, &mut ty, x, x + col, h, def.glyph, &title, None, tab == open, ACT_SSH_TAB, tab as isize);
        }
        doc.y = ty + h;
        doc.rule(x, col);
        doc.space(px(18));
        if let Some(error) = &self.error {
            doc.notice_box(x, col, error);
            doc.space(px(16));
        }
        if open == ST_SERVER {
            self.row(doc, x, col, C_LABEL, C_REPO);
            self.row(doc, x, col, C_HOST, C_PORT);
            self.row(doc, x, col, C_USER, C_KEY);
            self.field(doc, x, col, S_PASSWORD);
            self.field(doc, x, col, S_SUDO_PASSWORD);
            self.row(doc, x, col, C_MODE, C_ENABLED);
            note(
                doc,
                x,
                col,
                "First verify the server's host key and add it to the Briareus account's known_hosts file. Unknown or changed host keys are refused. SSH configuration aliases and interactive commands are not supported.",
            );
            let issue = self.monitor_offered("issue_ssh_monitor_token");
            let revoke = self.monitor_offered("revoke_ssh_monitor_token");
            if issue || revoke {
                doc.space(px(16));
                doc.section(x, col, "Resource monitoring");
                if self.row.get("monitoringEnabled").bool_is(true) {
                    note(doc, x, col, "Monitoring enabled");
                } else if self.row.get("monitoringEnabled").bool_is(false) {
                    note(doc, x, col, "Monitoring off");
                }
                let enabled = !self.write_pending();
                if issue {
                    doc.button(x, 0, "Enable/rotate monitoring", ButtonStyle::Bordered, ACT_SSH_MONITOR_ISSUE, 0, enabled);
                }
                if revoke {
                    doc.button(x, 0, "Revoke monitoring", ButtonStyle::Plain, ACT_SSH_MONITOR_REVOKE, 0, enabled);
                }
                if issue && let Some(config) = &self.monitor_config {
                    doc.markdown(x, col, "Copy this one-time configuration and follow the [Briareus Monitor installation instructions](https://github.com/nadinyamaui/briareus-monitor) for your SSH server. Keep the configuration private.", FontId::Footnote);
                    let mut block = format!("```json\n{config}\n```\n");
                    doc.markdown(x, col, &block, FontId::Footnote);
                    briareus_core::ssh_settings::wipe_string(&mut block);
                }
            }
        } else if !Self::db_offered() {
            doc.text(
                x,
                col,
                "This Briareus server does not store database logins yet: its API has no GET /settings/ssh/servers/{id}/db-credentials. Update the server, then reconnect.",
                FontId::Footnote,
                t.muted,
                DT_LEFT | DT_WORDBREAK,
            );
        } else {
            // The server's database, reached through a tunnel over SSH to it.
            note(
                doc,
                x,
                col,
                "A MySQL login on this server, stored encrypted. Clients reach the database through an SSH tunnel to this server, at the host and port below as the server itself sees them.",
            );
            doc.space(px(8));
            if let Some(error) = &self.login_error {
                doc.notice_box(x, col, &format!("The stored login could not be read: {error}"));
                doc.space(px(16));
            }
            self.row(doc, x, col, C_DBHOST, C_DBPORT);
            self.row(doc, x, col, C_DBUSER, C_DBPASS);
            if store::is_pending(&self.req_login) {
                note(doc, x, col, "Reading the stored login\u{2026}");
            } else if self.has_login() {
                note(doc, x, col, "A login is stored. Type a password only to change it.");
            }
        }
        doc.space(px(40));
    }

    /// C `screen_settings_ssh_header`.
    pub(crate) fn header_form(&self, info: &mut HeaderInfo) {
        let row = &self.row;
        let (label, host) = (row.get("label").str_nonempty(), row.get("host").str_nonempty());
        let (user, repo) = (row.get("username").str_nonempty(), row.get("repo").str_nonempty());
        if self.id != 0.0 {
            info.title = label.or(host).unwrap_or("SSH server").to_string();
            let port = field_text(row, S_PORT);
            info.subtitle = format!(
                "{}{}{}:{} \u{00B7} {}",
                user.unwrap_or(""),
                if user.is_some() { "@" } else { "" },
                host.unwrap_or(""),
                port,
                repo.unwrap_or("")
            );
        } else {
            info.title = "New SSH server".to_string();
            info.subtitle = "A server a project's agents may run commands on, with approval.".to_string();
        }
        if !store::supports("settings_ssh_servers") {
            return;
        }
        let saving = store::is_pending(&self.req_save);
        let busy = self.write_pending();
        info.buttons.push(HeaderButton {
            label: if saving { "Saving\u{2026}" } else { "Save" }.to_string(),
            glyph: '\u{E74E}',
            action: ACT_SSH_SAVE,
            prominent: true,
            tip: Some("Save this SSH server (Ctrl+S)".to_string()),
            enabled: !busy
                && (self.dirty || self.id == 0.0)
                && store::supports(if self.id != 0.0 { "update_ssh_server" } else { "create_ssh_server" }),
            ..Default::default()
        });
        if self.id == 0.0 {
            return;
        }
        info.buttons.push(HeaderButton {
            glyph: '\u{E8C8}',
            action: ACT_SSH_CLONE,
            enabled: !busy && store::supports("create_ssh_server"),
            tip: Some("Clone into a new SSH server".to_string()),
            ..Default::default()
        });
        info.buttons.push(HeaderButton {
            glyph: '\u{E74D}',
            action: ACT_SSH_DELETE,
            destructive: true,
            enabled: !busy && store::supports("delete_ssh_server"),
            tip: Some("Delete this SSH server".to_string()),
            ..Default::default()
        });
    }
}
