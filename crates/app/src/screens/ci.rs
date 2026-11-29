//! Placeholder for app/screen_ci*.c (TODO(screen): port). Until then it draws its name.

use super::{ScreenKind, ScreenRef, placeholder};

pub const KIND: ScreenKind = ScreenKind::Ci;

/// The screen (C `ci_screen_new`); the port gives it the C constructor's arguments.
pub fn new() -> ScreenRef {
    placeholder(KIND, None)
}
