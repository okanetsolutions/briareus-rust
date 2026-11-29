//! Port of app/screen_settings_project.c (TODO: being ported).

use crate::screens::{ScreenKind, ScreenRef, placeholder};
use briareus_core::json::Json;

/// One project's settings, the dashboard's project form. `row` is the server's Project (`None` with `defaults` for a
/// new one); a `Null` argument counts as none (C `project_settings_screen_new`).
pub fn project_settings_screen_new(row: Option<&Json>, _defaults: Option<&Json>) -> ScreenRef {
    let id = row.map_or(0, super::row_id);
    placeholder(ScreenKind::SettingsProject, Some(&super::form_id(id)))
}
