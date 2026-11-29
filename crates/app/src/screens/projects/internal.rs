//! Port of app/screen_projects_internal.h: what both sidebar screens share, the actions and metrics, and the stand-ins
//! for app modules other ports own.
//!
//! The sidebar, as the dashboard draws it: the ＋ New session strip with WhatsApp, Mail and the 📊 and ⚑ switches, the
//! projects with their session counts, and inside a project its conversations; what Spotify plays, ☑ Select,
//! ⚙ Settings and the ⎋ Sign out button along the foot.

use crate::store::{self, with_store};
use briareus_core::json::Json;
use briareus_core::models::permission_rank;
use std::cell::Cell;

// MARK: - What both sidebar screens draw

pub const ACT_NEW: i32 = 900;
pub const ACT_FINDINGS: i32 = 901;
pub const ACT_SELECT: i32 = 902;
pub const ACT_SIGN_OUT: i32 = 903;
pub const ACT_DASHBOARD: i32 = 904;
pub const ACT_SETTINGS: i32 = 905;
pub const ACT_WHATSAPP: i32 = 906;
pub const ACT_MAIL: i32 = 907;
pub const ACT_STATUS: i32 = 908;
pub const ACT_SSH: i32 = 909;

/// The strip's metrics; WhatsApp, Status and 📊 always, Mail and ⚑ when offered.
pub(crate) const STRIP_H: i32 = 32;
pub(crate) const ICON_W: i32 = 26;
pub(crate) const STRIP_GAP: i32 = 3;
pub(crate) const STRIP_ICONS: i32 = 3;

/// The player above the foot while a media session is open: Spotify's, or whichever app plays, with ⏮ ⏯ ⏭, and under
/// them the Windows volume.
pub(crate) const PLAYER_ROW: i32 = 36;
pub(crate) const PLAYER_BUTTON: i32 = 26;
pub(crate) const VOLUME_ROW: i32 = 22;
pub(crate) const VOLUME_STEP: i32 = 5;

/// The foot's buttons, square.
pub(crate) const FOOT_BUTTON: i32 = 32;

// MARK: - Projects

/// A project row; the arg is its index.
pub const ACT_OPEN_PROJECT: i32 = 1000;

/// The lists' poll.
pub const TIMER_POLL: usize = 1;

// MARK: - Sessions

pub const ACT_BACK: i32 = 1100;
pub const ACT_BOARD: i32 = 1101;
pub const ACT_OPEN_SESSION: i32 = 1102;
pub const ACT_PICK: i32 = 1103;
pub const ACT_SELECT_ALL: i32 = 1104;
pub const ACT_BULK_CLOSE: i32 = 1105;
pub const ACT_BULK_DELETE: i32 = 1106;
pub const ACT_DELETE_ALL: i32 = 1107;
pub const ACT_FOLD_SESSION: i32 = 1108;

thread_local! {
    /// SSH approvals waiting for a decision, the ⚑ badge (C `screen_projects_g_waiting`).
    static WAITING: Cell<usize> = const { Cell::new(0) };
    /// Conversations waiting on their person, the ◉ badge (C `screen_projects_g_status`).
    static STATUS: Cell<usize> = const { Cell::new(0) };
}

/// The ⚑ badge (C `screen_projects_g_waiting`).
pub fn waiting() -> usize {
    WAITING.with(Cell::get)
}
pub(crate) fn set_waiting(n: usize) {
    WAITING.with(|w| w.set(n));
}
/// The ◉ badge (C `screen_projects_g_status`).
pub fn status_count() -> usize {
    STATUS.with(Cell::get)
}
pub(crate) fn set_status_count(n: usize) {
    STATUS.with(|w| w.set(n));
}

// MARK: - The saved-response cache

pub(crate) fn cache_value(key: &str) -> Option<Json> {
    with_store(|s| s.cache.clone())?.value(key)
}
pub(crate) fn cache_store(value: &Json, key: &str) {
    if let Some(cache) = with_store(|s| s.cache.clone()) {
        cache.store(value, key);
    }
}
pub(crate) fn cache_remove(key: &str) {
    if let Some(cache) = with_store(|s| s.cache.clone()) {
        cache.remove(key);
    }
}

// MARK: - Other ports' modules

/// SSH servers are offered where the token may list them (C `project_ssh_offered`, app/project_ssh.c).
/// TODO(wave3): project::ssh (the remote agent's port); the same check until then.
pub(crate) fn project_ssh_offered() -> bool {
    store::supports("settings_ssh_servers")
}

fn admin_device() -> bool {
    with_store(|s| s.has_device && permission_rank(Some(s.device.permission.as_str())) == 2)
}

/// C `mail_inbox_offered` (app/screen_mail_inbox.c). TODO(wave3): screens::mail_inbox (the mail agent's port).
pub(crate) fn mail_inbox_offered() -> bool {
    admin_device() && store::supports("settings_mail_accounts") && store::supports("mail_messages")
}

/// C `mail_settings_offered` (app/screen_mail.c). TODO(wave3): screens::mail (the mail agent's port).
pub(crate) fn mail_settings_offered() -> bool {
    admin_device() && store::supports("settings_mail_accounts")
}

/// What the media watcher last read (C `MediaState`, app/media.h).
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct MediaState {
    /// A media session is open.
    pub available: bool,
    /// And it is Spotify's.
    pub spotify: bool,
    pub playing: bool,
    pub can_previous: bool,
    pub can_toggle: bool,
    pub can_next: bool,
    /// The Windows volume can be read and set.
    pub has_volume: bool,
    pub muted: bool,
    /// 0...1
    pub volume: f32,
    pub title: String,
    pub artist: String,
}

/// C `MediaCommand`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MediaCommand {
    Previous,
    Toggle,
    Next,
    Mute,
}

/// C `media_state`. TODO(wave3): app::media (the convo agent's port); until then no media session is ever open, as
/// on a Windows without the media sessions, so the player is not drawn.
pub(crate) fn media_state() -> MediaState {
    MediaState::default()
}
/// C `media_command`. TODO(wave3): app::media.
pub(crate) fn media_command(command: MediaCommand) {
    let _ = command;
}
/// C `media_set_volume`. TODO(wave3): app::media.
pub(crate) fn media_set_volume(level: f32) {
    let _ = level;
}

/// C `updater_label`: the version, and whether a newer release waits (then "↑ v<latest>" in the accent).
/// TODO(wave3): app::updater (the admin agent's port); until then the running version, never highlighted.
pub(crate) fn updater_label() -> (String, bool) {
    (concat!("v", env!("CARGO_PKG_VERSION")).to_string(), false)
}
/// C `updater_menu`: the updates menu at `pt`. TODO(wave3): app::updater.
pub(crate) fn updater_menu(pane: &crate::pane::Pane, pt: windows::Win32::Foundation::POINT) {
    let _ = (pane, pt);
}
