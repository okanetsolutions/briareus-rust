//! Port of app/screen_projects*.c, as far as the app shell needs it (TODO(screen): the rest): the sidebar's project
//! list, read with `list_projects`, and its footer.
//
// CONTRACT (app-foundation skeleton): `new` is fixed; the rest is the port's.

use super::{ScreenKind, ScreenRef, placeholder};

pub const KIND: ScreenKind = ScreenKind::Projects;

/// C `projects_screen_new`: the sidebar's root.
pub fn new() -> ScreenRef {
    placeholder(KIND, Some("projects"))
}
