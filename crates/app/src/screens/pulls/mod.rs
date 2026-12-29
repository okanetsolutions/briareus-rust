//! Port of app/screen_pulls*.c: a project's board (its pull requests and issues, and the project's other tabs), a pull
//! request with its Conversation, Sessions, Files changed, Run and Code reviews tabs, and an issue with its timeline.
//! One module per C file; app/screen_pulls_internal.h is [`internal`].

pub(crate) mod internal;

// The board (screen_pulls.c, screen_pulls_actions.c, screen_pulls_list_*.c).
pub(crate) mod actions;
pub(crate) mod list;
pub(crate) mod list_header;
pub(crate) mod list_issues;
pub(crate) mod list_loading;
mod list_review_quality;
pub(crate) mod list_search;
pub(crate) mod list_view;

// The issue (screen_pulls_issue*.c).
pub(crate) mod issue;
pub(crate) mod issue_activity;
pub(crate) mod issue_body;
pub(crate) mod issue_loading;
pub(crate) mod issue_sidebar;

// The pull request (screen_pulls_pull*.c).
pub(crate) mod pull;
pub(crate) mod pull_actions;
pub(crate) mod pull_badges;
pub(crate) mod pull_conversation;
mod pull_details;
pub(crate) mod pull_header;
pub(crate) mod pull_issue_projects;
pub(crate) mod pull_loading;
pub(crate) mod pull_preview;
pub(crate) mod pull_sidebar;
pub(crate) mod pull_writes;
mod pull_tabs_window;

// Its Code reviews tab (screen_pulls_pull_review*.c).
pub(crate) mod pull_review_details;
mod pull_review_decisions;
pub(crate) mod pull_review_editor;
pub(crate) mod pull_review_outcome;
pub(crate) mod pull_review_page;
pub(crate) mod pull_review_security;
pub(crate) mod pull_review_usage;
pub(crate) mod pull_review_writes;
pub(crate) mod pull_reviews;
pub(crate) mod pull_reviews_history;
pub(crate) mod pull_reviews_layout;
pub(crate) mod pull_reviews_table;

use super::ScreenKind;

pub const KIND: ScreenKind = ScreenKind::Pulls;

/// C `pulls_screen_new`: a project's board.
pub use list::new;
/// C `issue_detail_screen_new`.
pub use issue::issue_detail_new;
/// C `pull_detail_screen_new` and `pull_code_reviews_screen_new`.
pub use pull::{pull_code_reviews_new, pull_detail_new};
