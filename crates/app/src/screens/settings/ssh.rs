//! Port of app/screen_settings_ssh.c (TODO: being ported).

use crate::screens::{ScreenKind, ScreenRef, placeholder};
use briareus_core::json::Json;

/// One SSH server's settings (C `screen_settings_ssh_settings_screen_new`); a `Null` argument counts as none.
pub fn ssh_settings_screen_new(row: Option<&Json>, _defaults: Option<&Json>) -> ScreenRef {
    let id = row.map_or(0.0, super::ssh_row_id);
    placeholder(ScreenKind::SettingsSsh, Some(&super::ssh_form_id(id)))
}
