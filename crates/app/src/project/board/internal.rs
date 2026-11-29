//! Port of app/project_board_internal.h.
//!
//! A project's Board tab, after Issues: the GitHub Projects board named in the project's settings, filtered and
//! grouped the way its view is on GitHub (`project_board`). Columns run side by side, each with its count and its
//! number fields totalled (Story Points). The columns reach the view's bottom and each scrolls on its own; a wide board
//! scrolls sideways with the bar at the bottom, or Shift and the wheel. An assignee picker narrows the cards, as
//! GitHub's filter bar does. Only this project's cards are shown, so a board shared by several repositories reads as
//! this one's. A card opens its issue or pull request in a side panel over the board, as GitHub's board does. An issue
//! card lists the pull requests that close it, from the host's `pulls` read; this project's open the same way, others
//! on GitHub. A card dragged to another column moves there at once and on GitHub through `project_board_move`, as
//! dragging it on GitHub's board does; a refusal puts the board back as GitHub has it, and a read that lags behind the
//! move keeps it where it went.

use crate::project::TabHost;
use crate::store::Slot;
use briareus_core::board::{IssueSummary, ProjectBoard, PullSummary};
use briareus_core::models::Project;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

// The actions, from the host's `action_base` up.
pub(crate) const A_CARD: i32 = 0;
pub(crate) const A_OPEN_GITHUB: i32 = 1;
pub(crate) const A_FILTER_ASSIGNEE: i32 = 2;
pub(crate) const A_CLEAR_FILTER: i32 = 3;
pub(crate) const A_CARD_PULL: i32 = 4;

pub(crate) const COL_W: i32 = 300;
pub(crate) const COL_MAX_W: i32 = 380;
pub(crate) const COL_GAP: i32 = 12;
pub(crate) const COL_MIN_H: i32 = 240;

/// How long a card GitHub moved is put in its new column by hand when a board read still shows it in the old one.
pub(crate) const SETTLE_SECONDS: i64 = 120;

/// A card GitHub moved on a repository's board, every column it was carried from while it settles (`None` for the
/// "No <field>" column; a read lagging behind more than one quick move shows it in any of them) and the one it went
/// to.
#[derive(Clone, Debug)]
pub(crate) struct Settling {
    pub repo: String,
    pub id: String,
    pub from: Vec<Option<String>>,
    pub column: Option<String>,
    pub until: i64,
}

thread_local! {
    /// The board's cards are read through its view's filter, a GitHub search that lags behind a move by seconds: a
    /// read just after one shows the card where it was, and the server keeps that read for 45 seconds. The cards moved
    /// lately outlive their tab, so a project closed and opened again still shows them where they went (C
    /// `project_board_settling`).
    pub(crate) static SETTLING: RefCell<Vec<Settling>> = const { RefCell::new(Vec::new()) };
}

/// C `BoardTab`.
pub struct BoardTab {
    pub project: Project,
    pub(crate) host: TabHost<BoardTab>,
    pub base: i32,
    pub board: ProjectBoard,
    /// `board` holds an answer, the saved one or the server's.
    pub has_board: bool,
    /// The server answered since the tab was first opened.
    pub loaded: bool,
    /// The request's own failure; GitHub's refusal is `board.error`.
    pub error: Option<String>,
    /// The picked assignee (a login or `PROJECT_NO_ASSIGNEE`); `None` for everyone.
    pub assignee: Option<String>,
    /// The host's `pulls` read: which pull requests close each issue card.
    pub issues: Vec<IssueSummary>,
    pub pulls: Vec<PullSummary>,
    pub req: Slot,
    // Dragging a card: where the columns are, the one under the carried card, and the move the server is making.
    pub(crate) columns_top: i32,
    pub(crate) column_w: i32,
    pub(crate) column_step: i32,
    /// The column a carried card would land in, -1 for none; shared with the columns' painters.
    pub(crate) drop_column: Rc<Cell<i32>>,
    /// Why the last move failed.
    pub move_error: Option<String>,
    pub move_req: Slot,
    /// The card the last move carried and where it was, until a board read shows it as GitHub has it.
    pub(crate) moved_id: Option<String>,
    pub(crate) moved_from: usize,
    pub(crate) moved_at: usize,
    /// The column it was carried from; `None` for the "No <field>" column.
    pub(crate) moved_off: Option<String>,
    /// The column it was carried to; `None` for the "No <field>" column.
    pub(crate) moved_to: Option<String>,
}

impl BoardTab {
    /// The picked assignee, "" for everyone (the C's `str_empty(p->assignee)` reads).
    pub(crate) fn pick(&self) -> &str {
        self.assignee.as_deref().unwrap_or("")
    }
}
