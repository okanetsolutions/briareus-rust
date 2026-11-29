//! Port of app/screen_settings_forge_view.c: the Forge account form's fields, the body a save sends, its layout,
//! header and native boxes.

use super::forge::ForgeForm;
use super::github_internal::{create_box, set_cue};
use super::internal::*;
use super::repos::{repos_layout, repos_toggle};
use crate::common::doc_tab;
use crate::doc::{Doc, ItemPaint};
use crate::screens::{Cx, HeaderButton, HeaderInfo};
use crate::store;
use crate::theme::{FontId, edit_line_height, px, theme};
use briareus_core::json::Json;
use briareus_core::strutil::trim;
use windows::Win32::Foundation::RECT;

const fn field(key: &'static str, label: &'static str, cue: &'static str, hint: &'static str, mono: bool) -> FieldDef {
    FieldDef { key, kind: FieldKind::Text, label, cue: Some(cue), hint: Some(hint), rows: 0, mono, choices: &[] }
}

/// C `FORGE_FIELDS`.
pub const FORGE_FIELDS: [FieldDef; G_COUNT] = [
    field("label", "Label", "Acme production", "Leave empty to name it after the organization.", false),
    field("organization", "Organization", "acme", "The slug in your Forge URLs: forge.laravel.com/<organization>/\u{2026}", true),
    field(
        "token",
        "API token",
        "Paste a Forge API token",
        "Create one in Forge under your profile's API tokens. The server stores it encrypted and never sends it back.",
        true,
    ),
];

/// A box's text as `row` has it; the token is never in a row (C `screen_settings_forge_field_text`).
pub fn field_text(row: &Json, f: usize) -> String {
    if f == G_TOKEN {
        return String::new();
    }
    row.get(FORGE_FIELDS[f].key).str().unwrap_or("").to_string()
}

impl ForgeForm {
    fn has_token(&self) -> bool {
        self.row.get("hasToken").bool_is(true)
    }

    /// The edits take the row's text, and the token's box says whether one is stored.
    fn fill_edits(&mut self) {
        self.filling = true;
        for f in 0..G_COUNT {
            let Some(edit) = self.edits[f] else { continue };
            let text = field_text(&self.row, f);
            set_edit_text(edit, &text);
            self.known.set(f, &text);
        }
        if let Some(edit) = self.edits[G_TOKEN] {
            set_cue(edit, if self.has_token() { "Stored \u{B7} type a new token to replace it" } else { FORGE_FIELDS[G_TOKEN].cue.unwrap_or("") });
        }
        self.filling = false;
    }

    /// C `screen_settings_forge_fill`.
    pub(crate) fn fill(&mut self) {
        let repos = self.row.get("repos");
        self.repos = if repos.is_array() { repos.clone() } else { Json::array() };
        self.fill_edits();
        self.dirty = false;
    }

    /// The body a save sends; `Err` with why when the form cannot be sent as it is (C `screen_settings_forge_body`).
    pub(crate) fn body(&self) -> Result<Json, String> {
        let mut body = Json::object();
        for f in 0..G_COUNT {
            let text = match self.edits[f] {
                Some(edit) => edit_text(edit),
                None => field_text(&self.row, f),
            };
            let t = trim(&text);
            // An empty token is left out, so the stored one stays.
            if f != G_TOKEN || !t.is_empty() {
                body.set(FORGE_FIELDS[f].key, t);
            }
        }
        body.set("repos", self.repos.clone());
        let missing = if body.get("organization").str().unwrap_or("").is_empty() {
            Some("Enter the organization slug from your Forge URLs.")
        } else if !self.has_token() && body.get("token").str().unwrap_or("").is_empty() {
            Some("Paste a Forge API token for this organization.")
        } else {
            None
        };
        match missing {
            Some(why) => Err(why.to_string()),
            None => Ok(body),
        }
    }

    // MARK: Layout

    /// A labelled box with its edit, the hint behind a help icon beside the label; advances.
    fn layout_field(&mut self, doc: &mut Doc, x: i32, w: i32, f: usize) {
        let d = &FORGE_FIELDS[f];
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
            it.action = ACT_FORGE_FOCUS;
        }
        let top = rc.top + (h - fh) / 2;
        self.rects[f] = RECT { left: x + px(10), top, right: x + w - px(10), bottom: top + fh };
        self.laid[f] = true;
        doc.y = rc.bottom;
        doc.space(px(14));
    }

    /// C `screen_settings_forge_layout`.
    pub(crate) fn layout_form(&mut self, doc: &mut Doc) {
        self.laid = [false; G_COUNT];
        let (col, x) = (doc.width, 0);
        doc.space(px(8));
        let (h, mut tx, mut ty) = (px(42), x, doc.y);
        self.tab_dot = self.dirty && self.form_changed();
        let title = if self.tab_dot { "Forge account \u{2022}" } else { "Forge account" };
        doc_tab(doc, &mut tx, &mut ty, x, x + col, h, '\u{E753}', title, None, true, 0, 0);
        doc.y = ty + h;
        doc.rule(x, col);
        doc.space(px(18));
        if let Some(error) = &self.error {
            doc.notice_box(x, col, error);
            doc.space(px(16));
        }
        // Label and organization side by side, as the SSH form's `.field-row`; then the token and the projects across.
        let (gap, top) = (px(14), doc.y);
        let half = (col - gap) / 2;
        self.layout_field(doc, x, half, G_LABEL);
        let bottom = doc.y;
        doc.y = top;
        self.layout_field(doc, x + half + gap, col - half - gap, G_ORG);
        doc.y = doc.y.max(bottom);
        self.layout_field(doc, x, col, G_TOKEN);
        repos_layout(
            doc,
            x,
            col,
            &self.repos,
            ACT_FORGE_REPO,
            Some("Only these projects offer the account's Forge servers and sites to their clients."),
            ReposMatch::Exact,
        );
        doc.space(px(40));
    }

    /// C `screen_settings_forge_header`.
    pub(crate) fn header_form(&self, info: &mut HeaderInfo) {
        let label = self.row.get("label").str_nonempty();
        let org = self.row.get("organization").str_nonempty();
        if self.id != 0.0 {
            info.title = label.or(org).unwrap_or("Forge account").to_string();
            let n = self.row.get("repos").count();
            info.subtitle = format!(
                "forge.laravel.com/{} \u{B7} {n} project{}{}",
                org.unwrap_or(""),
                if n == 1 { "" } else { "s" },
                if self.has_token() { "" } else { " \u{B7} no token" }
            );
        } else {
            info.title = "New Forge account".to_string();
            info.subtitle = "A Laravel Forge organization, and the projects whose clients may use it.".to_string();
        }
        let busy = self.busy();
        info.buttons.push(HeaderButton {
            label: if store::is_pending(&self.req_save) { "Saving\u{2026}" } else { "Save" }.to_string(),
            glyph: '\u{E74E}',
            action: ACT_FORGE_SAVE,
            prominent: true,
            tip: Some("Save this Forge account (Ctrl+S)".to_string()),
            enabled: !busy
                && (self.dirty || self.id == 0.0)
                && store::supports(if self.id != 0.0 { "update_forge_account" } else { "create_forge_account" }),
            ..Default::default()
        });
        if self.id == 0.0 {
            return;
        }
        info.buttons.push(HeaderButton {
            glyph: '\u{E74D}',
            action: ACT_FORGE_DELETE,
            destructive: true,
            enabled: !busy && store::supports("delete_forge_account"),
            tip: Some("Delete this Forge account".to_string()),
            ..Default::default()
        });
    }

    // MARK: The edits

    /// C `screen_settings_forge_ensure_controls`.
    pub(crate) fn ensure_controls(&mut self, cx: &Cx) {
        if self.edits[0].is_some() {
            return;
        }
        for f in 0..G_COUNT {
            let d = &FORGE_FIELDS[f];
            let limit = if f == G_TOKEN { 4096 } else { 200 };
            self.edits[f] = create_box::<ForgeForm>(cx, f, ID_FORGE_FIELD + f as i32, f == G_TOKEN, d.mono, limit, d.cue.unwrap_or(""));
        }
        // The edits take the row's text; the projects ticked before they existed stay as they are.
        self.fill_edits();
    }

    /// C `screen_settings_forge_toggle_repo`.
    pub(crate) fn toggle_repo(&mut self, cx: &Cx, index: usize) {
        if repos_toggle(&mut self.repos, index, ReposMatch::Exact) {
            self.changed(cx);
            cx.relayout();
        }
    }
}
