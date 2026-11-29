//! Port of app/screen_settings_project_fields.c: which tab each field is on, reading the row into the form and the
//! form into a save's body, and the runtime pickers (the catalog they offer and their popup menus).

use super::internal::*;
use super::project::FormScreen;
use super::{FIELDS, RUNTIMES, g_tab, settings_project_rows};
use crate::screens::{Cx, projects};
use crate::store::{self, Request};
use briareus_core::board::{project_board_setting_from_url, project_board_setting_url};
use briareus_core::json::Json;
use briareus_core::models::{RuntimeCatalog, RuntimeChoice};
use briareus_core::strutil::{format_g, trim};
use windows::Win32::Foundation::POINT;
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, HMENU, MF_SEPARATOR, TPM_LEFTALIGN, TPM_RETURNCMD, TPM_TOPALIGN, TrackPopupMenu,
};

pub fn field_tab(f: usize) -> usize {
    // The project and how a checkout of it is set up, on one tab.
    if f <= F_PHP {
        T_PROJECT
    } else if f <= F_DB_EXT {
        T_DATABASE
    } else if f <= F_BENCHMARK {
        T_REVIEW
    } else if f <= F_IS_SELF {
        T_ORCHESTRATOR
    } else if f == F_ENV {
        T_ENV
    } else {
        T_RUN
    }
}

pub fn runtime_tab(r: usize) -> usize {
    if r == R_WORKER { T_ORCHESTRATOR } else { T_REVIEW }
}

pub fn line_count(text: &str) -> i32 {
    1 + text.bytes().filter(|&c| c == b'\n').count() as i32
}

pub fn is_edit(f: usize) -> bool {
    !matches!(FIELDS[f].kind, FieldKind::Bool | FieldKind::Choice)
}

pub fn is_multiline(f: usize) -> bool {
    matches!(FIELDS[f].kind, FieldKind::List | FieldKind::Area)
}

/// A field's value in the row, as the edit shows it: a list one item per line, a number as typed, empty for null.
pub fn field_text(row: &Json, f: usize) -> String {
    let v = row.get(FIELDS[f].key);
    match FIELDS[f].kind {
        FieldKind::List => v.items().iter().filter_map(Json::str).collect::<Vec<_>>().join("\n"),
        FieldKind::Number => v.num().filter(|n| n.is_finite()).map(|n| format_g(n, 10)).unwrap_or_default(),
        FieldKind::Board => project_board_setting_url(v).unwrap_or_default(),
        _ => v.str().unwrap_or("").to_string(),
    }
}

impl FormScreen {
    /// The lines a long box shows: its own number, or as many as it holds up to MAX_ROWS.
    pub(crate) fn shown_rows(&self, f: usize) -> i32 {
        self.lines[f].max(FIELDS[f].rows).min(MAX_ROWS)
    }

    /// Whether the row has this key. A server that dropped a setting, or predates one, gets neither the box nor the key.
    pub(crate) fn row_has(&self, key: &str) -> bool {
        self.row.count() == 0 || self.row.has_key(key)
    }

    pub(crate) fn field_offered(&self, f: usize) -> bool {
        self.row_has(FIELDS[f].key)
    }

    /// A picker's runtime as the row has it saved.
    pub(crate) fn row_pick(&self, r: usize) -> RuntimePick {
        let d = &RUNTIMES[r];
        let (src, pk, mk, ek) = match d.step {
            Some(step) => (self.row.get("stepRuntimes").get(step), "providerId", "model", "effort"),
            None => (&self.row, d.provider_key.unwrap_or(""), d.model_key.unwrap_or(""), d.effort_key.unwrap_or("")),
        };
        RuntimePick { provider_id: src.get(pk).int_or(0), model: src.get(mk).dup_str(), effort: src.get(ek).dup_str() }
    }

    fn read_picks(&mut self) {
        for r in 0..R_COUNT {
            self.picks[r] = self.row_pick(r);
        }
    }

    /// Fills every field from `row`: the edits only once they exist, the flags and pickers at once. `cx` is the
    /// form's own, inside one of its callbacks; `None` before it is wrapped as a screen (no edits yet).
    pub(crate) fn form_fill(&mut self, cx: Option<&Cx>) {
        for f in 0..F_COUNT {
            if FIELDS[f].kind == FieldKind::Bool {
                self.bools[f] = self.row.get(FIELDS[f].key).bool_is(true);
            }
        }
        self.choices_fill();
        self.read_picks();
        self.filling = true;
        let mut set = false;
        for f in 0..F_COUNT {
            let Some(e) = self.edits[f] else { continue };
            let text = field_text(&self.row, f);
            set_edit_text(e, &text);
            self.lines[f] = line_count(&text);
            set = true;
        }
        // The edits' EN_CHANGE reach the form through its pane, queued while this callback runs (in C they arrived
        // synchronously, during the fill); `filling` stays up until they have run.
        match (set, cx) {
            (true, Some(cx)) => cx.screen().call(|s, _| {
                if let Some(s) = s.as_any_mut().downcast_mut::<FormScreen>() {
                    s.filling = false;
                }
            }),
            _ => self.filling = false,
        }
        self.dirty = false;
    }

    /// The body a save sends: the row the form came from with every field as it stands now. `Err` with why and the tab
    /// to show when a field cannot be sent as it is.
    pub(crate) fn form_body(&self) -> Result<Json, (String, usize)> {
        let mut body = if self.row.is_object() { self.row.clone() } else { Json::object() };
        // What the server sets itself, and the order, which belongs to the list's Move up and Move down rather than to
        // one project.
        for key in ["id", "createdAt", "updatedAt", "sortOrder"] {
            body.remove(key);
        }
        for f in 0..F_COUNT {
            let d = &FIELDS[f];
            let key = d.key;
            if !self.field_offered(f) {
                continue;
            }
            if d.kind == FieldKind::Bool {
                body.set_bool(key, self.bools[f]);
                continue;
            }
            if d.kind == FieldKind::Choice || f == F_ROUND_LIMIT {
                if let Some(bad) = self.review_value(f, &mut body) {
                    return Err((bad, T_REVIEW));
                }
                continue;
            }
            let Some(edit) = self.edits[f] else { continue };
            let text = edit_text(edit);
            match d.kind {
                FieldKind::Text => body.set(key, trim(&text)),
                FieldKind::Area => body.set(key, text.as_str()),
                FieldKind::List => {
                    // One item per line, blank lines dropped, as the dashboard reads its textareas.
                    let mut list = Json::array();
                    for line in text.split('\n') {
                        let t = trim(line);
                        if !t.is_empty() {
                            list.push(t);
                        }
                    }
                    body.set(key, list);
                }
                FieldKind::Number => {
                    let t = trim(&text);
                    if t.is_empty() {
                        body.set(key, Json::Null);
                    } else {
                        match t.parse::<f64>() {
                            Ok(n) if n.is_finite() && n >= 0.0 => body.set_num(key, n),
                            _ => {
                                return Err((
                                    format!("{} must be a number of dollars, such as 25 or 12.5, or empty for no cap.", d.label),
                                    field_tab(f),
                                ));
                            }
                        }
                    }
                }
                FieldKind::Board => {
                    let t = trim(&text);
                    let board = if t.is_empty() { Some(Json::Null) } else { project_board_setting_from_url(t) };
                    let Some(board) = board else {
                        return Err((
                            format!(
                                "{} must be the board's address on GitHub, such as https://github.com/orgs/acme/projects/1/views/2, or empty for none.",
                                d.label
                            ),
                            field_tab(f),
                        ));
                    };
                    body.set(key, board);
                }
                FieldKind::Bool | FieldKind::Choice => {}
            }
        }
        let repo = trim(body.get("repo").str().unwrap_or(""));
        let repo_ok = !repo.is_empty() && repo.contains('/') && !repo.starts_with('/') && !repo.ends_with('/');
        if !repo_ok {
            return Err(("Enter the repository as owner/name.".to_string(), T_PROJECT));
        }
        // The runtimes. A step left on "Same as the code review" is no entry at all rather than empty strings.
        let has_steps = self.row_has("stepRuntimes");
        let mut steps = if body.get("stepRuntimes").is_object() { body.get("stepRuntimes").clone() } else { Json::object() };
        for r in 0..R_COUNT {
            let d = &RUNTIMES[r];
            let p = &self.picks[r];
            if !self.row_has(if d.step.is_some() { "stepRuntimes" } else { d.provider_key.unwrap_or("") }) {
                continue;
            }
            if let Some(step) = d.step {
                if p.provider_id == 0 {
                    steps.remove(step);
                    continue;
                }
                let mut entry = Json::object();
                entry.set_num("providerId", f64::from(p.provider_id));
                entry.set("model", p.model.as_deref().unwrap_or(""));
                entry.set("effort", p.effort.as_deref().unwrap_or(""));
                steps.set(step, entry);
                continue;
            }
            let (pk, mk, ek) = (d.provider_key.unwrap_or(""), d.model_key.unwrap_or(""), d.effort_key.unwrap_or(""));
            if p.provider_id != 0 {
                body.set_num(pk, f64::from(p.provider_id));
            } else {
                body.set(pk, Json::Null);
            }
            let picked = p.provider_id != 0;
            body.set(mk, if picked { p.model.as_deref().unwrap_or("") } else { "" });
            body.set(ek, if picked { p.effort.as_deref().unwrap_or("") } else { "" });
        }
        if has_steps {
            body.set("stepRuntimes", steps);
        }
        Ok(body)
    }

    pub(crate) fn form_changed(&mut self, cx: &Cx) {
        if self.filling {
            return;
        }
        if !self.dirty {
            self.dirty = true;
            cx.header_changed();
        }
        // The open tab's dot comes and goes as its fields leave and return to what was saved.
        let changed = self.tab_changed(g_tab());
        if changed != self.tab_dot {
            self.tab_dot = changed;
            cx.relayout();
        }
    }

    // MARK: Runtimes

    fn runtimes_done(&mut self, cx: &Cx, req: Request) {
        if !req.ok {
            return;
        }
        let Some(c) = req.result.as_ref().and_then(RuntimeCatalog::parse) else { return };
        self.catalog = Some(c);
        cx.relayout();
    }

    /// The providers the pickers offer. The list is the server's for any project; it is asked with this one, or another.
    pub(crate) fn load_runtimes(&mut self, cx: &Cx) {
        if !store::supports("runtimes") {
            return;
        }
        let mut repo = self.row.get("repo").str_nonempty().map(str::to_string);
        if self.id == 0 || repo.is_none() {
            repo = projects::projects_list().first().map(|p| p.repo.clone());
            if repo.is_none() {
                repo = settings_project_rows().and_then(|rows| rows.at(0).get("repo").dup_nonempty());
            }
        }
        let Some(repo) = repo else { return };
        let mut args = Json::object();
        args.set("repo", repo.as_str());
        self.req_runtimes = Some(store::call(
            "runtimes",
            args,
            0,
            cx.deliver(|s: &mut FormScreen, cx: &Cx, req: Request| {
                s.req_runtimes = None;
                s.runtimes_done(cx, req);
            }),
        ));
    }

    /// Opens runtime row `r`'s provider (`part` 0), model (1) or effort (2) menu at `pt`.
    pub(crate) fn pick(&mut self, cx: &Cx, r: usize, part: usize, pt: POINT) {
        let Some(hwnd) = cx.hwnd() else { return };
        // SAFETY: a popup menu made here, tracked and destroyed by `popup`.
        let Ok(m) = (unsafe { CreatePopupMenu() }) else { return };
        let popup = |m: HMENU| -> usize {
            // SAFETY: tracks and destroys the menu made above, owned by the pane's window.
            unsafe {
                let chosen = TrackPopupMenu(m, TPM_RETURNCMD | TPM_LEFTALIGN | TPM_TOPALIGN, pt.x, pt.y, None, hwnd, None);
                let _ = DestroyMenu(m);
                chosen.0.max(0) as usize
            }
        };
        let p = self.picks[r].clone();
        let catalog = self.catalog.clone();
        let pr = catalog.as_ref().and_then(|c| c.provider(p.provider_id)).cloned();
        let loading = "Loading the providers\u{2026}";
        if part == 0 {
            append_item(m, 1, RUNTIMES[r].none, p.provider_id == 0, true);
            let providers = catalog.as_ref().map_or(&[][..], |c| &c.providers[..]);
            let n = providers.len();
            if n > 0 || (p.provider_id != 0 && pr.is_none()) {
                // SAFETY: appends a separator to the menu made above.
                unsafe {
                    let _ = AppendMenuW(m, MF_SEPARATOR, 0, None);
                }
            }
            for (i, o) in providers.iter().enumerate() {
                let label = if o.is_available() { o.label.clone() } else { format!("{} (unavailable)", o.label) };
                append_item(m, i as u32 + 2, &label, o.id == p.provider_id, o.is_available() || o.id == p.provider_id);
            }
            // A configured provider the list no longer carries stays picked rather than collapsing to the first choice.
            if p.provider_id != 0 && pr.is_none() {
                append_item(m, 9999, &format!("Provider #{} (unavailable)", p.provider_id), true, false);
            }
            let chosen = popup(m);
            if chosen == 1 && p.provider_id != 0 {
                self.picks[r] = RuntimePick::default();
                self.form_changed(cx);
            } else if chosen >= 2 && chosen - 2 < n && providers[chosen - 2].id != p.provider_id {
                // A new provider starts on its default model and that model's default effort.
                if let Some(c) = catalog.as_ref().and_then(|c| c.choice(providers[chosen - 2].id, None)) {
                    self.picks[r] = RuntimePick { provider_id: c.provider_id, model: c.model, effort: c.effort };
                    self.form_changed(cx);
                }
            }
        } else if part == 1 {
            let models = pr.as_ref().map_or(&[][..], |pr| &pr.models[..]);
            for (i, model) in models.iter().enumerate() {
                append_item(m, i as u32 + 1, model.title(), Some(model.id.as_str()) == p.model.as_deref(), true);
            }
            if models.is_empty() {
                append_item(m, 9999, if catalog.is_some() { "No models listed" } else { loading }, false, false);
            }
            let chosen = popup(m);
            if chosen >= 1 && chosen - 1 < models.len() && Some(models[chosen - 1].id.as_str()) != p.model.as_deref() {
                // The effort carries over when the new model offers it, else that model's default.
                let model = &models[chosen - 1];
                let efforts = model.efforts.as_deref().unwrap_or(&[]);
                let offered = p.effort.as_deref().is_some_and(|e| efforts.iter().any(|x| x == e));
                let effort = if offered {
                    p.effort.clone().unwrap_or_default()
                } else {
                    model.default_effort.clone().or_else(|| efforts.first().cloned()).unwrap_or_default()
                };
                self.picks[r] = RuntimePick { provider_id: p.provider_id, model: Some(model.id.clone()), effort: Some(effort) };
                self.form_changed(cx);
            }
        } else {
            let choice = RuntimeChoice { provider_id: p.provider_id, model: p.model.clone(), effort: p.effort.clone() };
            let efforts: Vec<String> = catalog.as_ref().map(|c| c.efforts(&choice).to_vec()).unwrap_or_default();
            for (i, e) in efforts.iter().enumerate() {
                append_item(m, i as u32 + 1, e, Some(e.as_str()) == p.effort.as_deref(), true);
            }
            if efforts.is_empty() {
                append_item(m, 9999, if catalog.is_some() { "This model takes no effort" } else { loading }, false, false);
            }
            let chosen = popup(m);
            if chosen >= 1 && chosen - 1 < efforts.len() && Some(efforts[chosen - 1].as_str()) != p.effort.as_deref() {
                self.picks[r] = RuntimePick { provider_id: p.provider_id, model: p.model.clone(), effort: Some(efforts[chosen - 1].clone()) };
                self.form_changed(cx);
            }
        }
        cx.relayout();
    }
}
