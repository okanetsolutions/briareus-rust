//! Port of app/screen_settings_github.c (TODO: being ported).

use crate::screens::{ScreenKind, ScreenRef, placeholder};
use briareus_core::json::Json;

/// One GitHub account's settings (C `screen_settings_github_settings_screen_new`); a `Null` argument counts as none.
pub fn github_settings_screen_new(_row: Option<&Json>, _defaults: Option<&Json>) -> ScreenRef {
    placeholder(ScreenKind::SettingsGithub, Some("settings-github:new"))
}
