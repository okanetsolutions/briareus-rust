//! Port of app/screen_provider_settings_internal.h: the provider form's state, shared by its parts.

use crate::store::Slot;
use briareus_core::json::Json;
use std::cell::Cell;
use std::rc::Rc;
use windows::Win32::Foundation::{HWND, RECT};

/// How a binary authenticates: its own login only, a choice of login or API token, or a key only.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BinaryAuth {
    Login,
    Choice,
    Key,
}

/// One known binary (C `screen_provider_settings_BINARIES_type`).
#[derive(Clone, Copy, Debug)]
pub(crate) struct BinaryInfo {
    pub id: &'static str,
    pub title: &'static str,
    pub auth: BinaryAuth,
    pub note: Option<&'static str>,
}

pub(crate) const BINARY_COUNT: usize = 6;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FieldKind {
    Text,
    List,
}

/// One of the form's boxes: the Provider key it edits (`None` for the login code, which is not part of the row).
#[derive(Clone, Copy, Debug)]
pub(crate) struct FieldDef {
    pub key: Option<&'static str>,
    pub kind: FieldKind,
    pub label: &'static str,
    pub cue: Option<&'static str>,
    pub rows: i32,
    pub mono: bool,
    pub secret: bool,
}

pub(crate) const F_LABEL: usize = 0;
pub(crate) const F_BASE_URL: usize = 1;
pub(crate) const F_API_KEY: usize = 2;
pub(crate) const F_MODELS: usize = 3;
pub(crate) const F_EFFORTS: usize = 4;
pub(crate) const F_DEFAULT_MODEL: usize = 5;
pub(crate) const F_DEFAULT_EFFORT: usize = 6;
pub(crate) const F_LOGIN_CODE: usize = 7;
pub(crate) const F_COUNT: usize = 8;

/// The dashboard's sections as tabs, as the project form has them. Status is a saved provider's alone.
pub(crate) const T_PROVIDER: usize = 0;
pub(crate) const T_MODELS: usize = 1;
pub(crate) const T_STATUS: usize = 2;
pub(crate) const T_COUNT: usize = 3;

pub(crate) const ACT_SAVE: i32 = 1200;
pub(crate) const ACT_CLONE: i32 = 1201;
pub(crate) const ACT_DELETE: i32 = 1202;
pub(crate) const ACT_TAB: i32 = 1203;
pub(crate) const ACT_ACTIVE: i32 = 1204;
pub(crate) const ACT_BINARY: i32 = 1205;
pub(crate) const ACT_MODE: i32 = 1206;
pub(crate) const ACT_FOCUS: i32 = 1207;
pub(crate) const ACT_LOGIN: i32 = 1208;
pub(crate) const ACT_FINISH: i32 = 1209;
pub(crate) const ACT_TEST: i32 = 1210;
pub(crate) const ACT_CHECK: i32 = 1211;
pub(crate) const ACT_COPY_CODE: i32 = 1212;

pub(crate) const ID_FIELD: i32 = 2100;

pub(crate) const TIMER_LOGIN: usize = 7;

pub(crate) const MAX_ROWS: i32 = 40;

/// The provider form (C `FormScreen`).
#[derive(Default)]
pub(crate) struct FormScreen {
    /// The OpenAPI enum; `None` uses the known registry.
    pub binary_ids: Option<Json>,
    pub req_binaries: Slot,
    pub binaries_loaded: bool,
    /// What the form was filled from: the saved row, the defaults, or a clone's values.
    pub row: Json,
    /// 0 until the provider is saved.
    pub id: i32,
    /// The id the screen shows ("settings-provider:<id>"); see `form_set_id`.
    pub screen_id: String,
    pub edits: [Option<HWND>; F_COUNT],
    pub rects: [RECT; F_COUNT],
    pub laid: [bool; F_COUNT],
    pub clipped: [bool; F_COUNT],
    pub lines: [i32; F_COUNT],
    /// Active, and the Mode: an API token rather than the CLI's own login.
    pub active: bool,
    pub token: bool,
    pub binary: String,
    /// GET /settings/providers/{id}/status's `status`.
    pub status: Option<Json>,
    pub status_error: Option<String>,
    /// The read under way was asked with `fresh`.
    pub status_fresh: bool,
    pub test_result: Option<String>,
    pub test_failed: bool,
    /// The auth snapshot at the start of the current device login.
    pub login_from: Option<Json>,
    /// codex's code to type on its confirm page.
    pub device_code: Option<String>,
    /// A claude login waits for the code its authorization page shows.
    pub code_wanted: bool,
    /// The next of LOGIN_WAITS_MS.
    pub login_wait: usize,
    pub req_save: Slot,
    pub req_delete: Slot,
    pub req_status: Slot,
    pub req_login: Slot,
    pub req_test: Slot,
    /// A leave confirmation is up.
    pub modal: bool,
    pub dirty: bool,
    pub filling: bool,
    pub shown: bool,
    pub tab_dot: bool,
    /// The focused field, shared with the boxes' painters (they read it at paint time, as the C read `s->focused`).
    pub focused: Rc<Cell<Option<usize>>>,
    pub focus_first: Option<usize>,
    pub error: Option<String>,
}

// TODO(wave3): screens::settings (`settings_providers_changed`, `settings_select_id`); the settings agent owns them.
/// C `settings_providers_changed`: the settings sidebar reads its providers again (`cleared` after a delete).
pub(crate) fn settings_providers_changed(_cleared: bool) {}
/// C `settings_select_id`: the settings sidebar marks the row with this id.
pub(crate) fn settings_select_id(_id: &str) {}
