//! Placeholder for app/screen_settings*.c (TODO(screen): port), with its forms in sub-modules.

use super::{ScreenKind, ScreenRef, placeholder};

pub mod forge;
pub mod github;
pub mod project;
pub mod ssh;

pub const KIND: ScreenKind = ScreenKind::Settings;

/// The sidebar's Settings (C `settings_screen_new`).
pub fn new() -> ScreenRef {
    placeholder(KIND, None)
}
