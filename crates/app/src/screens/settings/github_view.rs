//! Port of app/screen_settings_github_view.c: the GitHub account form's fields, the body a save sends, its layout,
//! header and native boxes.

use super::github_internal::*;
use super::internal::*;
use super::repos::{repos_layout, repos_toggle};
use crate::common::doc_tab;
use crate::doc::{Doc, ItemPaint};
use crate::screens::{Cx, HeaderButton, HeaderInfo};
use crate::store;
use crate::theme::{FontId, edit_line_height, px, theme};
use briareus_core::github_account::github_account_scopes;
use briareus_core::json::Json;
use briareus_core::strutil::trim;
use windows::Win32::Foundation::RECT;
use windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow;

const fn field(key: &'static str, label: &'static str, cue: &'static str, hint: &'static str) -> FieldDef {
    FieldDef { key, kind: FieldKind::Text, label, cue: Some(cue), hint: Some(hint), rows: 0, mono: false, choices: &[] }
}

/// C `GITHUB_FIELDS`.
pub const GITHUB_FIELDS: [FieldDef; GH_COUNT] = [
    field("label", "Label", "Acme production", "Leave empty to name it after the verified login."),
    FieldDef {
        mono: true,
        ..field(
            "token",
            "API token",
            "Paste a GitHub token",
            "Required for a new account. Leave blank when editing to keep the stored token; a replacement is verified by GitHub.",
        )
    },
];

/// A box's text as `row` has it; the token is never in a row (C `screen_settings_github_field_text`).
pub fn field_text(row: &Json, f: usize) -> String {
    if f == GH_TOKEN {
        return String::new();
    }
    row.get(GITHUB_FIELDS[f].key).str().unwrap_or("").to_string()
}

impl GithubForm {
    fn has_token(&self) -> bool {
        self.row.get("hasToken").bool_is(true)
    }

    /// The edits take the row's text, and the token's box says whether one is stored.
    fn fill_edits(&mut self) {
        self.filling = true;
        for f in 0..GH_COUNT {
            let Some(edit) = self.edits[f] else { continue };
            let text = field_text(&self.row, f);
            set_edit_text(edit, &text);
            self.known.set(f, &text);
        }
        if let Some(edit) = self.edits[GH_TOKEN] {
            set_cue(edit, if self.has_token() { "Stored \u{B7} type a new token to replace it" } else { GITHUB_FIELDS[GH_TOKEN].cue.unwrap_or("") });
        }
        self.filling = false;
    }

    /// C `screen_settings_github_fill`.
    pub(crate) fn fill(&mut self) {
        let repos = self.row.get("repos");
        self.repos = if repos.is_array() { repos.clone() } else { Json::array() };
        self.fill_edits();
        self.dirty = false;
    }

    /// The body a save sends; `Err` with why when the form cannot be sent as it is (C `screen_settings_github_body`).
    pub(crate) fn body(&self) -> Result<Json, String> {
        let mut body = Json::object();
        for f in 0..GH_COUNT {
            let text = match self.edits[f] {
                Some(edit) => edit_text(edit),
                None => field_text(&self.row, f),
            };
            let t = trim(&text);
            // Preserve the server's automatic-label marker when only rotating a token or assigning projects.
            let unchanged_label = f == GH_LABEL && self.id != 0.0 && t == self.row.get("label").str_or("");
            let blank_token = f == GH_TOKEN && t.is_empty();
            if !unchanged_label && !blank_token {
                body.set(GITHUB_FIELDS[f].key, t);
            }
        }
        body.set("repos", self.repos.clone());
        if self.id == 0.0 && body.get("token").str().unwrap_or("").is_empty() {
            return Err("Paste a GitHub token for this account.".to_string());
        }
        Ok(body)
    }

    // MARK: Layout

    /// A labelled box with its edit, the hint behind a help icon beside the label; advances.
    fn layout_field(&mut self, doc: &mut Doc, x: i32, w: i32, f: usize) {
        let d = &GITHUB_FIELDS[f];
        doc.field_label(x, w, d.label, theme().ink, d.hint);
        doc.space(px(6));
        let fid = if d.mono { FontId::Mono } else { FontId::Body };
        let (fh, h) = (edit_line_height(fid), px(36));
        let rc = RECT { left: x, top: doc.y, right: x + w, bottom: doc.y + h };
        let focused = self.focused.clone();
        let paint: ItemPaint = Box::new(move |_, it, cv, rc| {
            let t = theme();
            cv.fill_round_rect(rc, px(6), t.raise, if focused.get() == it.arg { t.accent_dim } else { t.line });
        });
        let item = doc.add(&rc, crate::doc::Paint::Custom(paint));
        if let Some(it) = doc.item_mut(item) {
            it.arg = f as isize;
            it.action = ACT_GITHUB_FOCUS;
        }
        let top = rc.top + (h - fh) / 2;
        self.rects[f] = RECT { left: x + px(10), top, right: x + w - px(10), bottom: top + fh };
        self.laid[f] = true;
        doc.y = rc.bottom;
        doc.space(px(14));
    }

    /// C `screen_settings_github_layout`.
    pub(crate) fn layout_form(&mut self, doc: &mut Doc) {
        self.laid = [false; GH_COUNT];
        let (col, x) = (doc.width, 0);
        doc.space(px(8));
        let (h, mut tx, mut ty) = (px(42), x, doc.y);
        self.tab_dot = self.dirty && self.form_changed();
        let title = if self.tab_dot { "GitHub account \u{2022}" } else { "GitHub account" };
        doc_tab(doc, &mut tx, &mut ty, x, x + col, h, '\u{E753}', title, None, true, 0, 0);
        doc.y = ty + h;
        doc.rule(x, col);
        doc.space(px(18));
        if let Some(error) = &self.error {
            doc.notice_box(x, col, error);
            doc.space(px(16));
        }
        self.layout_field(doc, x, col, GH_LABEL);
        self.layout_field(doc, x, col, GH_TOKEN);
        let action = if self.busy() { 0 } else { ACT_GITHUB_REPO };
        repos_layout(
            doc,
            x,
            col,
            &self.repos,
            action,
            Some("These projects use this GitHub account. Each project may be assigned to only one account."),
            ReposMatch::IgnoreCase,
        );
        if self.id != 0.0 {
            let identity = format!(
                "Verified login: {}\nGitHub id: {:.0}",
                self.row.get("login").str_or(""),
                self.row.get("githubId").num_or(0.0)
            );
            note(doc, x, col, &identity);
            doc.field_label(x, col, "Scopes", theme().ink, None);
            note(doc, x, col, &github_account_scopes(&self.row));
        }
        doc.space(px(40));
    }

    /// C `screen_settings_github_header`.
    pub(crate) fn header_form(&self, info: &mut HeaderInfo) {
        let label = self.row.get("label").str_nonempty();
        let login = self.row.get("login").str_nonempty();
        if self.id != 0.0 {
            info.title = label.or(login).unwrap_or("GitHub account").to_string();
            let n = self.row.get("repos").count();
            info.subtitle = format!(
                "@{} \u{B7} {n} project{}{}",
                login.unwrap_or(""),
                if n == 1 { "" } else { "s" },
                if self.has_token() { "" } else { " \u{B7} no token" }
            );
        } else {
            info.title = "New GitHub account".to_string();
            info.subtitle = "A verified GitHub identity and its assigned projects.".to_string();
        }
        let busy = self.busy();
        let current = self.current();
        info.buttons.push(HeaderButton {
            label: if store::is_pending(&self.req_save) { "Saving\u{2026}" } else { "Save" }.to_string(),
            glyph: '\u{E74E}',
            action: ACT_GITHUB_SAVE,
            prominent: true,
            tip: Some("Save this GitHub account (Ctrl+S)".to_string()),
            enabled: current
                && !busy
                && (self.dirty || self.id == 0.0)
                && store::supports(if self.id != 0.0 { "update_github_account" } else { "create_github_account" }),
            ..Default::default()
        });
        if self.id == 0.0 {
            return;
        }
        info.buttons.push(HeaderButton {
            glyph: '\u{E74D}',
            action: ACT_GITHUB_DELETE,
            destructive: true,
            enabled: current && !busy && store::supports("delete_github_account"),
            tip: Some("Delete this GitHub account".to_string()),
            ..Default::default()
        });
    }

    // MARK: The edits

    /// C `screen_settings_github_ensure_controls`.
    pub(crate) fn ensure_controls(&mut self, cx: &Cx) {
        if self.edits[0].is_some() {
            return;
        }
        for f in 0..GH_COUNT {
            let d = &GITHUB_FIELDS[f];
            let limit = if f == GH_TOKEN { 4096 } else { 200 };
            self.edits[f] = create_box::<GithubForm>(cx, f, ID_GITHUB_FIELD + f as i32, f == GH_TOKEN, d.mono, limit, d.cue.unwrap_or(""));
        }
        // The edits take the row's text; the projects ticked before they existed stay as they are.
        self.fill_edits();
        self.controls(cx);
    }

    /// The boxes are enabled only while the form may save (C `screen_settings_github_controls`).
    pub(crate) fn controls(&self, cx: &Cx) {
        let enabled = self.current() && !self.busy();
        for e in self.edits.iter().flatten() {
            // SAFETY: enables or disables our own child Edit.
            unsafe {
                let _ = EnableWindow(*e, enabled);
            }
        }
        cx.relayout();
    }

    /// C `screen_settings_github_toggle_repo`.
    pub(crate) fn toggle_repo(&mut self, cx: &Cx, index: usize) {
        if self.busy() || !self.current() {
            return;
        }
        if repos_toggle(&mut self.repos, index, ReposMatch::IgnoreCase) {
            self.changed(cx);
            cx.relayout();
        }
    }
}
