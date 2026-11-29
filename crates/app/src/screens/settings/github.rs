//! Placeholder for app/screen_settings_github*.c (TODO(screen): port).

use crate::screens::{ScreenKind, ScreenRef, placeholder};

pub const KIND: ScreenKind = ScreenKind::SettingsGithub;

pub fn new() -> ScreenRef {
    placeholder(KIND, None)
}
