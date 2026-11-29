//! What the SFTP sessions tab's parts share (port of app/project_sftp_internal.h).
//!
//! A project's SFTP sessions tab, beside its SSH sessions: the SSH servers registered for the project in Settings down
//! the left, and its open SFTP sessions as tabs over the server's file tree on the right. A click on a server opens an
//! SFTP session to it (or returns to the open one); the tree opens at the folder the server starts in, its folders
//! open with a click, and files go up (⇧ Upload, or dropped from Explorer onto a folder) and down (⇩ Download, or a
//! double click). Sessions run this PC's OpenSSH sftp client (sftp_session.rs), so its keys, agent and ~/.ssh/config
//! apply.

// The actions, from the host's `action_base` up.
pub(crate) const A_SERVER: i32 = 0;
pub(crate) const A_TAB: i32 = 1;
pub(crate) const A_TAB_CLOSE: i32 = 2;
pub(crate) const A_RECONNECT: i32 = 3;
pub(crate) const A_CLOSE: i32 = 4;
pub(crate) const A_ROW: i32 = 5;
pub(crate) const A_TWISTY: i32 = 6;
pub(crate) const A_UPLOAD: i32 = 7;
pub(crate) const A_DOWNLOAD: i32 = 8;
pub(crate) const A_MKDIR: i32 = 9;
pub(crate) const A_SHOW_DOWNLOAD: i32 = 10;
pub(crate) const A_HOME: i32 = 11;

pub(crate) const LIST_W: i32 = 260;
pub(crate) const TAB_H: i32 = 30;
pub(crate) const TAB_CLOSE_W: i32 = 22;
pub(crate) const ROW_H: i32 = 28;
pub(crate) const INDENT: i32 = 18;

pub(crate) const MENU_DOWNLOAD: i32 = 1;
pub(crate) const MENU_UPLOAD: i32 = 2;
pub(crate) const MENU_UPLOAD_FOLDER: i32 = 3;
pub(crate) const MENU_MKDIR: i32 = 4;
pub(crate) const MENU_RENAME: i32 = 5;
pub(crate) const MENU_DELETE: i32 = 6;
pub(crate) const MENU_REFRESH: i32 = 7;
pub(crate) const MENU_COPY_PATH: i32 = 8;

/// A row of the tree: its twisty, its icon, its name, and a file's size and date.
#[derive(Clone, Debug, Default)]
pub(crate) struct RowData {
    pub name: String,
    pub size: Option<String>,
    pub when: Option<String>,
    pub depth: i32,
    pub folder: bool,
    pub open: bool,
    pub link: bool,
    pub selected: bool,
    pub home: bool,
}

/// A row's tree row: where its tree row lay, in content coordinates, as last laid out.
#[derive(Clone, Debug, Default)]
pub(crate) struct LaidRow {
    pub path: String,
    pub top: i32,
    pub bottom: i32,
}
