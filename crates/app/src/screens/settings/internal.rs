//! Port of app/screen_settings_internal.h: the family's actions, field tables' types and the small helpers every form
//! shares (the C keeps `edit_text`, `set_edit_text`, `append_item` in screen_settings_project_fields.c and `note`,
//! `paint_select` in screen_settings_project_view.c; they live here so each form's module depends only on this one).

use crate::canvas::Canvas;
use crate::doc::{Doc, Item};
use crate::pane::Pane;
use crate::theme::{DT_END_ELLIPSIS, DT_LEFT, DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK, FontId, blend, px, theme};
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, GetClientRect, GetWindowTextLengthW, GetWindowTextW, HMENU, MF_CHECKED, MF_GRAYED, MF_STRING, SetWindowTextW,
};
use windows::core::PCWSTR;

// MARK: - The sidebar

pub const ACT_BACK: i32 = 1000;
pub const ACT_NEW_PROJECT: i32 = 1001;
pub const ACT_OPEN_PROJECT: i32 = 1002;
pub const ACT_NEW_PROVIDER: i32 = 1003;
pub const ACT_OPEN_PROVIDER: i32 = 1004;
pub const ACT_NEW_SSH: i32 = 1005;
pub const ACT_OPEN_SSH: i32 = 1006;
pub const ACT_NEW_FORGE: i32 = 1007;
pub const ACT_OPEN_FORGE: i32 = 1008;
pub const ACT_NEW_MCP: i32 = 1009;
pub const ACT_OPEN_MCP: i32 = 1010;
pub const ACT_MOVE_UP: i32 = 1011;
pub const ACT_MOVE_DOWN: i32 = 1012;
pub const ACT_NEW_MAIL: i32 = 1013;
pub const ACT_OPEN_MAIL: i32 = 1014;
pub const ACT_OPEN_HOME: i32 = 1015;
pub const ACT_SLEEP: i32 = 1016;
pub const ACT_NEW_GITHUB: i32 = 1017;
pub const ACT_OPEN_GITHUB: i32 = 1018;
pub const ACT_PERSONAL_CONNECTIONS: i32 = 1019;
pub const ACT_NEW_ENVOYER: i32 = 1022;
pub const ACT_OPEN_ENVOYER: i32 = 1021;

pub const MENU_UP: u32 = 1;
pub const MENU_DOWN: u32 = 2;

/// A sidebar row: a project's, an SSH server's, a Forge account's, an MCP server's, a mailbox's (C `ProjectRowData`).
#[derive(Clone, Debug, Default)]
pub struct ProjectRowData {
    pub label: String,
    pub repo: String,
    pub enabled: bool,
    pub selected: bool,
    /// ↑ and ↓ lie over it.
    pub movable: bool,
}

/// A provider's row (C `ProviderRowData`).
#[derive(Clone, Debug, Default)]
pub struct ProviderRowData {
    pub label: String,
    pub binary: String,
    pub active: bool,
    pub login: bool,
    pub endpoint: bool,
    pub selected: bool,
    pub unsaved: bool,
}

// MARK: - The project form

/// How a field is edited. `Board`: the Projects board, edited as its address. `Choice`: one of `choices`, kept as its
/// value's text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldKind {
    Text,
    List,
    Area,
    Number,
    Bool,
    Board,
    Choice,
}

/// One value a `Choice` field may take, and what its picker says for it.
#[derive(Clone, Copy, Debug)]
pub struct FieldChoice {
    pub value: &'static str,
    pub title: &'static str,
}

/// One of the form's fields: the Project key it edits, how, and the words around it. `rows` sizes a multi-line box.
#[derive(Clone, Copy, Debug)]
pub struct FieldDef {
    pub key: &'static str,
    pub kind: FieldKind,
    pub label: &'static str,
    pub cue: Option<&'static str>,
    pub hint: Option<&'static str>,
    pub rows: i32,
    pub mono: bool,
    pub choices: &'static [FieldChoice],
}

impl FieldDef {
    /// A field without a cue, hint, rows or choices (C designated initializers left them zero).
    pub const fn new(key: &'static str, kind: FieldKind, label: &'static str) -> FieldDef {
        FieldDef { key, kind, label, cue: None, hint: None, rows: 0, mono: false, choices: &[] }
    }
}

pub const F_REPO: usize = 0;
pub const F_LABEL: usize = 1;
pub const F_ENABLED: usize = 2;
pub const F_MAIL_TOOLS: usize = 3;
pub const F_LOCAL_DIR: usize = 4;
pub const F_BOARD: usize = 5;
pub const F_SETUP: usize = 6;
pub const F_PHP: usize = 7;
pub const F_DB_NAME: usize = 8;
pub const F_DB_EXT: usize = 9;
// The round limit follows the PR author, so Return goes from one to the other.
pub const F_REVIEW_AUTHOR: usize = 10;
pub const F_ROUND_LIMIT: usize = 11;
pub const F_PUBLISH: usize = 12;
pub const F_AUTO_LOOP: usize = 13;
pub const F_TEST_SHEET: usize = 14;
pub const F_TEST_RUN: usize = 15;
pub const F_QA_NOTES: usize = 16;
pub const F_SHEET_STEPS: usize = 17;
pub const F_FEEDBACK_STEPS: usize = 18;
pub const F_SECURITY_REVIEW: usize = 19;
pub const F_ENFORCE_OUTCOME: usize = 20;
pub const F_BENCHMARK: usize = 21;
pub const F_BUDGET: usize = 22;
pub const F_IS_SELF: usize = 23;
pub const F_ENV: usize = 24;
pub const F_RUN: usize = 25;
pub const F_PROFILES: usize = 26;
pub const F_COUNT: usize = 27;

/// The provider, model and effort pickers: the code review's, each errand step's, and the orchestrator's workers'.
/// A flat row edits three keys of the project; a step edits its entry in `stepRuntimes`.
pub const R_REVIEW: usize = 0;
pub const R_TEST_SHEET: usize = 1;
pub const R_TEST_RUN: usize = 2;
pub const R_WORKER: usize = 3;
pub const R_COUNT: usize = 4;

#[derive(Clone, Copy, Debug)]
pub struct RuntimeDef {
    pub provider_key: Option<&'static str>,
    pub model_key: Option<&'static str>,
    pub effort_key: Option<&'static str>,
    pub step: Option<&'static str>,
    pub none: &'static str,
    pub provider_label: &'static str,
}

/// A runtime row's choice; provider 0 is the row's `none`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RuntimePick {
    pub provider_id: i32,
    pub model: Option<String>,
    pub effort: Option<String>,
}

/// The dashboard's sections, as tabs along the top of the form, the way the pull request page lays out its own.
pub const T_PROJECT: usize = 0;
pub const T_DATABASE: usize = 1;
pub const T_REVIEW: usize = 2;
pub const T_ORCHESTRATOR: usize = 3;
pub const T_ENV: usize = 4;
pub const T_RUN: usize = 5;
pub const T_COUNT: usize = 6;

pub const ACT_SAVE: i32 = 1100;
pub const ACT_CLONE: i32 = 1101;
pub const ACT_DELETE: i32 = 1102;
pub const ACT_TAB: i32 = 1103;
pub const ACT_TOGGLE: i32 = 1104;
pub const ACT_PICK: i32 = 1105;
pub const ACT_FOCUS: i32 = 1106;
pub const ACT_CHOOSE: i32 = 1107;
/// ACT_CHOOSE's argument: the field times CHOICE_STRIDE, plus the choice's index.
pub const CHOICE_STRIDE: isize = 16;

pub const ID_FIELD: i32 = 2000;

/// A long box grows to this many lines, and scrolls inside past it.
pub const MAX_ROWS: i32 = 40;

/// A picker's box (C `SelectData`).
#[derive(Clone, Debug, Default)]
pub struct SelectData {
    pub text: String,
    pub enabled: bool,
}

// MARK: - The SSH server form

/// An SSH server's boxes, as the web's form has them, each on one of the tabs below. The database login under them is
/// write-only on the server: the row says only whether one is stored (`hasDbCredentials`), so the username is read
/// back through `GET …/db-credentials` and the password box stays empty, sent only when something is typed in it.
pub const S_LABEL: usize = 0;
pub const S_HOST: usize = 1;
pub const S_PORT: usize = 2;
pub const S_USER: usize = 3;
pub const S_KEY: usize = 4;
pub const S_PASSWORD: usize = 5;
pub const S_SUDO_PASSWORD: usize = 6;
pub const S_DBHOST: usize = 7;
pub const S_DBPORT: usize = 8;
pub const S_DBUSER: usize = 9;
pub const S_DBPASS: usize = 10;
pub const S_COUNT: usize = 11;

/// The two pickers: the project whose sessions may use the server, and whether its commands wait for approval.
pub const SP_REPO: usize = 0;
pub const SP_MODE: usize = 1;
pub const SP_COUNT: usize = 2;

/// The form's cells, two to a row: what the server is, how it is reached, and what it may run unasked.
pub const C_LABEL: usize = 0;
pub const C_REPO: usize = 1;
pub const C_HOST: usize = 2;
pub const C_PORT: usize = 3;
pub const C_USER: usize = 4;
pub const C_KEY: usize = 5;
pub const C_MODE: usize = 6;
pub const C_ENABLED: usize = 7;
pub const C_DBHOST: usize = 8;
pub const C_DBPORT: usize = 9;
pub const C_DBUSER: usize = 10;
pub const C_DBPASS: usize = 11;

/// The form's tabs: the server itself, and the database login on it. The open one stays open from one server to the
/// next.
pub const ST_SERVER: usize = 0;
pub const ST_DATABASE: usize = 1;
pub const ST_COUNT: usize = 2;

pub const ACT_SSH_SAVE: i32 = 1200;
pub const ACT_SSH_CLONE: i32 = 1201;
pub const ACT_SSH_DELETE: i32 = 1202;
pub const ACT_SSH_TOGGLE: i32 = 1203;
pub const ACT_SSH_PICK: i32 = 1204;
pub const ACT_SSH_FOCUS: i32 = 1205;
pub const ACT_SSH_TAB: i32 = 1206;
pub const ACT_SSH_SECRET: i32 = 1207;
pub const ACT_SSH_MONITOR_ISSUE: i32 = 1208;
pub const ACT_SSH_MONITOR_REVOKE: i32 = 1209;

pub const ID_SSH_FIELD: i32 = 2100;

// MARK: - The Forge account form

/// A Forge account's boxes. The token is write-only: the server never sends it back, so its box starts empty and a
/// save with it empty keeps the stored one.
pub const G_LABEL: usize = 0;
pub const G_ORG: usize = 1;
pub const G_TOKEN: usize = 2;
pub const G_COUNT: usize = 3;

pub const ACT_FORGE_SAVE: i32 = 1300;
pub const ACT_FORGE_DELETE: i32 = 1301;
pub const ACT_FORGE_REPO: i32 = 1302;
pub const ACT_FORGE_FOCUS: i32 = 1303;

pub const ID_FORGE_FIELD: i32 = 2200;

/// How the Projects tick list compares repositories (C `SettingsReposMatch`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReposMatch {
    Exact,
    IgnoreCase,
}

// MARK: - Shared helpers

/// The pane's side margin: where content coordinates start in its client area (C `screen_settings_margin_of`).
pub fn margin_of(pane: &Pane) -> i32 {
    let mut rc = RECT::default();
    // SAFETY: a valid out pointer; the pane's window may be gone, which leaves `rc` empty.
    unsafe {
        let _ = GetClientRect(pane.hwnd(), &mut rc);
    }
    (rc.right - rc.left - pane.content_width()) / 2
}

/// UTF-16 with a terminating NUL, for Win32.
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// An edit's text, its line breaks as `\n` (C `screen_settings_edit_text`).
pub fn edit_text(edit: HWND) -> String {
    // SAFETY: reads the text of a window into a buffer of the length it reports.
    let text = unsafe {
        let n = GetWindowTextLengthW(edit).max(0) as usize;
        let mut buf = vec![0u16; n + 1];
        let got = GetWindowTextW(edit, &mut buf).max(0) as usize;
        String::from_utf16_lossy(&buf[..got.min(n)])
    };
    text.replace("\r\n", "\n")
}

/// Sets an edit's text, its `\n` as the `\r\n` an edit shows as a line break (C `screen_settings_set_edit_text`).
pub fn set_edit_text(edit: HWND, text: &str) {
    let w = wide(&text.replace('\n', "\r\n"));
    // SAFETY: the buffer outlives the call.
    unsafe {
        let _ = SetWindowTextW(edit, PCWSTR(w.as_ptr()));
    }
}

/// Adds a string item to a popup menu (C `screen_settings_append_item`).
pub fn append_item(menu: HMENU, id: u32, text: &str, checked: bool, enabled: bool) {
    let w = wide(text);
    let mut flags = MF_STRING;
    if checked {
        flags |= MF_CHECKED;
    }
    if !enabled {
        flags |= MF_GRAYED;
    }
    // SAFETY: the buffer outlives the call; the menu is the caller's.
    unsafe {
        let _ = AppendMenuW(menu, flags, id as usize, PCWSTR(w.as_ptr()));
    }
}

/// A muted caption under a field (C `screen_settings_note`).
pub fn note(doc: &mut Doc, x: i32, w: i32, text: &str) {
    doc.text(x, w, text, FontId::Caption, theme().muted, DT_LEFT | DT_WORDBREAK);
    doc.space(px(10));
}

/// Paints a picker's box: its text and a ⌄ (C `screen_settings_paint_select`).
pub fn paint_select(d: &SelectData, doc: &Doc, it: &Item, cv: &mut Canvas, rc: &RECT) {
    let t = theme();
    let hovered = d.enabled && doc.item_hovered(it);
    let fill = if d.enabled { t.raise } else { blend(t.raise, t.canvas, 0.5) };
    cv.fill_round_rect(rc, px(6), fill, if hovered { t.accent_dim } else { t.line });
    let mut tr = RECT { left: rc.left + px(12), right: rc.right - px(28), ..*rc };
    cv.draw_text(&d.text, &mut tr, FontId::Footnote, if d.enabled { t.ink } else { t.muted }, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
    let c = RECT { left: rc.right - px(26), right: rc.right - px(10), ..*rc };
    cv.draw_glyph('\u{E70D}', &c, FontId::IconSmall, if d.enabled { t.ink } else { t.muted });
}

/// Lays a picker's box at `rc`, with `action`/`arg` when enabled; returns its item (C `doc_add(.., paint_select)`).
pub fn add_select(doc: &mut Doc, rc: &RECT, text: &str, enabled: bool, action: i32, arg: isize) -> usize {
    let d = SelectData { text: text.to_string(), enabled };
    let painted = d.clone();
    let paint: crate::doc::ItemPaint = Box::new(move |doc, it, cv, rc| paint_select(&painted, doc, it, cv, rc));
    let i = doc.add(rc, crate::doc::Paint::Custom(paint));
    if let Some(it) = doc.item_mut(i) {
        it.text = Some(d.text.clone());
        it.data = Some(Box::new(d));
        if enabled {
            it.action = action;
            it.arg = arg;
            it.hand = true;
        }
    }
    i
}
