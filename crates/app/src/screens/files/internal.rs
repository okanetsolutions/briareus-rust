//! Port of app/screen_files_internal.h: a pull request's changed files as GitHub's Files changed tab, the tree of
//! paths on the left, the chosen file's diff beside it. The component is laid out inside the pull request screen, and
//! the standalone screen wraps it for the conversation's menu.

use crate::project::TabHost;
use crate::store::Slot;
use crate::theme::Color;
use briareus_core::diff::DiffLine;
use briareus_core::models::{Project, PullFileList};

// MARK: - Tree

/// A directory or file of the tree. Directories that hold only one child directory are shown as one row, `a/b/c`, as
/// GitHub does.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct TreeNode {
    /// The row's text.
    pub name: String,
    /// The full directory path (files: the filename).
    pub path: String,
    /// The index into the list, or `None` for a directory.
    pub file: Option<usize>,
    /// Taken into its parent by the compaction (C `file == -2`).
    pub dropped: bool,
    pub kids: Vec<usize>,
    pub depth: i32,
}

/// C `struct PullFiles`: the changed files of pull request `number`, laid out inside a host screen.
pub struct PullFiles {
    pub(crate) host: TabHost<PullFiles>,
    pub(crate) action_base: i32,
    pub(crate) page_timer: usize,
    pub(crate) project: Project,
    pub(crate) number: i32,
    pub(crate) list: PullFileList,
    pub(crate) loading: bool,
    pub(crate) changed: bool,
    pub(crate) confirmed: bool,
    pub(crate) retried: bool,
    pub(crate) error: Option<String>,
    pub(crate) req: Slot,
    pub(crate) archive: crate::project::archive::ArchiveDownload,
    // The tree, rebuilt when the list changes.
    pub(crate) nodes: Vec<TreeNode>,
    pub(crate) tree_files: usize,
    pub(crate) tree_valid: bool,
    /// Directory paths folded by the user.
    pub(crate) collapsed: Vec<String>,
    // The chosen file and its parsed patch.
    pub(crate) selected: Option<usize>,
    pub(crate) selected_path: Option<String>,
    pub(crate) lines: Vec<DiffLine>,
    pub(crate) lines_for: Option<usize>,
    pub(crate) wrap: bool,
}

pub(crate) const ACT_SELECT: i32 = 0;
pub(crate) const ACT_TOGGLE: i32 = 1;
pub(crate) const ACT_RETRY: i32 = 2;
pub(crate) const ACT_WRAP: i32 = 3;
pub(crate) const ACT_OPEN_URL: i32 = 4;
pub(crate) const ACT_ARCHIVE: i32 = 5;

/// The actions the component uses from its `action_base` up (C `PULL_FILES_ACTIONS`).
pub const ACTIONS: i32 = 8;

// MARK: - Painting

/// A file's status mark: its glyph and colour.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct MarkData {
    pub glyph: char,
    pub color: Color,
}

// MARK: - Standalone screen

pub(crate) const ACT_FILES_BASE: i32 = 1000;

pub(crate) const TIMER_NEXT_PAGE: usize = 5;
