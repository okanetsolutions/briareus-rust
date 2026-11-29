//! Port of app/screen_mcp_settings_internal.h: the MCP server form's state, shared by the screen (`mod.rs`) and its
//! view (`view.rs`).

use crate::common::Poller;
use crate::store::Slot;
use briareus_core::api::ApiClient;
use briareus_core::json::Json;
use briareus_core::mcp::{McpSecretMode, McpSignIn};
use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use windows::Win32::Foundation::{HWND, RECT};

pub(crate) const F_NAME: usize = 0;
pub(crate) const F_LABEL: usize = 1;
pub(crate) const F_URL: usize = 2;
pub(crate) const F_COMMAND: usize = 3;
pub(crate) const F_ARGS: usize = 4;
pub(crate) const F_HEADERS: usize = 5;
pub(crate) const F_ENV: usize = 6;
pub(crate) const F_CLIENT_ID: usize = 7;
pub(crate) const F_CLIENT_SECRET: usize = 8;
#[allow(dead_code)]
pub(crate) const F_SCOPE: usize = 9;
pub(crate) const F_CLIENT_NAME: usize = 10;
pub(crate) const F_CALLBACK: usize = 11;
pub(crate) const F_COUNT: usize = 12;

pub(crate) const ACT_SAVE: i32 = 1200;
pub(crate) const ACT_DELETE: i32 = 1201;
pub(crate) const ACT_TAB: i32 = 1202;
pub(crate) const ACT_TRANSPORT: i32 = 1203;
pub(crate) const ACT_ENABLED: i32 = 1204;
pub(crate) const ACT_ALL: i32 = 1205;
pub(crate) const ACT_REPO: i32 = 1206;
pub(crate) const ACT_SECRET: i32 = 1207;
pub(crate) const ACT_REDIRECT: i32 = 1208;
pub(crate) const ACT_CONNECT: i32 = 1209;
pub(crate) const ACT_SIGN_IN: i32 = 1210;
pub(crate) const ACT_BROWSER: i32 = 1211;
pub(crate) const ACT_FINISH: i32 = 1212;
pub(crate) const ACT_FOCUS: i32 = 1213;
pub(crate) const ACT_RELOAD: i32 = 1214;

pub(crate) const ID_FIELD: i32 = 2100;
pub(crate) const TIMER_STATUS: usize = 16;

pub(crate) const EN_CHANGE: i32 = 0x0300;

/// One field of the form: the body key (none for the callback), its label, its tab, and how its Edit behaves.
pub(crate) struct FieldDef {
    pub(crate) key: Option<&'static str>,
    pub(crate) label: &'static str,
    pub(crate) tab: usize,
    pub(crate) multi: bool,
    pub(crate) secret: bool,
}

const fn def(key: Option<&'static str>, label: &'static str, tab: usize, multi: bool, secret: bool) -> FieldDef {
    FieldDef { key, label, tab, multi, secret }
}

pub(crate) const FIELDS: [FieldDef; F_COUNT] = [
    def(Some("name"), "Tool name", 0, false, false),
    def(Some("label"), "Label", 0, false, false),
    def(Some("url"), "HTTP endpoint", 0, false, false),
    def(Some("command"), "Command on the core machine", 0, false, false),
    def(Some("args"), "Arguments (JSON array; spaces and empty strings are preserved)", 0, true, false),
    def(Some("headers"), "Replacement headers (JSON object)", 0, true, false),
    def(Some("env"), "Replacement environment (JSON object)", 0, true, false),
    def(Some("oauthClientId"), "OAuth client ID (empty = register automatically)", 2, false, false),
    def(Some("oauthClientSecret"), "Replacement OAuth client secret", 2, false, true),
    def(Some("oauthScope"), "OAuth scope", 2, false, false),
    def(Some("oauthClientName"), "OAuth client name", 2, false, false),
    def(None, "Complete callback URL from the browser", 0, false, true),
];

/// C `McpForm`.
pub(crate) struct McpForm {
    /// The connection the form was opened on; a replaced connection invalidates it.
    pub(crate) account: Option<Arc<ApiClient>>,
    pub(crate) row: Json,
    pub(crate) repos: Json,
    pub(crate) id: f64,
    /// What the C kept in `base.id`: "settings-mcp:<id>", or "settings-mcp:new" until the create is known.
    pub(crate) form_id: String,
    pub(crate) edits: [Option<HWND>; F_COUNT],
    pub(crate) rects: [RECT; F_COUNT],
    pub(crate) laid: [bool; F_COUNT],
    pub(crate) shown: bool,
    pub(crate) filling: bool,
    pub(crate) dirty: bool,
    pub(crate) stdio: bool,
    pub(crate) enabled: bool,
    pub(crate) all: bool,
    pub(crate) loopback: bool,
    pub(crate) uncertain: bool,
    pub(crate) conflict: bool,
    pub(crate) create_retry: bool,
    pub(crate) read_error: bool,
    pub(crate) tab: usize,
    pub(crate) secrets: [McpSecretMode; 3],
    pub(crate) sign_in: McpSignIn,
    pub(crate) read: Slot,
    pub(crate) write: Slot,
    /// Set when the pending write was let go (C `detach_write`): its answer then only refreshes Settings.
    pub(crate) write_departed: Rc<Cell<bool>>,
    pub(crate) poll: Poller,
    pub(crate) error: Option<String>,
    pub(crate) create_name: Option<String>,
}

/// Keep → Replace whole set → Clear → Keep.
pub(crate) fn next_mode(mode: McpSecretMode) -> McpSecretMode {
    match mode {
        McpSecretMode::Keep => McpSecretMode::Replace,
        McpSecretMode::Replace => McpSecretMode::Clear,
        McpSecretMode::Clear => McpSecretMode::Keep,
    }
}

pub(crate) fn mode_index(mode: McpSecretMode) -> usize {
    match mode {
        McpSecretMode::Keep => 0,
        McpSecretMode::Replace => 1,
        McpSecretMode::Clear => 2,
    }
}
