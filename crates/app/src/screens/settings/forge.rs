//! Placeholder for app/screen_settings_forge*.c (TODO(screen): port).

use crate::screens::{ScreenKind, ScreenRef, placeholder};

pub const KIND: ScreenKind = ScreenKind::SettingsForge;

pub fn new() -> ScreenRef {
    placeholder(KIND, None)
}
