//! Placeholder for app/screen_settings_project*.c (TODO(screen): port).

use crate::screens::{ScreenKind, ScreenRef, placeholder};

pub const KIND: ScreenKind = ScreenKind::SettingsProject;

pub fn new() -> ScreenRef {
    placeholder(KIND, None)
}
