//! Port of app/screen_projects_internal.h: what both sidebar screens share, the actions and metrics, and the stand-ins
//! for app modules other ports own.
//!
//! The sidebar, as the dashboard draws it: the ＋ New session strip with WhatsApp, Mail and the 📊 and ⚑ switches, the
//! projects with their session counts, and inside a project its conversations; what Spotify plays, ☑ Select,
//! ⚙ Settings and the ⎋ Sign out button along the foot.

use crate::store::with_store;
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
/// The icon buttons are squares as tall as the strip, narrowing to `ICON_MIN_W` so ＋ New session keeps `NEW_MIN_W`.
pub(crate) const STRIP_H: i32 = 36;
pub(crate) const ICON_MIN_W: i32 = 26;
pub(crate) const NEW_MIN_W: i32 = 120;
pub(crate) const STRIP_GAP: i32 = 6;
pub(crate) const STRIP_ICONS: i32 = 3;
/// The space under the strip, inside the pinned band.
pub(crate) const STRIP_BELOW: i32 = 12;

/// The player above the foot while a media session is open: Spotify's, or whichever app plays, with ⏮ ⏯ ⏭, and under
/// them the Windows volume. The row holds the 40px art tile.
pub(crate) const PLAYER_ROW: i32 = 44;
pub(crate) const PLAYER_ART: i32 = 40;
pub(crate) const PLAYER_BUTTON: i32 = 30;
pub(crate) const VOLUME_ROW: i32 = 32;
pub(crate) const VOLUME_STEP: i32 = 5;

/// The foot's buttons, square.
pub(crate) const FOOT_BUTTON: i32 = 32;

// MARK: - Projects

/// A project row; the arg is its index.
pub const ACT_OPEN_PROJECT: i32 = 1000;
pub const ACT_ALL: i32 = 1001;
pub const ACT_SLACK: i32 = 1009;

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
pub const ACT_PIN_SESSION: i32 = 1109;
pub const ACT_FOCUS_SEARCH: i32 = 1110;
pub(crate) const ID_SESSION_SEARCH: i32 = 0x5F31;

thread_local! {
    /// Approvals waiting for a decision, the ⚑ badge (C `screen_projects_g_waiting`).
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

fn admin_device() -> bool {
    with_store(|s| s.has_device && permission_rank(Some(s.device.permission.as_str())) == 2)
}

/// C `mail_inbox_offered` (app/screen_mail_inbox.c).
pub(crate) use crate::screens::mail_inbox::mail_inbox_offered;

/// C `mail_settings_offered` (app/screen_mail.c).
pub(crate) use crate::screens::mail::mail_settings_offered;

// The player above the foot (app/media.c).
pub(crate) use crate::media::{MediaCommand, MediaState, media_command, media_set_volume};

#[cfg(test)]
thread_local! {
    /// A player state a test shows in place of the watcher's (the screenshots start no media watcher).
    static TEST_MEDIA: std::cell::RefCell<Option<MediaState>> = const { std::cell::RefCell::new(None) };
}

/// Shows `state` in this thread's player instead of the watcher's, or the watcher's again with `None`.
#[cfg(test)]
pub(crate) fn set_test_media_state(state: Option<MediaState>) {
    TEST_MEDIA.with(|m| *m.borrow_mut() = state);
}

/// What the player shows: the watcher's latest state (or, in tests, the one a test set).
pub(crate) fn media_state() -> MediaState {
    #[cfg(test)]
    if let Some(state) = TEST_MEDIA.with(|m| m.borrow().clone()) {
        return state;
    }
    crate::media::media_state()
}

/// C `updater_label`: the version, and whether a newer release waits (then "↑ v<latest>" in the accent).
pub(crate) fn updater_label() -> (String, bool) {
    crate::updater::label()
}
/// C `updater_menu`: the updates menu at `pt`.
pub(crate) fn updater_menu(pane: &crate::pane::Pane, pt: windows::Win32::Foundation::POINT) {
    crate::updater::menu(pane, pt);
}
