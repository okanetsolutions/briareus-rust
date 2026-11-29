//! Placeholder for app/screen_settings_ssh*.c (TODO(screen): port).

use crate::screens::{ScreenKind, ScreenRef, placeholder};

pub const KIND: ScreenKind = ScreenKind::SettingsSsh;

pub fn new() -> ScreenRef {
    placeholder(KIND, None)
}
