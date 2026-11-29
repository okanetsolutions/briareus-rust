//! Placeholder for app/screen_browser*.c (TODO(screen): port). Until then it draws its name.

use super::{ScreenKind, ScreenRef, placeholder};

pub const KIND: ScreenKind = ScreenKind::Browser;

/// The screen (C `browser_screen_new`); the port gives it the C constructor's arguments.
pub fn new() -> ScreenRef {
    placeholder(KIND, None)
}
