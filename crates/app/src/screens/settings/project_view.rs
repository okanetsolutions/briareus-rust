//! Port of app/screen_settings_project_view.c: the project form's layout (its tabs, boxes, check boxes and runtime
//! pickers) and its header.

use super::internal::*;
use super::project::{FormScreen, project_github_offered};
use super::project_fields::{field_tab, field_text, is_edit, is_multiline, runtime_tab};
use super::project_ops::{BACKUP, UPDATE};
use super::{FIELDS, RUNTIMES, g_tab, settings_unavailable};
use crate::canvas::font_height;
use crate::common::doc_tab;
use crate::doc::{Doc, Paint};
use crate::screens::{Cx, HeaderButton, HeaderInfo};
use crate::store;
use crate::theme::{DT_END_ELLIPSIS, DT_LEFT, DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK, FontId, edit_line_height, px, theme};
use windows::Win32::Foundation::RECT;

/// The tabs' titles and glyphs (C `TABS`).
const TABS: [(&str, char); T_COUNT] = [
    ("Project", '\u{E8B7}'),
    ("Database", '\u{E1D3}'),
    ("Code review", '\u{E721}'),
    ("Orchestrator", '\u{E716}'),
    ("Checkout .env", '\u{E8D7}'),
    ("Run", '\u{E768}'),
];

impl FormScreen {
    /// Whether a tab holds a change not saved yet, for the dot after its title.
    pub(crate) fn tab_changed(&self, t: usize) -> bool {
        for f in 0..F_COUNT {
            if field_tab(f) != t || !self.field_offered(f) {
                continue;
            }
            if FIELDS[f].kind == FieldKind::Choice {
                if self.choice_changed(f) {
                    return true;
                }
                continue;
            }
            if !is_edit(f) {
                if self.bools[f] != self.row.get(FIELDS[f].key).bool_is(true) {
                    return true;
                }
                continue;
            }
            let Some(edit) = self.edits[f] else { continue };
            if edit_text(edit) != field_text(&self.row, f) {
                return true;
            }
        }
        for r in 0..R_COUNT {
            if runtime_tab(r) != t {
                continue;
            }
            let saved = self.row_pick(r);
            let p = &self.picks[r];
            let differs = p.provider_id != saved.provider_id
                || (p.provider_id != 0
                    && (p.model.as_deref().unwrap_or("") != saved.model.as_deref().unwrap_or("")
                        || p.effort.as_deref().unwrap_or("") != saved.effort.as_deref().unwrap_or("")));
            if differs {
                return true;
            }
        }
        false
    }

    /// GitHub's `tabnav` over the form: one tab per section of the dashboard's form, a dot after any with unsaved
    /// changes.
    fn layout_tabs(&mut self, doc: &mut Doc, x: i32, w: i32) {
        let (h, mut tx, mut ty) = (px(42), x, doc.y);
        for (t, (title, glyph)) in TABS.iter().enumerate() {
            let changed = self.dirty && self.tab_changed(t);
            if t == g_tab() {
                self.tab_dot = changed;
            }
            let title = if changed { format!("{title} \u{2022}") } else { title.to_string() };
            doc_tab(doc, &mut tx, &mut ty, x, x + w, h, *glyph, &title, None, t == g_tab(), ACT_TAB, t as isize);
        }
        doc.y = ty + h;
        doc.rule(x, w);
        doc.space(px(18));
    }

    /// A labelled box with its edit, the hint behind a help icon beside the label; advances.
    pub(crate) fn field(&mut self, doc: &mut Doc, x: i32, w: i32, f: usize) {
        if !self.field_offered(f) {
            return;
        }
        let d = &FIELDS[f];
        doc.field_label(x, w, d.label, theme().ink, d.hint);
        doc.space(px(6));
        let fid = if d.mono { FontId::Mono } else { FontId::Body };
        let fh = edit_line_height(fid);
        let h = if is_multiline(f) { self.shown_rows(f) * fh + px(16) } else { px(36) };
        let bx = RECT { left: x, top: doc.y, right: x + w, bottom: doc.y + h };
        let focused = self.focused.clone();
        let i = doc.add(
            &bx,
            Paint::Custom(Box::new(move |_doc, _it, cv, rc| {
                let t = theme();
                cv.fill_round_rect(rc, px(6), t.raise, if focused.get() == Some(f) { t.accent_dim } else { t.line });
            })),
        );
        if let Some(it) = doc.item_mut(i) {
            it.action = ACT_FOCUS;
            it.arg = f as isize;
        }
        let er = if is_multiline(f) {
            RECT { left: x + px(10), top: bx.top + px(8), right: x + w - px(3), bottom: bx.bottom - px(8) }
        } else {
            let top = bx.top + (h - fh) / 2;
            RECT { left: x + px(10), top, right: x + w - px(10), bottom: top + fh }
        };
        self.rects[f] = er;
        self.laid[f] = true;
        doc.y = bx.bottom;
        doc.space(px(14));
    }

    pub(crate) fn check(&mut self, doc: &mut Doc, x: i32, w: i32, f: usize) {
        if !self.field_offered(f) {
            return;
        }
        let (on, label) = (self.bools[f], FIELDS[f].label);
        let i = doc.custom(
            x,
            w,
            px(26),
            Box::new(move |doc, it, cv, rc| {
                let t = theme();
                let hovered = doc.item_hovered(it);
                // A pixel under the row's middle, so the box sits on the label's capitals rather than its line box.
                let size = px(15);
                let top = rc.top + (rc.bottom - rc.top - size) / 2 + px(1);
                let b = RECT { left: rc.left, top, right: rc.left + size, bottom: top + size };
                let border = if on { t.accent } else if hovered { t.accent_dim } else { t.line_strong };
                cv.fill_round_rect(&b, px(3), if on { t.accent } else { t.field }, border);
                if on {
                    cv.draw_check_mark(&b, t.on_accent);
                }
                let mut tr = RECT { left: b.right + px(8), top: rc.top, right: rc.right, bottom: rc.bottom };
                cv.draw_text(label, &mut tr, FontId::Footnote, t.ink, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
            }),
            ACT_TOGGLE,
            f as isize,
        );
        if let Some(it) = doc.item_mut(i) {
            it.hand = true;
        }
        doc.space(px(10));
    }

    fn pick_text(&self, r: usize, part: usize) -> String {
        let p = &self.picks[r];
        if part == 0 {
            if p.provider_id == 0 {
                return RUNTIMES[r].none.to_string();
            }
            return match self.catalog.as_ref().and_then(|c| c.provider(p.provider_id)) {
                Some(pr) => pr.label.clone(),
                None => format!("Provider #{}{}", p.provider_id, if self.catalog.is_some() { " (unavailable)" } else { "" }),
            };
        }
        if p.provider_id == 0 {
            return "\u{2014}".to_string();
        }
        if part == 1 {
            let c = briareus_core::models::RuntimeChoice { provider_id: p.provider_id, model: p.model.clone(), effort: p.effort.clone() };
            return match self.catalog.as_ref().and_then(|cat| cat.model(&c)) {
                Some(m) => m.title().to_string(),
                None => p.model.clone().filter(|m| !m.is_empty()).unwrap_or_else(|| "\u{2014}".to_string()),
            };
        }
        p.effort.clone().filter(|e| !e.is_empty()).unwrap_or_else(|| "\u{2014}".to_string())
    }

    /// Provider, model and effort side by side, as the dashboard's `.runtime-row`; advances.
    pub(crate) fn runtime_row(&mut self, doc: &mut Doc, x: i32, w: i32, r: usize) {
        let d = &RUNTIMES[r];
        if !self.row_has(if d.step.is_some() { "stepRuntimes" } else { d.provider_key.unwrap_or("") }) {
            return;
        }
        let (gap, top, h) = (px(14), doc.y, px(36));
        let cw = (w - 2 * gap) / 3;
        let labels = [d.provider_label, "Model", "Effort"];
        let t = theme();
        for (part, label) in labels.iter().enumerate() {
            let k = part as i32;
            let cx = x + k * (cw + gap);
            let width = if part == 2 { w - 2 * (cw + gap) } else { cw };
            let enabled = part == 0 || self.picks[r].provider_id != 0;
            let lr = RECT { left: cx, top, right: cx + width, bottom: top + font_height(FontId::Footnote) };
            doc.text_at(&lr, label, FontId::Footnote, if enabled { t.ink } else { t.muted }, DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS);
            let by = lr.bottom + px(6);
            let bx = RECT { left: cx, top: by, right: cx + width, bottom: by + h };
            add_select(doc, &bx, &self.pick_text(r, part), enabled, ACT_PICK, (r * 3 + part) as isize);
            doc.y = bx.bottom;
        }
        doc.space(px(14));
    }

    pub(crate) fn form_layout(&mut self, cx: &Cx, doc: &mut Doc) {
        self.laid = [false; F_COUNT];
        // The whole pane, as the pull request page uses it, rather than the dashboard's 720px column.
        let (col, x) = (doc.width, 0);
        let t = theme();
        doc.space(px(8));
        if self.read_only || !store::supports("settings_projects") {
            self.github.layout_at(cx, doc, x, col);
            if project_github_offered() {
                return;
            }
        }
        if let Some(why) = settings_unavailable() {
            doc.space(px(10));
            doc.text(x, col, &why, FontId::Footnote, t.muted, DT_LEFT | DT_WORDBREAK);
            doc.space(px(12));
            return;
        }
        self.layout_tabs(doc, x, col);
        if let Some(error) = &self.error {
            doc.notice_box(x, col, error);
            doc.space(px(16));
        }
        match g_tab() {
            T_PROJECT => {
                self.github.layout_at(cx, doc, x, col);
                let (gap, top) = (px(14), doc.y);
                let half = (col - gap) / 2;
                self.field(doc, x, half, F_REPO);
                let left_bottom = doc.y;
                doc.y = top;
                self.field(doc, x + half + gap, col - half - gap, F_LABEL);
                if doc.y < left_bottom {
                    doc.y = left_bottom;
                }
                self.check(doc, x, col, F_ENABLED);
                if self.field_offered(F_ENABLED) && !self.bools[F_ENABLED] {
                    note(doc, x, col, "Inactive: no session can be started on it and it is left out of the project lists; its settings are kept for when it is switched back on.");
                }
                self.check(doc, x, col, F_MAIL_TOOLS);
                if self.field_offered(F_MAIL_TOOLS) {
                    note(doc, x, col, "Allows interactive sessions in this project to access the operator's connected mailboxes. Off by default.");
                }
                doc.space(px(4));
                self.field(doc, x, col, F_LOCAL_DIR);
                self.project_operation_layout(doc, UPDATE);
                self.field(doc, x, col, F_BOARD);
                self.field(doc, x, col, F_SETUP);
                self.field(doc, x, col, F_PHP);
                note(doc, x, col, "This project's prompt wording is managed on the server.");
            }
            T_DATABASE => {
                self.field(doc, x, col, F_DB_NAME);
                self.field(doc, x, col, F_DB_EXT);
                self.project_operation_layout(doc, BACKUP);
            }
            T_REVIEW => self.review_layout(doc, x, col),
            T_ORCHESTRATOR => {
                self.runtime_row(doc, x, col, R_WORKER);
                self.field(doc, x, col, F_BUDGET);
                note(doc, x, col, "The orchestrator's standing instructions for this project come from the server's \u{201C}Orchestrator instructions\u{201D} template.");
                self.check(doc, x, col, F_IS_SELF);
                note(doc, x, col, "Tick it on the repository whose code is running right now, and on no other. An orchestrator on any project that finds a flaw in the tooling running it (a briefing, a worker tool, a loop) can then send a fix worker here, review loop armed, and merge its pull request once the loop approves and the checks are green. The running dashboard keeps its code until you redeploy.");
            }
            T_ENV => self.field(doc, x, col, F_ENV),
            T_RUN => {
                self.field(doc, x, col, F_RUN);
                self.field(doc, x, col, F_PROFILES);
            }
            _ => {}
        }
        doc.space(px(40));
    }

    pub(crate) fn form_header(&self, info: &mut HeaderInfo) {
        let label = self.row.get("label").str_nonempty();
        let repo = self.row.get("repo").str_nonempty();
        if self.id != 0 || self.read_only {
            info.title = label.or(repo).unwrap_or("Project").to_string();
            info.subtitle = repo.unwrap_or("").to_string();
        } else {
            info.title = "New project".to_string();
            info.subtitle = "A project is a repository a session can be started against.".to_string();
        }
        if self.read_only || !store::supports("settings_projects") {
            return;
        }
        let saving = store::is_pending(&self.req_save);
        let busy = saving || store::is_pending(&self.req_delete);
        info.buttons.push(HeaderButton {
            label: if saving { "Saving\u{2026}" } else { "Save" }.to_string(),
            glyph: '\u{E74E}',
            action: ACT_SAVE,
            prominent: true,
            tip: Some("Save this project (Ctrl+S)".to_string()),
            enabled: !busy && (self.dirty || self.id == 0) && store::supports(if self.id != 0 { "update_project" } else { "create_project" }),
            ..Default::default()
        });
        if self.id == 0 {
            return;
        }
        info.buttons.push(HeaderButton {
            glyph: '\u{E8C8}',
            action: ACT_CLONE,
            enabled: !busy && store::supports("create_project"),
            tip: Some("Clone into a new project".to_string()),
            ..Default::default()
        });
        info.buttons.push(HeaderButton {
            glyph: '\u{E74D}',
            action: ACT_DELETE,
            destructive: true,
            enabled: !busy && store::supports("delete_project"),
            tip: Some("Delete this project".to_string()),
            ..Default::default()
        });
    }
}
