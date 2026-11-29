//! Port of app/screen_provider_settings_fields.c: reading and writing the fields, the body a save sends, and which
//! tab holds a change.

use super::internal::*;
use super::{FIELDS, g_tab};
use crate::screens::Cx;
use briareus_core::json::Json;
use briareus_core::strutil::{utf8_to_wide, wide_to_utf8};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{GetWindowTextLengthW, GetWindowTextW, SetWindowTextW};
use windows::core::PCWSTR;

fn field_tab(f: usize) -> usize {
    match f {
        F_LABEL | F_BASE_URL | F_API_KEY | F_LOGIN_CODE => T_PROVIDER,
        _ => T_MODELS,
    }
}

pub(crate) fn line_count(text: &str) -> i32 {
    1 + text.bytes().filter(|&c| c == b'\n').count() as i32
}

pub(crate) fn is_multiline(f: usize) -> bool {
    FIELDS[f].kind == FieldKind::List
}

/// The C `str_trim`: without leading and trailing whitespace.
fn trim(text: &str) -> &str {
    text.trim_matches(|c: char| c.is_ascii_whitespace())
}

/// The edit's text, its line ends as `\n`.
pub(crate) fn edit_text(edit: HWND) -> String {
    // SAFETY: the buffer is as long as the text plus its terminator.
    let text = unsafe {
        let n = GetWindowTextLengthW(edit).max(0) as usize;
        let mut buf = vec![0u16; n + 1];
        let got = GetWindowTextW(edit, &mut buf).max(0) as usize;
        wide_to_utf8(&buf[..got.min(n)])
    };
    text.replace("\r\n", "\n")
}

/// Sets the edit's text, its line ends as the control wants them.
pub(crate) fn set_edit_text(edit: HWND, text: &str) {
    let wide = utf8_to_wide(&text.replace('\n', "\r\n"));
    // SAFETY: `wide` is NUL-terminated and outlives the call.
    let _ = unsafe { SetWindowTextW(edit, PCWSTR(wide.as_ptr())) };
}

/// A field's value in the row, as the edit shows it: a list one item per line.
fn field_text(row: &Json, f: usize) -> String {
    let Some(key) = FIELDS[f].key else { return String::new() };
    let v = row.get(key);
    if FIELDS[f].kind == FieldKind::List {
        return v.items().iter().filter_map(Json::str).collect::<Vec<_>>().join("\n");
    }
    v.str().unwrap_or("").to_string()
}

/// The non-empty trimmed lines of a list box, as a JSON array.
pub(crate) fn list_from_text(text: &str) -> Json {
    let mut list = Json::array();
    for line in text.split('\n') {
        let t = trim(line);
        if !t.is_empty() {
            list.push(t);
        }
    }
    list
}

pub(crate) fn row_binary(row: &Json) -> &str {
    row.get("binary").str_nonempty().unwrap_or("claude")
}

impl FormScreen {
    pub(crate) fn shown_rows(&self, f: usize) -> i32 {
        self.lines[f].max(FIELDS[f].rows).min(MAX_ROWS)
    }

    pub(crate) fn field_shown(&self, f: usize) -> bool {
        match f {
            F_BASE_URL | F_API_KEY => self.uses_token(),
            F_LOGIN_CODE => self.code_wanted && self.can_log_in(),
            _ => true,
        }
    }

    /// Fills every field from `row`: the edits once they exist, the flags and the mode at once. The mode is not
    /// stored: a row with a token or an endpoint is in API token mode, every other one logs in.
    pub(crate) fn form_fill(&mut self) {
        self.active = !self.row.get("active").bool_is(false);
        self.binary = row_binary(&self.row).to_string();
        self.token = self.row.get("apiKey").str_nonempty().is_some() || self.row.get("baseUrl").str_nonempty().is_some();
        self.filling = true;
        for f in 0..F_COUNT {
            let Some(edit) = self.edits[f] else { continue };
            if FIELDS[f].key.is_none() {
                continue;
            }
            let text = field_text(&self.row, f);
            set_edit_text(edit, &text);
            self.lines[f] = line_count(&text);
        }
        self.filling = false;
        self.dirty = false;
    }

    /// A field's value as the form would send it: trimmed, and the endpoint's emptied when the mode drops it.
    pub(crate) fn field_now(&self, f: usize) -> String {
        if (f == F_BASE_URL || f == F_API_KEY) && !self.uses_token() {
            return String::new();
        }
        let Some(edit) = self.edits[f] else { return field_text(&self.row, f) };
        let text = edit_text(edit);
        if FIELDS[f].kind == FieldKind::List {
            let list = list_from_text(&text);
            return list.items().iter().filter_map(Json::str).collect::<Vec<_>>().join("\n");
        }
        trim(&text).to_string()
    }

    /// The body a save sends: the row the form came from with every field as it stands now. `Err` with why when a
    /// field cannot be sent as it is, and the tab that shows it; `checked` false takes the form as it stands.
    pub(crate) fn form_body(&self, checked: bool) -> Result<Json, (String, usize)> {
        let mut body = if self.row.is_object() { self.row.clone() } else { Json::object() };
        // What the server sets itself; the login never leaves it, and the order belongs to the list.
        for key in ["id", "createdAt", "updatedAt", "sortOrder", "hasLogin", "loginDir"] {
            body.remove(key);
        }
        body.set_str("binary", Some(&self.binary));
        body.set_bool("active", self.active);
        for (f, def) in FIELDS.iter().enumerate() {
            let Some(key) = def.key else { continue };
            let v = self.field_now(f);
            if def.kind == FieldKind::List {
                body.set(key, list_from_text(&v));
            } else {
                body.set_str(key, Some(&v));
            }
        }
        if checked && body.get("label").str().unwrap_or("").is_empty() {
            return Err(("Enter a label: it is what the provider picker shows.".to_string(), T_PROVIDER));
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
        let changed = self.tab_changed(g_tab());
        if changed != self.tab_dot {
            self.tab_dot = changed;
            cx.relayout();
        }
    }

    pub(crate) fn tab_changed(&self, t: usize) -> bool {
        if t == T_PROVIDER
            && (self.active == self.row.get("active").bool_is(false) || self.binary != row_binary(&self.row))
        {
            return true;
        }
        (0..F_COUNT).any(|f| field_tab(f) == t && FIELDS[f].key.is_some() && self.field_now(f) != field_text(&self.row, f))
    }
}
