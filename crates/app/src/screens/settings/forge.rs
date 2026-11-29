//! Port of app/screen_settings_forge.c (TODO: being ported).

use crate::screens::{ScreenKind, ScreenRef, placeholder};
use briareus_core::json::Json;

/// One Forge account's settings (C `screen_settings_forge_settings_screen_new`); a `Null` argument counts as none.
pub fn forge_settings_screen_new(row: Option<&Json>, _defaults: Option<&Json>) -> ScreenRef {
    let id = row.map_or(0.0, super::ssh_row_id);
    placeholder(ScreenKind::SettingsForge, Some(&super::forge_form_id(id)))
}
