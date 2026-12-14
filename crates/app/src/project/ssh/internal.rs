//! What the SSH sessions tab's parts share (port of app/project_ssh_internal.h).

// The actions, from the host's `action_base` up.
pub(crate) const A_SERVER: i32 = 0;
pub(crate) const A_TAB: i32 = 1;
pub(crate) const A_TAB_CLOSE: i32 = 2;
pub(crate) const A_RECONNECT: i32 = 3;
pub(crate) const A_CLOSE: i32 = 4;
pub(crate) const A_FOLDER: i32 = 5;
pub(crate) const A_HISTORY: i32 = 6;

pub(crate) const LIST_W: i32 = 260;
pub(super) const SERVER_TEXT_INSET: i32 = 32;
pub(crate) const TAB_H: i32 = 30;
pub(crate) const TAB_CLOSE_W: i32 = 22;
