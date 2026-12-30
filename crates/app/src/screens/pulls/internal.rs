//! Port of app/screen_pulls_internal.h: the pull request family's actions, tabs, timers and the state of its three
//! screens (the board `PullsScreen`, the pull request `PullScreen`, the issue `IssueScreen`), shared by its modules.
//!
//! Each C file is a module of `screens::pulls`; the functions the header declares live in the module of the C file that
//! defines them, `pub(crate)`. C `Request *` fields are `store::Slot`s, so dropping a screen cancels what it had pending;
//! `Json *` that may be NULL is `Option<Json>`, `char *` is `Option<String>`, arrays with counts are `Vec`s.

use crate::project::board::BoardTab;
use crate::project::db::ProjectDb;
use crate::project::deployments::ProjectDeployments;
use crate::project::files::ProjectFiles;
use crate::project::forge::ProjectForge;
use crate::project::memories::ProjectMemories;
use crate::project::run::{PreviewRetry, ProjectRun, RunAddress};
use crate::project::sftp::ProjectSftp;
use crate::project::ssh::ProjectSsh;
use super::list_search::PullSearch;
use crate::screens::files::PullFiles;
use crate::webview::WebView;
use crate::common::Poller;
use crate::review_approvals_card::{APPROVAL_ACTIONS, ApprovalForm};
use crate::store::Slot;
use crate::theme::{Color, FontId};
use briareus_core::board::{BoardAction, BoardFilter, IssueFolds, IssueSummary, PullSummary, RunLog, StackPosition, BoardLink};
use briareus_core::code_reviews::CodeReviewFindingEdit;
use briareus_core::issue_pages::IssuePages;
use briareus_core::json::Json;
use briareus_core::models::{Project, Session};
use briareus_core::review_outcome::ReviewOutcome;
use windows::Win32::Foundation::{HWND, RECT};

// MARK: - Board

pub(crate) const ACT_FILTER: i32 = 1000;
pub(crate) const ACT_TAB: i32 = 1001;
pub(crate) const ACT_CLEAR: i32 = 1002;
pub(crate) const ACT_OPEN_PULL: i32 = 1003;
pub(crate) const ACT_OPEN_ISSUE: i32 = 1004;
pub(crate) const ACT_PULL_ACTION: i32 = 1005;
pub(crate) const ACT_REFRESH: i32 = 1006;
pub(crate) const ACT_FILTER_AUTHOR: i32 = 1007;
pub(crate) const ACT_FILTER_REVIEWER: i32 = 1008;
pub(crate) const ACT_FILTER_ASSIGNEE: i32 = 1009;
pub(crate) const ACT_FILTER_LABEL: i32 = 1010;
pub(crate) const ACT_RUNS: i32 = 1011;
pub(crate) const ACT_MERGE_PULL: i32 = 1012;
pub(crate) const ACT_REVIEW_LOGIN: i32 = 1013;
pub(crate) const ACT_FILTER_STACK: i32 = 1014;
pub(crate) const ACT_FILTER_CHECKS: i32 = 1015;
pub(crate) const ACT_FOLD_ISSUE: i32 = 1016;
pub(crate) const ACT_MORE_ISSUES: i32 = 1017;
/// A pull request row's "…": its errands, Merge and runs in a menu; the arg is the row's index.
pub(crate) const ACT_PULL_MORE: i32 = 1018;
pub(crate) const ACT_FOCUS_SEARCH: i32 = 1019;
pub(crate) const ACT_CLEAR_SEARCH: i32 = 1020;
/// Opens the conversation that implements a pull request's feedback; the arg is the row's index.
pub(crate) const ACT_OPEN_FEEDBACK: i32 = 1021;

/// The SSH sessions tab's own actions, PROJECT_SSH_ACTIONS of them.
pub(crate) const ACT_SSH_BASE: i32 = 1100;
/// The SFTP sessions tab's, PROJECT_SFTP_ACTIONS of them.
pub(crate) const ACT_SFTP_BASE: i32 = 1120;
/// The Run tab's, PROJECT_RUN_ACTIONS of them.
pub(crate) const ACT_RUN_BASE: i32 = 1140;
/// The Database tab's, PROJECT_DB_ACTIONS of them.
pub(crate) const ACT_DB_BASE: i32 = 1160;
/// The Forge tab's, PROJECT_FORGE_ACTIONS of them.
pub(crate) const ACT_FORGE_BASE: i32 = 1180;
/// The Board tab's, BOARD_TAB_ACTIONS of them.
pub(crate) const ACT_BOARD_BASE: i32 = 1200;
/// The Files tab's, PROJECT_FILES_ACTIONS of them.
pub(crate) const ACT_REPO_FILES_BASE: i32 = 1220;
/// The Memories tab's own actions.
pub(crate) const ACT_MEMORIES_BASE: i32 = 1240;
pub(crate) const ACT_DEPLOYMENTS_BASE: i32 = 1260;

pub(crate) const TAB_PULLS: i32 = 0;
pub(crate) const TAB_ISSUES: i32 = 1;
pub(crate) const TAB_SSH: i32 = 2;
pub(crate) const TAB_SFTP: i32 = 3;
pub(crate) const TAB_RUN: i32 = 4;
pub(crate) const TAB_DB: i32 = 5;
pub(crate) const TAB_FORGE: i32 = 6;
pub(crate) const TAB_BOARD: i32 = 7;
pub(crate) const TAB_REVIEW: i32 = 8;
pub(crate) const TAB_FILES: i32 = 9;
pub(crate) const TAB_MEMORIES: i32 = 10;
pub(crate) const TAB_DEPLOYMENTS: i32 = 11;

pub(crate) const TIMER_POLL: usize = 1;
pub(crate) const TIMER_BOARD_RUN_LOG: usize = 3;
pub(crate) const TIMER_FILES_GOTO: usize = 4;
pub(crate) const TIMER_LIST_RETRY: usize = 5;
/// The Run tab's, on the board and on a pull request.
pub(crate) const TIMER_RUN_RETRY: usize = 6;

/// A row's errand buttons: `ACT_PULL_ACTION`'s arg is `index * ACTION_STRIDE + k`.
pub(crate) const ACTION_STRIDE: isize = 64;

/// A project's board (C `PullsScreen`): its pull requests and issues, and the project's other tabs.
#[derive(Default)]
pub(crate) struct PullsScreen {
    pub project: Project,
    pub review_quality: Option<briareus_core::review_quality::ReviewQuality>,
    pub req_review_quality: Slot,
    pub review_quality_error: Option<String>,
    /// The `pulls` answer; `Json::Null` until read.
    pub board: Json,
    pub pulls: Vec<PullSummary>,
    pub issues: Vec<IssueSummary>,
    /// Session-only, retained while this repository board lives.
    pub issue_folds: IssueFolds,
    /// The issues past the 100 a board lists, read a page at a time on Load more; a refresh drops them.
    pub issue_pages: IssuePages,
    pub req_issue_pages: Slot,
    /// The selected project tab, one of the TAB_* constants above.
    pub tab: i32,
    pub ssh: Option<ProjectSsh>,
    pub sftp: Option<ProjectSftp>,
    pub run: Option<ProjectRun>,
    pub db: Option<ProjectDb>,
    pub forge: Option<ProjectForge>,
    pub deployments: Option<ProjectDeployments>,
    pub board_tab: Option<BoardTab>,
    pub files: Option<ProjectFiles>,
    pub memories: Option<ProjectMemories>,
    pub shown: bool,
    /// The project's conversations, for "N runs" on each pull request.
    pub runs: Vec<Session>,
    pub req_runs: Slot,
    pub synced_at: i64,
    pub pull_filter: BoardFilter,
    pub issue_filter: BoardFilter,
    pub hide_later_stacked: bool,
    /// The Pull requests tab's search box.
    pub search: PullSearch,
    pub loaded: bool,
    pub has_opening: bool,
    pub opening: BoardFilter,
    pub error: Option<String>,
    pub req: Slot,
    pub poller: Poller,
    pub fresh_pending: bool,
    pub list_retry_armed: bool,
    pub list_retry_read: bool,
    /// The server's `actions`, for the buttons under each pull request.
    pub catalog: Json,
    pub req_actions: Slot,
    pub req_start: Slot,
    pub busy: bool,
    pub uncertain: bool,
    pub dialog_open: bool,
    pub starting_number: i32,
    pub starting_id: Option<String>,
    pub write_error: Option<String>,
    pub start_device: Option<String>,
    /// The pull request being merged: read for its head first, then merged.
    pub merging_number: i32,
    pub req_merge: Slot,
    /// The Status each linked issue has on its project board, by issue number, from that issue's own read (saved, and
    /// shared with the issue and pull request screens). `status_read` holds the ones read this visit; one at a time.
    pub issue_status: Json,
    pub status_read: Json,
    pub req_status: Slot,
}

pub(crate) const EDIT_ASSIGN_ME: i32 = 1;
pub(crate) const EDIT_ASSIGNEES: i32 = 2;
pub(crate) const EDIT_LOGIN: i32 = 3;

// MARK: - Pull request

pub(crate) const ACT_OPEN_URL: i32 = 1100;
pub(crate) const ACT_STACK_ITEM: i32 = 1101;
pub(crate) const ACT_STACK_TOGGLE: i32 = 1102;
pub(crate) const ACT_PR_TAB: i32 = 1103;
pub(crate) const ACT_MERGE: i32 = 1104;
pub(crate) const ACT_START_ACTION: i32 = 1105;
pub(crate) const ACT_OPEN_RUN: i32 = 1106;
pub(crate) const ACT_ISSUE_URL: i32 = 1107;
pub(crate) const ACT_RELOAD: i32 = 1108;
pub(crate) const ACT_CONV_URL: i32 = 1109;
pub(crate) const ACT_DELETE_RUN: i32 = 1110;
pub(crate) const ACT_DELETE_SERVED: i32 = 1111;
pub(crate) const ACT_WEB_RELOAD: i32 = 1112;
pub(crate) const ACT_WEB_BROWSER: i32 = 1113;
pub(crate) const ACT_WEB_BACK: i32 = 1114;
pub(crate) const ACT_WEB_FORWARD: i32 = 1115;
pub(crate) const ACT_RUN_PROFILE: i32 = 1116;
pub(crate) const ACT_RUN_RETRY: i32 = 1117;
pub(crate) const ACT_PR_PROJECT: i32 = 1118;
pub(crate) const ACT_REVIEW_ROW: i32 = 1119;
pub(crate) const ACT_REVIEW_FINDING: i32 = 1120;
pub(crate) const ACT_EDIT: i32 = 1121;
pub(crate) const ACT_EDIT_ASSIGNEES: i32 = 1122;
pub(crate) const ACT_EDIT_LABELS: i32 = 1123;
pub(crate) const ACT_UPDATE_BRANCH: i32 = 1124;
pub(crate) const ACT_REVIEW_SUMMARY: i32 = 1125;
pub(crate) const ACT_REVIEW_BACK: i32 = 1126;
pub(crate) const ACT_REVIEW_HANDLING: i32 = 1127;
pub(crate) const ACT_REVIEW_EDIT: i32 = 1128;
pub(crate) const ACT_REVIEW_VERDICT: i32 = 1129;
pub(crate) const ACT_REVIEW_EVIDENCE: i32 = 1130;
pub(crate) const ACT_REVIEW_SAVE: i32 = 1131;
pub(crate) const ACT_REVIEW_CANCEL: i32 = 1132;
pub(crate) const ACT_REVIEW_SECURITY: i32 = 1133;
/// The approvals card's actions, APPROVAL_ACTIONS of them.
pub(crate) const ACT_REVIEW_APPROVALS: i32 = 1134;
pub(crate) const ACT_REVIEW_APPROVALS_LAST: i32 = ACT_REVIEW_APPROVALS + APPROVAL_ACTIONS - 1;
pub(crate) const ACT_MORE_COMMITS: i32 = 1139;
pub(crate) const ACT_REVIEW_DECISION_EDIT: i32 = 1140;
pub(crate) const ACT_REVIEW_DECISION_VERDICT: i32 = 1141;
pub(crate) const ACT_REVIEW_DECISION_VERIFICATION: i32 = 1142;
pub(crate) const ACT_REVIEW_DECISION_SAVE: i32 = 1143;
pub(crate) const ACT_REVIEW_DECISION_CANCEL: i32 = 1144;
pub(crate) const ACT_CONV_VIDEO: i32 = 1146;
/// The Files changed tab's own actions, PULL_FILES_ACTIONS of them.
pub(crate) const ACT_FILES_BASE: i32 = 1200;

pub(crate) const TIMER_FILES_PAGE: usize = 2;
pub(crate) const TIMER_RUN_LOG: usize = 3;

pub(crate) const TAG_PULL: i32 = 1;
pub(crate) const TAG_ROWS: i32 = 2;
pub(crate) const TAG_ACTIONS: i32 = 3;
pub(crate) const TAG_SESSIONS: i32 = 4;
pub(crate) const TAG_START: i32 = 5;
pub(crate) const TAG_MERGE: i32 = 6;
pub(crate) const TAG_BODY: i32 = 7;
pub(crate) const TAG_CONV: i32 = 8;
pub(crate) const TAG_DELETE_RUN: i32 = 9;
pub(crate) const TAG_RUN: i32 = 10;
pub(crate) const TAG_PROFILES: i32 = 11;
pub(crate) const TAG_RUN_LOG: i32 = 12;
pub(crate) const TAG_ACCESS: i32 = 13;
pub(crate) const TAG_ISSUE: i32 = 14;
pub(crate) const TAG_EDIT: i32 = 15;
pub(crate) const TAG_UPDATE_BRANCH: i32 = 16;

// Keep existing IDs: retired Commits (4), Checks (5) and Findings (6) fall back to PR Body.
pub(crate) const PR_TAB_BODY: i32 = 0;
pub(crate) const PR_TAB_CONVERSATION: i32 = 1;
pub(crate) const PR_TAB_SESSIONS: i32 = 2;
pub(crate) const PR_TAB_FILES: i32 = 3;
pub(crate) const PR_TAB_RUN: i32 = 7;
pub(crate) const PR_TAB_CODE_REVIEWS: i32 = 8;

/// The Conversation tab's lists (C `CONV_FEEDS`, from core/pull_conversation.h's `PullConversationFeed`).
pub(crate) const CONV_COMMENTS: usize = 0;
pub(crate) const CONV_REVIEWS: usize = 1;
pub(crate) const CONV_REVIEW_COMMENTS: usize = 2;
pub(crate) const CONV_FEEDS: usize = 3;

/// One of the Conversation tab's lists, read page by page: its operation and the answer's field (C `screen_pulls_conv_feeds`).
pub(crate) struct ConvFeedKind {
    pub op: &'static str,
    pub field: &'static str,
}

/// `incoming` fills up and replaces `items` once the last page is in.
pub(crate) const CONV_FEED_KINDS: [ConvFeedKind; CONV_FEEDS] = [
    ConvFeedKind { op: "pull_comments", field: "comments" },
    ConvFeedKind { op: "pull_reviews", field: "reviews" },
    ConvFeedKind { op: "pull_review_comments", field: "reviewComments" },
];

pub(crate) const LINKED_ISSUES_MAX: usize = 10;

#[derive(Default)]
pub(crate) struct ConvFeed {
    pub items: Option<Json>,
    pub incoming: Option<Json>,
    pub read: bool,
    pub error: Option<String>,
    pub req: Slot,
}

/// The Code reviews tab (C `PullReviews`).
#[derive(Default)]
pub(crate) struct PullReviews {
    pub items: Option<Json>,
    pub req: Slot,
    /// The connection the reviews were read with (C `ApiClient *client`): a reply from another is dropped.
    pub client: Option<std::sync::Arc<briareus_core::api::ApiClient>>,
    pub scope: Option<String>,
    pub error: Option<String>,
    pub read: bool,
    pub visible: bool,
    pub next_poll: i64,
    pub retry_at: i64,
    /// `None` uses the system clock; deadlines share this clock.
    pub clock: Option<fn() -> i64>,
    /// The selected table row; while `open`, the review whose findings fill the tab, and the finding selected in it.
    /// `list_scroll` is the table's page offset when the review opened, and `summary_id` the review whose summary is unfolded.
    pub review_id: i64,
    pub finding_id: i64,
    pub summary_id: i64,
    pub list_scroll: i32,
    pub open: bool,
    pub reveal_row: bool,
    pub reset_inspector: bool,
    /// One write at a time: Mark handled or Reopen on `saving_review`, the verdict in `editing`, the editor open on a
    /// finding of the open review, or the approvals card's own. A handling save's error shows on the tab, a verdict
    /// save's in the editor, an approval's on its card.
    pub req_write: Slot,
    pub saving_review: i64,
    pub editing: Option<CodeReviewFindingEdit>,
    pub save_error: Option<String>,
    pub edit_error: Option<String>,
    /// The editor's reason box, a child of the pane over `reason_rc` (content coordinates) while `reason_laid`; its text
    /// is the reason of finding `reason_for`, and `focus_reason` focuses it once shown.
    pub reason: Option<HWND>,
    pub reason_rc: RECT,
    pub reason_laid: bool,
    pub focus_reason: bool,
    pub reason_for: i64,
    pub reason_selection: Option<(i64, u32, u32)>,
    /// What the reviews amount to, as the last read or verdict save answered it (review_outcome_state); `outcome` is
    /// `None` while the server has sent none.
    pub outcome_state: Option<Json>,
    pub outcome: Option<ReviewOutcome>,
    /// The approvals card under the outcome, initialised with the reviews (pull_review_writes::review_approvals_init).
    pub approvals: ApprovalForm,
    pub approval_requirement: Option<briareus_core::review_outcome::ReviewApprovals>,
    pub req_approvals: Slot,
    pub approvals_error: Option<String>,
    pub decisions: Option<Vec<briareus_core::code_reviews::CodeReviewDecision>>,
    pub req_decisions: Slot,
    pub decisions_error: Option<String>,
    /// The decision being edited and the selected verdict and verification.
    pub decision_edit: Option<(i64, Option<usize>, usize)>,
    /// "What the pass examined" unfolded in the pull request's security block.
    pub security_open: bool,
    /// The opened review whose own security pass is unfolded.
    pub security_id: i64,
}

/// A pull request (C `PullScreen`).
#[derive(Default)]
pub(crate) struct PullScreen {
    pub project: Project,
    pub number: i32,
    /// The overview under the title, as GitHub's stack popover.
    pub stack: Option<StackPosition>,
    pub stack_open: bool,
    pub summary: Option<PullSummary>,
    /// The `pull` answer; `Json::Null` until read.
    pub pr: Json,
    pub checks: Option<briareus_core::pull_details::PullChecks>,
    pub req_checks: Slot,
    pub checks_error: Option<String>,
    pub commits: Option<briareus_core::pull_details::PullCommitsPage>,
    pub req_commits: Slot,
    pub commits_error: Option<String>,
    pub row: Option<PullSummary>,
    pub row_read: bool,
    /// The server's `actions`.
    pub catalog: Json,
    pub runs: Vec<Session>,
    /// The conversation being deleted from the Sessions tab, and why the last one failed.
    pub deleting_run: Option<String>,
    pub run_error: Option<String>,
    pub reviews: PullReviews,
    /// The Files changed tab.
    pub files: Option<PullFiles>,
    /// The Conversation tab.
    pub conv: [ConvFeed; CONV_FEEDS],
    pub error: Option<String>,
    pub write_error: Option<String>,
    pub merge_error: Option<String>,
    pub busy: bool,
    pub uncertain: bool,
    pub merging: bool,
    /// An edit of its title, description, labels or assignees, and an update of its branch from its base: `branch_note`
    /// says GitHub took the update, which it makes on its own a moment later.
    pub editing: bool,
    pub updating_branch: bool,
    pub edit_error: Option<String>,
    pub branch_note: Option<String>,
    pub req_edit: Slot,
    pub req_update_branch: Slot,
    /// The Sessions list was read once.
    pub runs_read: bool,
    /// The Run tab: opening it serves the pull request (▶ Run) and shows it in an embedded browser laid over the tab's
    /// area (`web_rc`, in document coordinates). `run_session` is the session serving it, `run_profile` the run profile
    /// it serves, `run_want` the one picked in the tab, `run_asked` the one the request in flight asked for.
    pub run_url: Option<String>,
    pub run_session: Option<String>,
    pub run_profile: Option<String>,
    pub run_want: Option<String>,
    pub run_asked: Option<String>,
    pub serve_error: Option<String>,
    pub run_busy: bool,
    /// Waits for the Sessions list, in case a Run already serves this pull request.
    pub run_pending: bool,
    /// The project's run profiles, the default first.
    pub profiles: Vec<String>,
    pub profiles_read: bool,
    pub req_run: Slot,
    pub qa_videos: Vec<String>,
    pub req_profiles: Slot,
    /// The log of the Run under way, from its session's transcript: `log_session` is the session followed (found in the
    /// Sessions list while `serve_pull` prepares it).
    pub log_session: Option<String>,
    pub log: RunLog,
    pub req_log: Slot,
    pub web: Option<WebView>,
    pub web_rc: RECT,
    /// The served page while it does not answer.
    pub retry: PreviewRetry,
    pub web_parent: windows::Win32::Foundation::HWND,
    pub shown: bool,
    pub address: RunAddress,
    /// The Cloudflare Access service token the browser sends to preview hosts, read once before it first opens; without
    /// one (an older server, or none configured) the page asks for a sign-in instead.
    pub access_id: Option<String>,
    pub access_secret: Option<String>,
    pub access_suffix: Option<String>,
    pub access_read: bool,
    pub req_access: Slot,
    pub tab: i32,
    pub saved_tab: i32,
    pub detached_tabs: std::collections::HashMap<i32, crate::pane::WeakPane>,
    pub open_run_on_show: bool,
    pub view_tab: Option<i32>,
    pub tab_scroll: std::collections::HashMap<i32, crate::pane::PaneScroll>,
    pub(super) tab_buttons: std::collections::HashMap<usize, super::pull_tabs_window::TabButtons>,
    /// The description, from `pull_files` when `pull` leaves it out.
    pub body: Option<String>,
    pub body_author: Option<String>,
    pub body_read: bool,
    /// The projects of the issues it closes, as GitHub's sidebar shows them: one `issue` read per linked issue in this
    /// repository, once per visit and on refresh, kept as [{number, projects, projectsError}] in the sidebar's order.
    /// The round keeps the issue numbers it reads, so a list that changes partway starts it again.
    pub issue_projects: Option<Json>,
    pub issue_incoming: Option<Json>,
    pub issues_read: bool,
    pub req_issue: Slot,
    pub issue_round: Vec<i32>,
    pub start_device: Option<String>,
    pub actions: Vec<BoardAction>,
    pub req_pull: Slot,
    pub req_rows: Slot,
    pub req_actions: Slot,
    pub req_sessions: Slot,
    pub req_start: Slot,
    pub req_merge: Slot,
    pub req_body: Slot,
    pub req_delete_run: Slot,
    pub poller: Poller,
    pub dialog_open: bool,
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct CountsData {
    pub passed: i32,
    pub failed: i32,
    pub pending: i32,
}

/// A column of the pull request screen: the whole width, or one of two side by side when the pane is wide.
/// `ix`/`iw` are its inside, inset by a box's padding.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Col {
    pub x: i32,
    pub w: i32,
    pub ix: i32,
    pub iw: i32,
}

/// Text that wraps a word at a time and mixes fonts, colours and branch chips: the title with its muted number, and the
/// line under it.
#[derive(Clone, Debug)]
pub(crate) struct FlowRun {
    pub text: String,
    pub font: FontId,
    pub color: Color,
    pub chip: bool,
    pub x: i32,
    pub y: i32,
    pub w: i32,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct FlowData {
    pub runs: Vec<FlowRun>,
    pub line_h: i32,
}

/// `.timeline-comment-header`: a tinted strip with `author commented · updated …`, a review's verdict glyph first.
#[derive(Clone, Debug, Default)]
pub(crate) struct CommentHeadData {
    pub author: String,
    pub when: String,
    /// `None` draws no glyph.
    pub glyph: Option<char>,
    pub glyph_color: Color,
}

// MARK: - Issue

pub(crate) const ACT_ISSUE_OPEN: i32 = 1200;
pub(crate) const ACT_ISSUE_PARENT: i32 = 1201;
pub(crate) const ACT_ISSUE_PULL: i32 = 1202;
pub(crate) const ACT_ISSUE_START: i32 = 1203;
pub(crate) const ACT_ISSUE_CHECKED: i32 = 1204;
pub(crate) const ACT_ISSUE_SUB: i32 = 1205;
pub(crate) const ACT_ISSUE_RUN: i32 = 1206;
pub(crate) const ACT_ISSUE_COPY: i32 = 1207;
pub(crate) const ACT_ISSUE_REFRESH: i32 = 1208;
pub(crate) const ACT_ISSUE_CLOSE: i32 = 1209;
pub(crate) const ACT_ISSUE_SUB_LINK: i32 = 1210;
pub(crate) const ACT_ISSUE_EVENT: i32 = 1211;
pub(crate) const ACT_ISSUE_PROJECT: i32 = 1212;
pub(crate) const ACT_ISSUE_MORE: i32 = 1213;
pub(crate) const ACT_ISSUE_EDIT: i32 = 1214;
pub(crate) const ACT_ISSUE_ASSIGNEES: i32 = 1215;
pub(crate) const ACT_ISSUE_LABELS: i32 = 1216;

/// The issue as GitHub has it (`issue`): its body, type, projects, every sub-issue and linked pull request, and its
/// timeline a page at a time. The board is still read beside it, on a timer, for the rows of the open sub-issues and
/// pull requests, which carry their checks and reviews. On a server without the issue's own read, the board's row is
/// all the screen has (C `IssueScreen`).
#[derive(Default)]
pub(crate) struct IssueScreen {
    pub project: Project,
    pub issue: IssueSummary,
    pub board_issues: Vec<IssueSummary>,
    pub board_pulls: Vec<PullSummary>,
    /// gone: the board was read and this issue is not on it.
    pub board_read: bool,
    pub gone: bool,
    pub fresh_pending: bool,
    pub list_retry_armed: bool,
    pub list_retry_read: bool,
    pub load_error: Option<String>,
    pub detail_error: Option<String>,
    /// The issue in full; `None` until read.
    pub detail: Option<Json>,
    /// Every sub-issue it lists, closed ones and other repositories' included.
    pub subs: Vec<BoardLink>,
    /// The timeline pages read so far, oldest first.
    pub events: Option<Json>,
    /// The timeline's next page; 0 once it is all read.
    pub next_page: i32,
    pub timeline_read: bool,
    pub timeline_error: Option<String>,
    /// The issue's updatedAt the timeline was read at, and is being read at.
    pub timeline_seen: Option<String>,
    pub timeline_want: Option<String>,
    /// The conversations started on this issue or on a pull request closing it.
    pub runs: Vec<Session>,
    pub busy: bool,
    pub uncertain: bool,
    /// edit_error is its own, so an edit leaves an uncertain start's notice up.
    pub write_error: Option<String>,
    pub edit_error: Option<String>,
    /// closed: this screen closed it; the board no longer lists it.
    pub closing: bool,
    pub closed: bool,
    /// completed or not_planned, as the server answered.
    pub closed_reason: Option<String>,
    /// Its title, description, labels or assignees are being saved.
    pub editing: bool,
    pub req: Slot,
    pub req_board: Slot,
    pub req_runs: Slot,
    pub req_close: Slot,
    pub req_detail: Slot,
    pub req_timeline: Slot,
    pub req_edit: Slot,
    pub poller: Poller,
}

/// The timeline: comments in boxes as GitHub draws them, and every other event a line beside a round badge.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct EventBadge {
    pub glyph: char,
    pub color: Color,
}
