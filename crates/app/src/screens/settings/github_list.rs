//! Port of app/screen_settings_github_list.c (TODO: being ported): the sidebar's GitHub accounts.

use super::SettingsScreen;
use crate::doc::Doc;
use crate::screens::Cx;

/// Whether this token may list the GitHub accounts (C `screen_settings_github_offered`).
pub fn github_offered() -> bool {
    false
}

/// Reads the accounts for the sidebar (C `screen_settings_github_load`).
pub fn github_load(s: &mut SettingsScreen, _cx: &Cx) {
    s.github_loaded = true;
}

/// An account (or the projects) changed: the sidebar reads the accounts again (C `screen_settings_github_changed_list`).
pub fn github_changed_list() {}

/// Opens account `index` of the list, or a new one for -1 (C `screen_settings_github_open`).
pub fn github_open(_s: &mut SettingsScreen, _cx: &Cx, _index: isize) {}

/// The sidebar's GitHub accounts section (C `screen_settings_github_section`).
pub fn github_section(_s: &SettingsScreen, _doc: &mut Doc, _w: i32, _selected: Option<&str>) {}
