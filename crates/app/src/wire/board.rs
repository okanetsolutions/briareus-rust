//! TODO(wire): core::board. The board types common.rs and dialogs.rs draw (PullSummary, IssueSummary, BoardLink,
//! PullLabel, StackPosition, ReviewStatus, BoardAction), from core/board.h, with the few predicates they use.
//!
//! The fields are the C structs' in Rust shape: a C `has_x` + `x` pair is `Option<x>` for times, `char *` that may be
//! NULL is `Option<String>`, arrays with counts are `Vec`s. Parsing stays with the real module.

use briareus_core::json::Json;

/// Logins and label names are compared folded: GitHub hands the same person back in either case.
fn fold_eq(a: Option<&str>, b: Option<&str>) -> bool {
    a.unwrap_or("").to_lowercase() == b.unwrap_or("").to_lowercase()
}

// MARK: - Labels and links

/// A GitHub label (C `PullLabel`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PullLabel {
    pub name: String,
    /// GitHub's hex colour without `#`, when it sent one.
    pub color: Option<String>,
}

impl PullLabel {
    pub fn new(name: &str, color: Option<&str>) -> PullLabel {
        PullLabel { name: name.to_string(), color: color.map(str::to_string) }
    }
    /// GitHub's own colour as red, green and blue; `None` when it sent none that can be read (C `pull_label_rgb`).
    pub fn rgb(&self) -> Option<(u8, u8, u8)> {
        let color = self.color.as_deref()?;
        if color.len() != 6 || !color.bytes().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        let v = u32::from_str_radix(color, 16).ok()?;
        Some(((v >> 16) as u8, (v >> 8) as u8, v as u8))
    }
}

/// An issue or pull request another row points at (C `BoardLink`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BoardLink {
    pub number: i32,
    pub title: String,
    pub url: Option<String>,
    pub repo: Option<String>,
    pub state: Option<String>,
    pub state_reason: Option<String>,
    pub draft: bool,
    pub labels: Vec<PullLabel>,
}

impl BoardLink {
    /// C `board_link_is_foreign`: it names a repository other than `repo`.
    pub fn is_foreign(&self, repo: &str) -> bool {
        self.repo.as_deref().is_some_and(|r| !fold_eq(Some(r), Some(repo)))
    }
    /// "#4" would read as this repository's #4, so one from elsewhere names its own (C `board_link_reference`).
    pub fn reference(&self, repo: &str) -> String {
        if self.is_foreign(repo) {
            format!("{}#{}", self.repo.as_deref().unwrap_or(""), self.number)
        } else {
            format!("#{}", self.number)
        }
    }
    /// C `board_link_not_planned`: closed as not planned.
    pub fn not_planned(&self) -> bool {
        self.state.as_deref() == Some("closed") && self.state_reason.as_deref() == Some("not_planned")
    }
}

// MARK: - Pull requests

/// A reviewer and the state of their review (C `Reviewer`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Reviewer {
    pub user: String,
    pub state: String,
}

/// A row of what `pulls` answers (C `PullSummary`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PullSummary {
    pub number: i32,
    pub title: String,
    pub url: Option<String>,
    pub branch: String,
    pub base_branch: String,
    pub author: Option<String>,
    pub draft: bool,
    pub assignees: Vec<String>,
    pub reviewers: Vec<Reviewer>,
    pub labels: Vec<PullLabel>,
    pub issues: Vec<BoardLink>,
    /// mergeable, conflicting, or unknown while GitHub is still computing the merge.
    pub mergeable: String,
    /// success, failure, error, pending or expected; `None` without checks.
    pub checks: Option<String>,
    pub review_decision: Option<String>,
    /// The errand this pull request's state and labels ask for.
    pub recommended: Option<String>,
    /// Unix seconds (C `has_updated` + `updated_at`).
    pub updated_at: Option<i64>,
    /// The row as the server sent it, which is what is saved and what names its stack.
    pub raw: Json,
}

fn carries(labels: &[PullLabel], label: &str) -> bool {
    labels.iter().any(|l| fold_eq(Some(&l.name), Some(label)))
}

impl PullSummary {
    /// C `pull_conflicting`.
    pub fn conflicting(&self) -> bool {
        self.mergeable == "conflicting"
    }
    /// The label is set by whoever saw the conflict first and may be ahead of GitHub's own answer.
    pub fn has_conflicts(&self) -> bool {
        self.conflicting() || carries(&self.labels, "has-conflicts")
    }
    /// Red only: a run still going has nothing to fix yet.
    pub fn checks_failed(&self) -> bool {
        matches!(self.checks.as_deref(), Some("failure" | "error"))
    }
    pub fn awaits_feedback(&self) -> bool {
        carries(&self.labels, "feedback-given")
    }
}

// MARK: - Issues

/// A row of the issue list (C `IssueSummary`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IssueSummary {
    pub number: i32,
    pub title: String,
    pub url: Option<String>,
    pub author: Option<String>,
    pub milestone: Option<String>,
    pub assignees: Vec<String>,
    pub labels: Vec<PullLabel>,
    pub comments: i32,
    pub created_at: Option<i64>,
    pub updated_at: Option<i64>,
    /// The epic it is a sub-issue of (C `has_parent` + `parent`).
    pub parent: Option<BoardLink>,
    /// Sub-issues GitHub tracks under an epic, closed ones included; zero on an ordinary issue.
    pub sub_issues: i32,
    pub sub_issues_done: i32,
    /// The open pull requests that say they close this issue.
    pub pulls: Vec<BoardLink>,
}

impl IssueSummary {
    /// C `issue_is_epic`.
    pub fn is_epic(&self) -> bool {
        self.sub_issues > 0
    }
}

// MARK: - Errands

/// What an errand asks for before it starts (C `ActionInput`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ActionInput {
    pub label: Option<String>,
    pub placeholder: Option<String>,
    pub required: bool,
}

/// An errand the board runs on a pull request: a paid session started with a prompt the server owns (C `BoardAction`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BoardAction {
    pub id: String,
    pub label: String,
    pub hint: String,
    pub has_input: bool,
    pub input: ActionInput,
    /// The CLI the errand runs on, when the server names it.
    pub binary: Option<String>,
    /// The server's `actions` catalog lists it.
    pub advertised: bool,
}

// MARK: - Reviews

/// The overall verdict a pull request carries (C `ReviewStatus`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ReviewStatus {
    #[default]
    None,
    Approved,
    ChangesRequested,
    Feedback,
    Requested,
}

impl ReviewStatus {
    /// Read from GitHub's review decision and the reviewers' own states (C `review_status` over their states).
    pub fn of_states<'a>(decision: Option<&str>, states: impl IntoIterator<Item = &'a str>) -> ReviewStatus {
        let (mut changes, mut approved, mut commented, mut requested) = (false, false, false, false);
        for state in states {
            match state.to_lowercase().as_str() {
                "changes_requested" => changes = true,
                "approved" => approved = true,
                "commented" => commented = true,
                "requested" => requested = true,
                _ => {}
            }
        }
        let d = decision.unwrap_or("").to_lowercase();
        if d == "approved" {
            ReviewStatus::Approved
        } else if d == "changes_requested" || changes {
            ReviewStatus::ChangesRequested
        } else if approved {
            ReviewStatus::Approved
        } else if commented {
            ReviewStatus::Feedback
        } else if d == "review_required" || requested {
            ReviewStatus::Requested
        } else {
            ReviewStatus::None
        }
    }
    /// C `review_status_of_reviewers`.
    pub fn of_reviewers(decision: Option<&str>, reviewers: &[Reviewer]) -> ReviewStatus {
        Self::of_states(decision, reviewers.iter().map(|r| r.state.as_str()))
    }
    /// C `review_status_text`: "" for none.
    pub fn text(self) -> &'static str {
        match self {
            ReviewStatus::Approved => "Approved",
            ReviewStatus::ChangesRequested => "Changes requested",
            ReviewStatus::Feedback => "Feedback given",
            ReviewStatus::Requested => "Review requested",
            ReviewStatus::None => "",
        }
    }
}

// MARK: - Stacks

/// A pull request of a stack (C `StackItem`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StackItem {
    pub number: i32,
    pub title: Option<String>,
    pub branch: Option<String>,
    pub depth: i32,
    pub draft: bool,
}

/// Where a pull request sits in a stack of branches built on each other, 1 being the bottom (C `StackPosition`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StackPosition {
    pub position: i32,
    pub total: i32,
    pub partial: bool,
    /// The branch the bottom merges into, once the board's rows fill it in.
    pub base: Option<String>,
    pub chain: Vec<StackItem>,
}

impl StackPosition {
    /// "2/3" or "2/3+"; `number` 0 asks for the stack's own position (C `stack_position_label`).
    pub fn label(&self, number: i32) -> String {
        let depth = self
            .chain
            .iter()
            .find(|item| number != 0 && item.number == number)
            .map_or(self.position, |item| item.depth);
        format!("{depth}/{}{}", self.total, if self.partial { "+" } else { "" })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn label_rgb_reads_six_hex_digits_only() {
        assert_eq!(PullLabel::new("bug", Some("d73a4a")).rgb(), Some((0xd7, 0x3a, 0x4a)));
        assert_eq!(PullLabel::new("x", Some("00FF7f")).rgb(), Some((0, 0xff, 0x7f)));
        for bad in [None, Some("#d73a4a"), Some("fff"), Some("zzzzzz")] {
            assert_eq!(PullLabel::new("n", bad).rgb(), None);
        }
    }

    #[test]
    fn links_name_a_foreign_repository() {
        let mut link = BoardLink { number: 3, ..Default::default() };
        assert_eq!(link.reference("o/r"), "#3");
        link.repo = Some("O/R".into());
        assert_eq!(link.reference("o/r"), "#3");
        link.repo = Some("other/repo".into());
        assert_eq!(link.reference("o/r"), "other/repo#3");
        link.state = Some("closed".into());
        link.state_reason = Some("not_planned".into());
        assert!(link.not_planned());
    }

    #[test]
    fn review_status_prefers_the_decision() {
        let r = |s: &str| Reviewer { user: "a".into(), state: s.into() };
        assert_eq!(ReviewStatus::of_reviewers(Some("APPROVED"), &[r("CHANGES_REQUESTED")]), ReviewStatus::Approved);
        assert_eq!(ReviewStatus::of_reviewers(None, &[r("APPROVED"), r("CHANGES_REQUESTED")]), ReviewStatus::ChangesRequested);
        assert_eq!(ReviewStatus::of_reviewers(None, &[r("COMMENTED")]), ReviewStatus::Feedback);
        assert_eq!(ReviewStatus::of_reviewers(Some("REVIEW_REQUIRED"), &[]), ReviewStatus::Requested);
        assert_eq!(ReviewStatus::of_reviewers(None, &[]), ReviewStatus::None);
    }

    #[test]
    fn stack_labels() {
        let s = StackPosition {
            position: 2,
            total: 3,
            partial: true,
            chain: vec![StackItem { number: 9, depth: 1, ..Default::default() }],
            ..Default::default()
        };
        assert_eq!(s.label(0), "2/3+");
        assert_eq!(s.label(9), "1/3+");
    }
}
