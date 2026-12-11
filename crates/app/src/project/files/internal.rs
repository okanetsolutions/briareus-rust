//! Port of app/project_files_internal.h: the Files tab's state, shared by its parts.
//!
//! A project's Files tab: its repository as PhpStorm's project view shows it, read through the project's GitHub
//! account with GITHUB_TOKEN fallback (`repo_tree`, `repo_file`), so no checkout or personal token is needed.
//! The tree is on the left, folders first, at the branch the header's picker names (the default one until
//! another is picked). Files open as tabs on the right, each read at the commit the tree was read at, so what
//! opens matches the tree shown while the branch moves on; their lines are numbered and coloured by language,
//! and select and copy as text. A binary file, or one over 1 MB, shows its size and a link to GitHub.
//! The last tree read at each branch is kept in the response cache and shown at once on the next visit while the server
//! is read again; a file read at a commit is kept too, and shown from there whenever the tree is at that commit.
//!
//! Over the tree, PhpStorm's four finders: Go to Class (Ctrl+N), Go to File (Ctrl+Shift+N), Go to Symbol
//! (Ctrl+Shift+Alt+N) and Find in Files (Ctrl+Shift+F). Files need only the tree; the other three search an index of
//! the repository's source kept on this PC, in the encrypted response cache: every indexable file (repo_indexable) read
//! through the API at the tree's commit, a few at a time. When the branch moves on, the index walks back through the
//! new commits (`GET /commits/{sha}`) and reads again only the files they changed; one too far behind is read anew.

use crate::project::TabHost;
use crate::store::Slot;
use briareus_core::highlight::CodeToken;
use briareus_core::repo::{RepoFile, RepoLine, RepoTree};
use briareus_core::repo_index::{RepoIndex, RepoTextHit};
use std::time::Instant;
use windows::Win32::Foundation::{HWND, RECT};

// The actions, from the host's `action_base` up.
pub(crate) const A_ROW: i32 = 0;
pub(crate) const A_RESULT: i32 = 1;
pub(crate) const A_TAB: i32 = 2;
pub(crate) const A_TAB_CLOSE: i32 = 3;
pub(crate) const A_BRANCH: i32 = 4;
pub(crate) const A_OPEN_GITHUB: i32 = 5;
pub(crate) const A_COPY: i32 = 6;
pub(crate) const A_RETRY: i32 = 7;
pub(crate) const A_FOCUS_FIND: i32 = 8;
pub(crate) const A_CLEAR_FIND: i32 = 9;
pub(crate) const A_RETRY_FILE: i32 = 10;
pub(crate) const A_MODE: i32 = 11;
pub(crate) const A_INDEX_RETRY: i32 = 12;
pub(crate) const A_ARCHIVE: i32 = 13;

/// The finder's edit control id.
pub(crate) const ID_FIND: i32 = 0x5F30;

pub(crate) const MAX_TABS: usize = 20;
/// The largest tree and file answers kept in the cache, serialized.
pub(crate) const TREE_CACHE_MAX_BYTES: usize = 16 * 1024 * 1024;
pub(crate) const FILE_CACHE_MAX_BYTES: usize = 2 * 1024 * 1024;
pub(crate) const MAX_RESULTS: usize = 50;
pub(crate) const MAX_HITS: usize = 200;
pub(crate) const GUTTER_BLOCK: usize = 64;

/// The finders, in the order their picker shows them.
pub(crate) const FIND_CLASSES: usize = 0;
pub(crate) const FIND_FILES: usize = 1;
pub(crate) const FIND_SYMBOLS: usize = 2;
pub(crate) const FIND_TEXT: usize = 3;
pub(crate) const FIND_MODES: usize = 4;

/// Files read at once while indexing; commits walked back before reading the index anew; symbols worked out again at
/// most this often (ms) while a search waits on an index being filled.
pub(crate) const FETCH_PARALLEL: usize = 4;
pub(crate) const WALK_MAX: i32 = 50;
pub(crate) const SYMBOLS_EVERY_MS: u128 = 3000;

/// A file open as a tab, and its lines once read (C `FileTab`; `owner` is the tab that holds it).
#[derive(Default)]
pub struct FileTab {
    /// Finds the tab again when its read completes (the C completion's `owner` pointer).
    pub(crate) id: u64,
    pub(crate) path: String,
    /// The server's answer, once `loaded`.
    pub(crate) file: RepoFile,
    pub(crate) loaded: bool,
    /// The ref it was read at; a tree read at another commit reads it again.
    pub(crate) read_at: Option<String>,
    pub(crate) error: Option<String>,
    pub(crate) req: Slot,
    /// The commit being looked up in the cache before asking the server, while that read is under way.
    pub(crate) cache_at: Option<String>,
    /// Worked out once per answer: the lines, and each one's runs (line i's are tokens[first[i]] up to
    /// tokens[first[i + 1]]).
    pub(crate) lines: Vec<RepoLine>,
    pub(crate) tokens: Vec<CodeToken>,
    pub(crate) first: Vec<usize>,
    /// The longest line, in columns.
    pub(crate) widest: usize,
}

/// The Files tab (C `ProjectFiles`).
pub struct ProjectFiles {
    pub(crate) repo: String,
    pub(crate) host: TabHost<ProjectFiles>,
    pub(crate) base: i32,
    /// The branch picked; `None` for the default one (C `ref`).
    pub(crate) git_ref: Option<String>,
    /// C `tree` + `has_tree`.
    pub(crate) tree: Option<RepoTree>,
    /// The server answered since the tab was first opened.
    pub(crate) loaded: bool,
    pub(crate) error: Option<String>,
    pub(crate) req: Slot,
    pub(crate) archive: crate::project::archive::ArchiveDownload,
    /// The branch the tree shown was read for (`git_ref` then), whether from the server or the cache.
    pub(crate) tree_ref: Option<String>,
    /// Numbers each read of the tree, so a cached tree read for an earlier one is not taken.
    pub(crate) tree_seq: u64,
    // The branch picker's choices, read once.
    pub(crate) branches: Vec<String>,
    pub(crate) default_branch: Option<String>,
    pub(crate) branches_read: bool,
    pub(crate) req_branches: Slot,
    pub(crate) tabs: Vec<FileTab>,
    /// `None` for none (C -1).
    pub(crate) active: Option<usize>,
    pub(crate) next_tab_id: u64,
    // The finder: its edit, where the last layout put it, and what it finds: tree entries (Files), the index's symbols
    // (Classes, Symbols) or lines (Text, `hits`).
    pub(crate) find: Option<HWND>,
    pub(crate) find_rc: RECT,
    pub(crate) find_laid: bool,
    pub(crate) mode: usize,
    pub(crate) query: Option<String>,
    pub(crate) results: Vec<usize>,
    pub(crate) hits: Vec<RepoTextHit>,
    pub(crate) text_total: usize,
    pub(crate) pick: usize,
    // The index: read from disk once per branch, then brought to the tree's commit (`target`) by walking back through
    // the commits since its own (`walk_at`, gathering `changed`) and reading the files in `queue`.
    pub(crate) index: RepoIndex,
    pub(crate) index_read: bool,
    pub(crate) index_dirty: bool,
    pub(crate) symbols_stale: bool,
    pub(crate) symbols_at: Option<Instant>,
    /// The read from disk under way (C `IndexLoad *loading`): its number, so one let go is not taken.
    pub(crate) loading: Option<u64>,
    pub(crate) load_seq: u64,
    pub(crate) target: Option<String>,
    pub(crate) walk_at: Option<String>,
    pub(crate) changed: Vec<String>,
    pub(crate) walk_steps: i32,
    pub(crate) req_walk: Slot,
    /// The files to read at `target`; `Some` once reading started (C non-NULL `queue`).
    pub(crate) queue: Option<Vec<String>>,
    pub(crate) queue_next: usize,
    pub(crate) fetched: usize,
    pub(crate) fetch: [Slot; FETCH_PARALLEL],
    pub(crate) index_error: Option<String>,
    // A line to show once its file is laid out: a symbol's or a text hit's.
    pub(crate) goto_path: Option<String>,
    pub(crate) goto_line: i32,
    /// `None` until the lit line is laid out (C -1).
    pub(crate) goto_y: Option<i32>,
    pub(crate) goto_scroll: bool,
    pub(crate) timer: usize,
}

/// The first seven characters of a commit (C `%.7s`).
pub(crate) fn short_sha(sha: &str) -> &str {
    match sha.char_indices().nth(7) {
        Some((at, _)) => &sha[..at],
        None => sha,
    }
}
