//! Port of core/board.c. The project board: what `pulls` answers, read into the rows the dashboard draws, with the
//! board's filters, errands, label and assignee edits, issue nesting, ▶ Run sessions and the Projects board.
//!
//! The C's `*_free` and `*_copy` functions have no counterpart: the types own their strings and derive `Clone`.
//! C's `has_x` + `x` pairs are `Option`s, and parse functions that filled an out-parameter return `Option<T>`.

use crate::json::Json;
use crate::models::{Session, board_date_parse};
use crate::strutil::{fold, trim};
use std::sync::LazyLock;

/// Logins and label names are compared folded: GitHub hands the same person back in either case.
fn fold_eq(a: Option<&str>, b: Option<&str>) -> bool {
    a.unwrap_or("").eq_ignore_ascii_case(b.unwrap_or(""))
}

// MARK: - Labels and links

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PullLabel {
    pub name: String,
    pub color: Option<String>,
}

/// A label from `{ name, color }` or a bare name; `None` without a name.
pub fn pull_label_parse(value: &Json) -> Option<PullLabel> {
    let name = value.get("name").str().or_else(|| value.str());
    let name = name.filter(|n| !n.is_empty())?;
    Some(PullLabel { name: name.to_string(), color: value.get("color").dup_str() })
}

/// GitHub's own colour as red, green and blue in 0...255; `None` when it sent none that can be read.
pub fn pull_label_rgb(label: &PullLabel) -> Option<[i32; 3]> {
    let color = label.color.as_deref()?;
    if color.len() != 6 {
        return None;
    }
    let v = color.bytes().try_fold(0u32, |v, c| (c as char).to_digit(16).map(|d| v * 16 + d))?;
    Some([((v >> 16) & 0xFF) as i32, ((v >> 8) & 0xFF) as i32, (v & 0xFF) as i32])
}

fn labels_parse(array: &Json) -> Vec<PullLabel> {
    array.items().iter().filter_map(pull_label_parse).collect()
}

/// An issue or pull request another row points at.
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

pub fn board_link_parse(value: &Json) -> Option<BoardLink> {
    let number = value.get("number").num()? as i32;
    Some(BoardLink {
        number,
        title: value.get("title").dup_str().unwrap_or_else(|| format!("#{number}")),
        url: value.get("url").dup_str(),
        repo: value.get("repo").dup_str(),
        draft: value.get("draft").bool_is(true),
        state: value.get("state").dup_str(),
        state_reason: value.get("stateReason").dup_str(),
        labels: labels_parse(value.get("labels")),
    })
}

fn links_parse(array: &Json) -> Vec<BoardLink> {
    array.items().iter().filter_map(board_link_parse).collect()
}

/// A link names a repository other than `repo` (compared without case); one that names none is this one's.
pub fn board_link_is_foreign(link: &BoardLink, repo: &str) -> bool {
    link.repo.as_deref().is_some_and(|r| !fold_eq(Some(r), Some(repo)))
}

/// "#4" would read as this repository's #4, so one from elsewhere names its own.
pub fn board_link_reference(link: &BoardLink, repo: &str) -> String {
    if board_link_is_foreign(link, repo) {
        format!("{}#{}", link.repo.as_deref().unwrap_or(""), link.number)
    } else {
        format!("#{}", link.number)
    }
}

pub fn board_link_not_planned(link: &BoardLink) -> bool {
    link.state.as_deref() == Some("closed") && link.state_reason.as_deref() == Some("not_planned")
}

// MARK: - Pull requests

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Reviewer {
    pub user: String,
    pub state: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PullSummary {
    pub number: i32,
    pub title: String,
    pub url: Option<String>,
    /// Never absent: "" when the server sent none.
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
    pub updated_at: Option<i64>,
    /// The row as the server sent it, which is what is saved and what names its stack.
    pub raw: Json,
}

pub fn pull_summary_parse(value: &Json) -> Option<PullSummary> {
    let number = value.get("number").num().filter(|&n| n >= 1.0)? as i32;
    let reviewers = value
        .get("reviewers")
        .items()
        .iter()
        .filter_map(|r| {
            let user = r.get("user").str()?;
            Some(Reviewer { user: user.to_string(), state: r.get("state").str_or("").to_string() })
        })
        .collect();
    Some(PullSummary {
        number,
        raw: value.clone(),
        title: value.get("title").dup_str().unwrap_or_else(|| format!("Pull request #{number}")),
        url: value.get("url").dup_str(),
        branch: value.get("branch").str_or("").to_string(),
        base_branch: value.get("baseBranch").str_or("").to_string(),
        draft: value.get("draft").bool_is(true),
        author: value.get("author").dup_str(),
        assignees: value.get("assignees").dup_strings(),
        reviewers,
        labels: labels_parse(value.get("labels")),
        issues: links_parse(value.get("issues")),
        mergeable: value.get("mergeable").str_or("unknown").to_string(),
        checks: value.get("checks").dup_str(),
        review_decision: value.get("reviewDecision").dup_str(),
        recommended: value.get("recommended").dup_str(),
        updated_at: value.get("updatedAt").str().and_then(board_date_parse),
    })
}

fn carries(labels: &[PullLabel], label: &str) -> bool {
    labels.iter().any(|l| fold_eq(Some(&l.name), Some(label)))
}

pub fn pull_conflicting(pull: &PullSummary) -> bool {
    pull.mergeable == "conflicting"
}
/// The label is set by whoever saw the conflict first and may be ahead of GitHub's own answer.
pub fn pull_has_conflicts(pull: &PullSummary) -> bool {
    pull_conflicting(pull) || carries(&pull.labels, "has-conflicts")
}
/// Red only: a run still going has nothing to fix yet.
pub fn pull_checks_failed(pull: &PullSummary) -> bool {
    matches!(pull.checks.as_deref(), Some("failure" | "error"))
}
pub fn pull_awaits_feedback(pull: &PullSummary) -> bool {
    carries(&pull.labels, "feedback-given")
}
/// Every valid row of a `pulls` array.
pub fn pull_summaries_parse(array: &Json) -> Vec<PullSummary> {
    array.items().iter().filter_map(pull_summary_parse).collect()
}

// MARK: - Issues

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
    pub parent: Option<BoardLink>,
    /// Sub-issues GitHub tracks under an epic, closed ones included; zero on an ordinary issue.
    pub sub_issues: i32,
    pub sub_issues_done: i32,
    /// The open pull requests that say they close this issue.
    pub pulls: Vec<BoardLink>,
}

pub fn issue_summary_parse(value: &Json) -> Option<IssueSummary> {
    let number = value.get("number").num().filter(|&n| n >= 1.0)? as i32;
    Some(IssueSummary {
        number,
        title: value.get("title").dup_str().unwrap_or_else(|| format!("Issue #{number}")),
        url: value.get("url").dup_str(),
        author: value.get("author").dup_str(),
        assignees: value.get("assignees").dup_strings(),
        labels: labels_parse(value.get("labels")),
        comments: value.get("comments").int_or(0),
        milestone: value.get("milestone").dup_str(),
        created_at: value.get("createdAt").str().and_then(board_date_parse),
        updated_at: value.get("updatedAt").str().and_then(board_date_parse),
        parent: board_link_parse(value.get("parent")),
        sub_issues: value.get("subIssues").get("total").int_or(0),
        sub_issues_done: value.get("subIssues").get("completed").int_or(0),
        pulls: links_parse(value.get("pulls")),
    })
}

pub fn issue_is_epic(issue: &IssueSummary) -> bool {
    issue.sub_issues > 0
}

pub fn issue_summaries_parse(array: &Json) -> Vec<IssueSummary> {
    array.items().iter().filter_map(issue_summary_parse).collect()
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct IssueRow {
    pub index: usize,
    pub depth: i32,
    pub children: usize,
}

/// Board-lifetime issue numbers, scoped by the board's repository.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IssueFolds {
    pub numbers: Vec<i32>,
}

pub fn issue_folds_contains(folds: &IssueFolds, number: i32) -> bool {
    folds.numbers.contains(&number)
}

pub fn issue_folds_toggle(folds: &mut IssueFolds, number: i32) {
    match folds.numbers.iter().position(|&n| n == number) {
        Some(i) => {
            folds.numbers.remove(i);
        }
        None => folds.numbers.push(number),
    }
}

/// Compacts nested rows in place, returning their visible count; preserves pre-fold child counts.
pub fn issues_folded(rows: &mut Vec<IssueRow>, issues: &[IssueSummary], folds: &IssueFolds) -> usize {
    let mut hiding: i32 = -1;
    rows.retain(|row| {
        if hiding >= 0 && row.depth > hiding {
            return false;
        }
        hiding = if row.children > 0 && issue_folds_contains(folds, issues[row.index].number) { row.depth } else { -1 };
        true
    });
    rows.len()
}

struct Nest<'a> {
    issues: &'a [IssueSummary],
    repo: &'a str,
    rows: Vec<IssueRow>,
    drawn: Vec<bool>,
}

impl Nest<'_> {
    fn parent_of(&self, issue: &IssueSummary) -> i32 {
        let Some(parent) = &issue.parent else { return 0 };
        if parent.number == issue.number || board_link_is_foreign(parent, self.repo) {
            return 0;
        }
        if self.issues.iter().any(|i| i.number == parent.number) { parent.number } else { 0 }
    }
    fn draw(&mut self, index: usize, depth: i32) {
        if self.drawn[index] {
            return;
        }
        self.drawn[index] = true;
        let at = self.rows.len();
        self.rows.push(IssueRow { index, depth, children: 0 });
        for i in 0..self.issues.len() {
            if self.drawn[i] || self.parent_of(&self.issues[i]) != self.issues[index].number {
                continue;
            }
            self.rows[at].children += 1;
            self.draw(i, depth + 1);
        }
    }
}

/// Sub-issues drawn under their epic, depth first, each with how deep it sits. Only a parent on the list itself nests
/// its children; a cycle leaves its rows flat.
pub fn issues_nested(issues: &[IssueSummary], repo: &str) -> Vec<IssueRow> {
    let mut n = Nest { issues, repo, rows: Vec::with_capacity(issues.len()), drawn: vec![false; issues.len()] };
    for (i, issue) in issues.iter().enumerate() {
        if n.parent_of(issue) == 0 {
            n.draw(i, 0);
        }
    }
    for i in 0..issues.len() {
        n.draw(i, 0);
    }
    n.rows
}

/// What a session started on this issue is sent, as the dashboard words it. Its first line names the session.
pub fn issue_prompt(issue: &IssueSummary, repo: &str) -> String {
    let mut s = format!("Issue #{}: {}\n\n", issue.number, issue.title);
    s.push_str(&format!(
        "Read {repo} issue #{n} in full before you change anything: `gh issue view {n} --repo {repo} --comments`. Its comments usually carry decisions the description was written before.\n\n",
        n = issue.number
    ));
    if let Some(parent) = &issue.parent {
        let parent_repo = if board_link_is_foreign(parent, repo) { parent.repo.as_deref().unwrap_or(repo) } else { repo };
        s.push_str(&format!(
            "It is a sub-issue of {parent_repo}#{} ({}). Read that epic too, for the shape this piece has to fit; implement only this issue.\n\n",
            parent.number, parent.title
        ));
    }
    s.push_str(&format!(
        "Then implement it on this session\u{2019}s own branch, verify the change the way this repository verifies changes, and open a pull request whose body says `Closes #{}`, so merging it closes the issue.\n\n",
        issue.number
    ));
    s.push_str("If the issue is too ambiguous to implement as written, say what is missing and stop rather than guessing at it.");
    s
}

/// The board row of issue `number`, or `None` when it is not on the list (closed, or past the issue walk's last page).
pub fn issues_find(issues: &[IssueSummary], number: i32) -> Option<&IssueSummary> {
    issues.iter().find(|i| i.number == number)
}

/// The rows on the list that are sub-issues of `epic` in `repo`, as indices in list order. Closed ones are never there.
pub fn issue_open_sub_issues(issues: &[IssueSummary], epic: i32, repo: &str) -> Vec<usize> {
    issues
        .iter()
        .enumerate()
        .filter(|(_, it)| {
            it.parent.as_ref().is_some_and(|p| p.number == epic && it.number != epic && !board_link_is_foreign(p, repo))
        })
        .map(|(i, _)| i)
        .collect()
}

/// The board row of this repository's pull request `number`, or `None`.
pub fn pulls_find(pulls: &[PullSummary], number: i32) -> Option<&PullSummary> {
    pulls.iter().find(|p| p.number == number)
}

/// The label that asks a developer to review a pull request.
pub const REVIEW_LIST_REQUEST_LABEL: &str = "requires-dev-review";
/// The label that says its author has answered a review.
pub const REVIEW_LIST_ANSWERED_LABEL: &str = "feedback-implemented";

fn pull_carries(pull: &PullSummary, label: &str) -> bool {
    pull.labels.iter().any(|l| l.name.eq_ignore_ascii_case(label))
}

fn pull_waits_on(pull: &PullSummary, me: &str) -> bool {
    if pull_carries(pull, REVIEW_LIST_ANSWERED_LABEL) && pull.reviewers.iter().any(|r| r.user.eq_ignore_ascii_case(me)) {
        return true;
    }
    if !pull_carries(pull, REVIEW_LIST_REQUEST_LABEL) {
        return false;
    }
    !pull.assignees.iter().any(|a| a.eq_ignore_ascii_case(me))
}

/// The Review List: the pull requests waiting on `me`'s review, as indices in board order. Those labelled
/// requires-dev-review that are not assigned to `me`, and those labelled feedback-implemented that `me` reviews.
/// Includes every stack position. None without a login. Labels and logins match ignoring case.
pub fn pulls_review_list(pulls: &[PullSummary], me: &str) -> Vec<usize> {
    if me.is_empty() {
        return Vec::new();
    }
    (0..pulls.len()).filter(|&i| pull_waits_on(&pulls[i], me)).collect()
}

// MARK: - Filters

/// What the board's pickers filter on, carried by pull requests and issues alike.
#[derive(Clone, Copy, Debug, Default)]
pub struct BoardRow<'a> {
    pub author: Option<&'a str>,
    pub reviewers: &'a [Reviewer],
    pub assignees: &'a [String],
    pub labels: &'a [PullLabel],
    /// False for issues.
    pub checks_failed: bool,
}

pub fn pull_board_row(pull: &PullSummary) -> BoardRow<'_> {
    BoardRow {
        author: pull.author.as_deref(),
        reviewers: &pull.reviewers,
        assignees: &pull.assignees,
        labels: &pull.labels,
        checks_failed: pull_checks_failed(pull),
    }
}

pub fn issue_board_row(issue: &IssueSummary) -> BoardRow<'_> {
    BoardRow { author: issue.author.as_deref(), reviewers: &[], assignees: &issue.assignees, labels: &issue.labels, checks_failed: false }
}

/// The assignee filter's pick for the rows and cards nobody has; GitHub logins never start with a hyphen.
pub const PROJECT_NO_ASSIGNEE: &str = "-";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FilterKind {
    Author,
    Reviewer,
    Assignee,
    Label,
}

pub const FILTER_KIND_COUNT: usize = 4;
pub const FILTER_KINDS: [FilterKind; FILTER_KIND_COUNT] = [FilterKind::Author, FilterKind::Reviewer, FilterKind::Assignee, FilterKind::Label];

/// One author, reviewer, assignee and label the board is narrowed to; empty means all. Values are kept folded.
/// `==` is the C's `board_filter_equal`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BoardFilter {
    pub author: String,
    pub reviewer: String,
    pub assignee: String,
    pub label: String,
    pub hide_failing_checks: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FilterOption {
    pub value: String,
    pub text: String,
    pub count: i32,
}

/// The board opens on the project's configured author, but only while they have something open.
pub fn board_filter_opening(author: &str, rows: &[BoardRow<'_>]) -> BoardFilter {
    let mut f = BoardFilter::default();
    if !author.is_empty() && rows.iter().any(|r| fold_eq(r.author, Some(author))) {
        f.author = fold(author);
    }
    f
}

pub fn board_filter_is_on(f: &BoardFilter) -> bool {
    f.hide_failing_checks || !(f.author.is_empty() && f.reviewer.is_empty() && f.assignee.is_empty() && f.label.is_empty())
}

pub fn board_filter_get(f: &BoardFilter, kind: FilterKind) -> &str {
    match kind {
        FilterKind::Author => &f.author,
        FilterKind::Reviewer => &f.reviewer,
        FilterKind::Assignee => &f.assignee,
        FilterKind::Label => &f.label,
    }
}

pub fn board_filter_set(f: &mut BoardFilter, kind: FilterKind, value: &str) {
    let slot = match kind {
        FilterKind::Author => &mut f.author,
        FilterKind::Reviewer => &mut f.reviewer,
        FilterKind::Assignee => &mut f.assignee,
        FilterKind::Label => &mut f.label,
    };
    *slot = fold(value);
}

const MAX_CARRIED: usize = 256;

fn carried<'a>(kind: FilterKind, row: &BoardRow<'a>) -> Vec<&'a str> {
    let values: Vec<&'a str> = match kind {
        FilterKind::Author => row.author.into_iter().collect(),
        FilterKind::Reviewer => row.reviewers.iter().map(|r| r.user.as_str()).collect(),
        FilterKind::Assignee => row.assignees.iter().map(String::as_str).collect(),
        FilterKind::Label => row.labels.iter().map(|l| l.name.as_str()).collect(),
    };
    values.into_iter().take(MAX_CARRIED).collect()
}

/// `skipping` leaves one picker out, which is how each counts what it would show without counting itself.
pub fn board_filter_passes(f: &BoardFilter, row: &BoardRow<'_>, skipping: Option<FilterKind>) -> bool {
    if f.hide_failing_checks && row.checks_failed {
        return false;
    }
    for kind in FILTER_KINDS {
        if Some(kind) == skipping {
            continue;
        }
        let pick = board_filter_get(f, kind);
        if pick.is_empty() {
            continue;
        }
        let values = carried(kind, row);
        if kind == FilterKind::Assignee && pick == PROJECT_NO_ASSIGNEE {
            if !values.is_empty() {
                return false;
            }
            continue;
        }
        if !values.iter().any(|v| fold_eq(Some(v), Some(pick))) {
            return false;
        }
    }
    true
}

/// A search keeps a pull request whose title, `#number`, branch, author or labels hold every word of `query` between
/// them, folding case. A blank query keeps them all.
pub fn pull_search_matches(pull: &PullSummary, query: &str) -> bool {
    let mut text = format!("#{}\n{}\n{}\n{}", pull.number, pull.title, pull.branch, pull.author.as_deref().unwrap_or(""));
    for label in &pull.labels {
        text.push('\n');
        text.push_str(&label.name);
    }
    let text = text.to_lowercase();
    query.to_lowercase().split_whitespace().all(|word| text.contains(word))
}

/// `_stricmp`, then `strcmp` for names that differ only in case.
fn compare_options(x: &FilterOption, y: &FilterOption) -> std::cmp::Ordering {
    let a = x.text.bytes().map(|c| c.to_ascii_lowercase());
    let b = y.text.bytes().map(|c| c.to_ascii_lowercase());
    a.cmp(b).then_with(|| x.text.cmp(&y.text))
}

fn no_assignee_option(count: i32) -> FilterOption {
    FilterOption { value: PROJECT_NO_ASSIGNEE.into(), text: "No assignee".into(), count }
}

/// What one picker offers, each counted against the others. A pick they have emptied still lists itself. The assignee
/// picker ends with "No assignee" ([`PROJECT_NO_ASSIGNEE`]) when some row has nobody, which passes only those rows.
pub fn board_filter_options(f: &BoardFilter, kind: FilterKind, rows: &[BoardRow<'_>]) -> Vec<FilterOption> {
    let mut options: Vec<FilterOption> = Vec::new();
    let mut nobody = 0;
    for row in rows {
        if !board_filter_passes(f, row, Some(kind)) {
            continue;
        }
        let values = carried(kind, row);
        if values.is_empty() {
            nobody += 1;
        }
        let mut seen: Vec<&str> = Vec::new();
        for v in values {
            if seen.iter().any(|s| fold_eq(Some(s), Some(v))) {
                continue;
            }
            seen.push(v);
            match options.iter_mut().find(|o| fold_eq(Some(&o.value), Some(v))) {
                Some(o) => o.count += 1,
                None => options.push(FilterOption { value: fold(v), text: v.to_string(), count: 1 }),
            }
        }
    }
    let pick = board_filter_get(f, kind);
    let no_assignee = kind == FilterKind::Assignee && pick == PROJECT_NO_ASSIGNEE;
    if !pick.is_empty() && !no_assignee && !options.iter().any(|o| o.value == pick) {
        options.push(FilterOption { value: pick.to_string(), text: pick.to_string(), count: 0 });
    }
    options.sort_by(compare_options);
    if kind == FilterKind::Assignee && (nobody > 0 || no_assignee) {
        options.push(no_assignee_option(nobody));
    }
    options
}

pub fn filter_kind_name(kind: FilterKind) -> &'static str {
    match kind {
        FilterKind::Author => "author",
        FilterKind::Reviewer => "reviewer",
        FilterKind::Assignee => "assignee",
        FilterKind::Label => "label",
    }
}

// MARK: - Actions

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ActionInput {
    pub label: Option<String>,
    pub placeholder: Option<String>,
    pub required: bool,
}

/// An errand the board runs on a pull request: a paid session started with a prompt the server owns.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct BoardAction {
    pub id: String,
    pub label: String,
    pub hint: String,
    pub has_input: bool,
    pub input: ActionInput,
    pub binary: Option<String>,
    pub advertised: bool,
}

/// `board_action_copy`: input parts are dropped when there is no input.
impl Clone for BoardAction {
    fn clone(&self) -> BoardAction {
        let input = if self.has_input { self.input.clone() } else { ActionInput::default() };
        BoardAction {
            id: self.id.clone(),
            label: self.label.clone(),
            hint: self.hint.clone(),
            has_input: self.has_input,
            input,
            binary: self.binary.clone(),
            advertised: self.advertised,
        }
    }
}

static KNOWN_ACTIONS: LazyLock<Vec<BoardAction>> = LazyLock::new(|| {
    let plain = |id: &str, label: &str, hint: &str| BoardAction {
        id: id.into(),
        label: label.into(),
        hint: hint.into(),
        ..BoardAction::default()
    };
    vec![
        plain("run", "Run", "Prepare this pull request in a clean workspace and serve the app from it"),
        plain("review", "Code review", "Run the provider\u{2019}s code review on this pull request and publish it"),
        plain("solve-conflicts", "Solve conflicts", "Merge the base branch in, resolve the conflicts and push the result"),
        plain("fix-checks", "Fix failing checks", "Read this pull request\u{2019}s failing CI checks, fix what the branch broke and push the fixes"),
        plain("implement-feedback", "Implement feedback", "Read the review feedback on this pull request, fix what holds up, push the fixes and reply on each thread"),
        BoardAction {
            has_input: true,
            input: ActionInput {
                label: Some("Your feedback".into()),
                placeholder: Some("What should change on this pull request?".into()),
                required: true,
            },
            ..plain("custom-feedback", "Give feedback", "Say in your own words what to change on this pull request, and it is implemented and pushed")
        },
        plain("test-sheet", "Test sheet", "Derive the manual QA checklist from this pull request\u{2019}s diff and post it as one editable comment"),
        plain("test-run", "Record QA", "Execute this pull request\u{2019}s test sheet in a fresh workspace and record a video of every scenario"),
        plain("pr-body-summary", "PR body", "Rewrite this pull request\u{2019}s description from its own diff, following the team template"),
        plain("delete-self-comments", "Delete my comments", "Remove every comment and review the configured GitHub account left on this pull request"),
    ]
});

/// The board's errands, in the order the dashboard shows them.
pub fn board_actions_known() -> &'static [BoardAction] {
    &KNOWN_ACTIONS
}

/// The call that starts it: `serve_pull` for Run, `review` for Code review, and `action` (with the errand's id) for the
/// rest.
pub fn board_action_operation(action: &BoardAction) -> &'static str {
    if action.id == "run" {
        "serve_pull"
    } else if action.id == "review" && !action.advertised {
        "review"
    } else {
        "action"
    }
}

/// Run answers only once the workspace is prepared and serving, which takes longer than a request is given. 0 = default.
pub fn board_action_timeout_ms(action: &BoardAction) -> i32 {
    if action.id == "run" { 170000 } else { 0 }
}

/// Review checks the branch out itself; the rest look the pull request up by number.
pub fn board_action_arguments(action: &BoardAction, repo: &str, number: i32, branch: Option<&str>, input: Option<&str>) -> Json {
    let mut args = Json::object();
    args.set_str("repo", Some(repo));
    args.set_num("prNumber", number as f64);
    let review = action.id == "review";
    if review && !action.advertised && branch.is_some() {
        args.set_str("branch", branch);
    } else if action.id != "run" && (action.advertised || !review) {
        args.set_str("action", Some(&action.id));
    }
    if action.has_input
        && let Some(input) = input
    {
        let trimmed = trim(input);
        if !trimmed.is_empty() {
            args.set_str("input", Some(trimmed));
        }
    }
    args
}

/// The arguments that run one more code review round on purpose after a start sent as `operation` with `args` was
/// refused at the project's round limit (`ApiError::is_review_round_limit`): a new copy with `continueReview` true.
/// `None` for anything but the `review` errand sent through `action`, and for the extra round itself, so a person is
/// offered it only once.
pub fn board_review_round_continued(operation: &str, args: &Json) -> Option<Json> {
    // The server takes `continueReview` on POST /actions for a review only; any other start would be refused with it.
    if operation != "action" || args.get("action").str() != Some("review") {
        return None;
    }
    if args.get("continueReview").bool_is(true) {
        return None;
    }
    let mut again = args.clone();
    again.set_bool("continueReview", true);
    Some(again)
}

/// What a person is asked before that round: the server's account `said` of what is unresolved (a generic lead when
/// it gave none), then the paid round it would cost.
pub fn board_review_round_question(said: &str) -> String {
    let lead = trim(said);
    let lead = if lead.is_empty() { "This pull request has used its review rounds." } else { lead };
    format!("{lead} Run one more round on purpose? It starts a paid session.")
}

/// The errands worth offering on one pull request. `catalog` is what the server's `actions` lists; null or empty before
/// it is known, when every errand this app knows is offered.
pub fn board_actions_offered(catalog: &Json, pull: Option<&PullSummary>, failed_checks: i32) -> Vec<BoardAction> {
    // What the server lists, by id, in its order.
    let mut served: Vec<BoardAction> = Vec::new();
    for entry in catalog.items() {
        let (Some(id), Some(label)) = (entry.get("id").str(), entry.get("label").str()) else { continue };
        let input = entry.get("input");
        let mut a = BoardAction {
            id: id.into(),
            label: label.into(),
            binary: entry.get("binary").dup_str(),
            advertised: true,
            hint: entry.get("hint").str_or("").into(),
            ..BoardAction::default()
        };
        if let Some(input_label) = input.get("label").str() {
            a.has_input = true;
            a.input = ActionInput {
                label: Some(input_label.into()),
                placeholder: Some(input.get("placeholder").str_or("").into()),
                required: input.get("required").bool_is(true),
            };
        }
        match served.iter_mut().find(|s| s.id == id) {
            Some(slot) => *slot = a,
            None => served.push(a),
        }
    }
    let mut out = Vec::new();
    for k in board_actions_known() {
        let s = served.iter().find(|s| s.id == k.id);
        // Run and Review have routes of their own; the rest are errands the server has to list.
        let offered = if !served.is_empty() && s.is_none() && k.id != "run" && k.id != "review" {
            false
        } else if k.id == "solve-conflicts" {
            pull.is_none_or(pull_has_conflicts)
        } else if k.id == "fix-checks" {
            failed_checks > 0 || pull.is_some_and(pull_checks_failed)
        } else if k.id == "implement-feedback" {
            pull.is_none_or(pull_awaits_feedback)
        } else {
            true
        };
        if !offered {
            continue;
        }
        // The server words the question and adds errands this app predates.
        let input_source = match s {
            Some(s) if s.has_input => s,
            _ => k,
        };
        let input = if input_source.has_input {
            ActionInput {
                label: Some(input_source.input.label.clone().unwrap_or_default()),
                placeholder: Some(input_source.input.placeholder.clone().unwrap_or_default()),
                required: input_source.input.required,
            }
        } else {
            ActionInput::default()
        };
        out.push(BoardAction {
            id: k.id.clone(),
            label: k.label.clone(),
            hint: s.map_or(&k.hint, |s| &s.hint).clone(),
            binary: s.and_then(|s| s.binary.clone()),
            advertised: s.is_some(),
            has_input: input_source.has_input,
            input,
        });
    }
    // Errands this app no longer offers, even when the server still lists them.
    const DROPPED: &[&str] = &["qa"];
    for s in &served {
        if board_actions_known().iter().any(|k| k.id == s.id) || DROPPED.contains(&s.id.as_str()) {
            continue;
        }
        out.push(s.clone());
    }
    out
}

// MARK: - Reviews

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReviewStatus {
    None,
    Approved,
    ChangesRequested,
    Feedback,
    Requested,
}

fn review_from_states(decision: Option<&str>, changes: bool, approved: bool, commented: bool, requested: bool) -> ReviewStatus {
    let d = fold(decision.unwrap_or(""));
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

/// The overall verdict a pull request carries, read from GitHub's review decision and the reviewers themselves.
pub fn review_status(decision: Option<&str>, reviews: &Json) -> ReviewStatus {
    review_status_of_states(decision, reviews.items().iter().map(|r| r.get("state").str().unwrap_or("")))
}

fn review_status_of_states<'a>(decision: Option<&str>, states: impl Iterator<Item = &'a str>) -> ReviewStatus {
    let (mut changes, mut approved, mut commented, mut requested) = (false, false, false, false);
    for state in states {
        match fold(state).as_str() {
            "changes_requested" => changes = true,
            "approved" => approved = true,
            "commented" => commented = true,
            "requested" => requested = true,
            _ => {}
        }
    }
    review_from_states(decision, changes, approved, commented, requested)
}

pub fn review_status_of_reviewers(decision: Option<&str>, reviewers: &[Reviewer]) -> ReviewStatus {
    review_status_of_states(decision, reviewers.iter().map(|r| r.state.as_str()))
}

pub fn review_status_text(status: ReviewStatus) -> &'static str {
    match status {
        ReviewStatus::Approved => "Approved",
        ReviewStatus::ChangesRequested => "Changes requested",
        ReviewStatus::Feedback => "Feedback given",
        ReviewStatus::Requested => "Review requested",
        ReviewStatus::None => "",
    }
}

// MARK: - Stacks

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StackItem {
    pub number: i32,
    pub title: String,
    pub branch: Option<String>,
    pub depth: i32,
    pub draft: bool,
}

/// Where a pull request sits in a stack of branches built on each other, 1 being the bottom. `branch` and `base` (the
/// branch the bottom merges into) are `None` until the board's rows fill them in.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StackPosition {
    pub position: i32,
    pub total: i32,
    pub partial: bool,
    pub base: Option<String>,
    pub chain: Vec<StackItem>,
}

fn chain_parse(chain: &Json) -> Vec<StackItem> {
    chain
        .items()
        .iter()
        .filter_map(|item| {
            let number = item.get("number").num()? as i32;
            let branch = item.get("branch").str_nonempty().or_else(|| item.get("headRef").str_nonempty());
            Some(StackItem {
                number,
                title: item.get("title").dup_str().unwrap_or_else(|| format!("Pull request #{number}")),
                branch: branch.map(str::to_string),
                depth: item.get("depth").int_or(1),
                draft: item.get("draft").bool_is(true),
            })
        })
        .collect()
}

fn stack_header_parse(value: &Json) -> Option<StackPosition> {
    let position = value.get("position").num()?;
    let total = value.get("total").num()?;
    Some(StackPosition {
        position: position as i32,
        total: total as i32,
        partial: value.get("partial").bool_is(true),
        ..StackPosition::default()
    })
}

/// A row's `stack` with its chain from the board's `stacks`, by the stack's id.
pub fn stack_position_parse(value: &Json, stacks: &Json) -> Option<StackPosition> {
    let mut out = stack_header_parse(value)?;
    let id = match value.get("id").num() {
        Some(n) => (n as i32).to_string(),
        None => value.get("id").str_or("").to_string(),
    };
    out.chain = chain_parse(stacks.get(&id));
    Some(out)
}

/// What [`stack_position_json`] wrote.
pub fn stack_position_restore(value: &Json) -> Option<StackPosition> {
    let mut out = stack_header_parse(value)?;
    out.base = value.get("base").dup_nonempty();
    out.chain = chain_parse(value.get("chain"));
    Some(out)
}

/// The stack as one object, chain and branches included, so a saved pull request opens with its overview.
pub fn stack_position_json(s: &StackPosition) -> Json {
    let mut value = Json::object();
    value.set_num("position", s.position as f64);
    value.set_num("total", s.total as f64);
    value.set_bool("partial", s.partial);
    if let Some(base) = &s.base {
        value.set_str("base", Some(base));
    }
    let mut chain = Json::array();
    for item in &s.chain {
        let mut o = Json::object();
        o.set_num("number", item.number as f64);
        o.set_str("title", Some(&item.title));
        o.set_num("depth", item.depth as f64);
        if let Some(branch) = &item.branch {
            o.set_str("branch", Some(branch));
        }
        if item.draft {
            o.set_bool("draft", true);
        }
        chain.push(o);
    }
    value.set("chain", chain);
    value
}

/// "2/3" or "2/3+"; `number` 0 asks for the stack's own position.
pub fn stack_position_label(s: &StackPosition, number: i32) -> String {
    let depth = if number != 0 { s.chain.iter().find(|i| i.number == number).map_or(s.position, |i| i.depth) } else { s.position };
    format!("{depth}/{}{}", s.total, if s.partial { "+" } else { "" })
}

/// Each item's branch, and the branch the bottom one merges into, from the rows the board lists them on.
pub fn stack_position_branches(s: &mut StackPosition, rows: &[PullSummary]) {
    let mut bottom: Option<usize> = None;
    for i in 0..s.chain.len() {
        let item = &mut s.chain[i];
        if let Some(row) = pulls_find(rows, item.number)
            && item.branch.is_none()
            && !row.branch.is_empty()
        {
            item.branch = Some(row.branch.clone());
        }
        if bottom.is_none_or(|b| s.chain[i].depth < s.chain[b].depth) {
            bottom = Some(i);
        }
    }
    // A chain only partly visible may not reach the bottom, whose base is then unknown.
    let Some(bottom) = bottom else { return };
    if s.partial && s.chain[bottom].depth > 1 {
        return;
    }
    if let Some(row) = pulls_find(rows, s.chain[bottom].number)
        && !row.base_branch.is_empty()
    {
        s.base = Some(row.base_branch.clone());
    }
}

/// The chain top first, as GitHub's stack popover lists it: the index of the item at each row.
pub fn stack_position_top_first(s: &StackPosition) -> Vec<usize> {
    let mut order: Vec<usize> = (0..s.chain.len()).collect();
    // Deepest first; items of one depth keep the server's order.
    order.sort_by(|&a, &b| s.chain[b].depth.cmp(&s.chain[a].depth));
    order
}

/// An https URL with a host and no credentials.
pub fn safe_web_url(value: &str) -> bool {
    let Some(host) = value.strip_prefix("https://") else { return false };
    let end = host.find(['/', '?', '#']).unwrap_or(host.len());
    end != 0 && !host[..end].contains('@')
}

/// An HTTP or HTTPS URL suitable for opening in the default browser.
pub fn safe_browser_url(value: &str) -> bool {
    let b = value.as_bytes();
    let start = if b.len() >= 8 && b[..8].eq_ignore_ascii_case(b"https://") {
        8
    } else if b.len() >= 7 && b[..7].eq_ignore_ascii_case(b"http://") {
        7
    } else {
        return false;
    };
    let host = &b[start..];
    let end = host.iter().position(|&c| matches!(c, b'/' | b'?' | b'#')).unwrap_or(host.len());
    if end == 0 {
        return false;
    }
    !host.iter().enumerate().any(|(i, &c)| c <= 32 || c == b'\\' || (c == b'@' && i < end))
}

// MARK: - ▶ Run

/// The array a list answer holds under `key`, or the answer itself when it is the array.
fn list_of<'a>(answer: &'a Json, key: &str) -> &'a Json {
    if answer.is_array() { answer } else { answer.get(key) }
}

/// A project's run profiles, the default first, from what `projects` answers (the object or its array). Empty when the
/// project lists none or is not listed.
pub fn run_profiles_parse(projects: &Json, repo: &str) -> Vec<String> {
    let rows = list_of(projects, "projects");
    rows.items()
        .iter()
        .find(|row| row.get("repo").str() == Some(repo))
        .map(|row| row.get("runProfiles").items().iter().filter_map(|n| n.dup_nonempty()).collect())
        .unwrap_or_default()
}

fn sessions_of(answer: &Json) -> impl Iterator<Item = Session> + '_ {
    list_of(answer, "sessions").items().iter().map(|raw| Session { raw: raw.clone() })
}

fn newest(candidates: impl Iterator<Item = Session>) -> Option<String> {
    let mut best: Option<(String, String)> = None;
    for s in candidates {
        let at = s.raw.get("createdAt").str_or("").to_string();
        if best.as_ref().is_none_or(|(_, best_at)| at.as_str() > best_at.as_str()) {
            best = Some((s.id().to_string(), at));
        }
    }
    best.map(|(id, _)| id)
}

/// The session a ▶ Run on pull request `number` is preparing while `serve_pull` waits: the newest of its sessions
/// titled "Run: #…", from what `sessions` answers.
pub fn run_session_preparing(sessions: &Json, number: i32) -> Option<String> {
    newest(sessions_of(sessions).filter(|s| {
        s.pull_number() == number && s.raw.get("title").str().is_some_and(|t| t.starts_with("Run: #"))
    }))
}

fn serve_link(s: &Session) -> Option<&str> {
    s.raw.get("serveLinks").at(0).get("url").str()
}

/// A ▶ Run already serving pull request `number`: one of its sessions with a serve link, as (session id, url).
pub fn run_session_serving(sessions: &Json, number: i32) -> Option<(String, String)> {
    sessions_of(sessions).find_map(|s| {
        let url = serve_link(&s).filter(|u| safe_web_url(u))?;
        (s.pull_number() == number).then(|| (s.id().to_string(), url.to_string()))
    })
}

/// A ▶ Run on a branch: a preview session with no pull request.
fn branch_run(s: &Session) -> bool {
    s.raw.get("preview").bool_is(true) && s.pull_number() == 0
}

/// The session a ▶ Run on a branch (the board's Run tab, on the default branch) is preparing: its sessions are
/// previews with no pull request.
pub fn run_session_preparing_branch(sessions: &Json) -> Option<String> {
    newest(sessions_of(sessions).filter(branch_run))
}

/// A ▶ Run on a branch already serving, as (session id, url).
pub fn run_session_serving_branch(sessions: &Json) -> Option<(String, String)> {
    sessions_of(sessions).find_map(|s| {
        let url = serve_link(&s).filter(|u| safe_web_url(u))?;
        branch_run(&s).then(|| (s.id().to_string(), url.to_string()))
    })
}

/// The Run tab's log keeps the latest this many lines.
pub const RUN_LOG_CAP: usize = 400;

/// The Run tab's log: the log lines of a session's transcript, one entry per line of text, the latest
/// [`RUN_LOG_CAP`]. `errors[i]` says whether `lines[i]` came from stderr.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RunLog {
    pub lines: Vec<String>,
    pub errors: Vec<bool>,
    pub cursor: f64,
}

impl RunLog {
    pub fn count(&self) -> usize {
        self.lines.len()
    }
}

/// Adds `text`, one entry per line; how many lines it added.
pub fn run_log_add(log: &mut RunLog, text: &str, error: bool) -> usize {
    let mut added = 0;
    let mut rest = text;
    while !rest.is_empty() {
        let (line, next) = match rest.find('\n') {
            Some(e) => (&rest[..e], &rest[e + 1..]),
            None => (rest, ""),
        };
        let line = line.strip_suffix('\r').unwrap_or(line);
        if !line.is_empty() {
            if log.lines.len() == RUN_LOG_CAP {
                log.lines.remove(0);
                log.errors.remove(0);
            }
            log.lines.push(line.to_string());
            log.errors.push(error);
            added += 1;
        }
        rest = next;
    }
    added
}

fn run_output_kind(kind: Option<&str>) -> bool {
    matches!(kind, Some("info" | "git" | "setup" | "claude" | "stderr"))
}

/// Adds the log lines among transcript events past the cursor (`info`, `cmd` as `$ …`, `git`, `setup`, `claude`,
/// `stderr` as errors, `status` as `• …`; the conversation's own kinds are skipped) and moves the cursor on. True
/// when a line was added.
pub fn run_log_add_events(log: &mut RunLog, events: &Json) -> bool {
    let mut added = 0;
    for e in events.items() {
        if let Some(seq) = e.get("seq").num() {
            if seq <= log.cursor {
                continue;
            }
            log.cursor = seq;
        }
        let kind = e.get("kind").str();
        let text = e.get("text").str();
        if kind == Some("status") {
            if let Some(status) = e.get("status").str() {
                added += run_log_add(log, &format!("\u{2022} {status}"), false);
            }
        } else if kind == Some("cmd") {
            if let Some(text) = text {
                added += run_log_add(log, &format!("$ {text}"), false);
            }
        } else if let Some(text) = text
            && run_output_kind(kind)
        {
            added += run_log_add(log, text, kind == Some("stderr"));
        }
    }
    added > 0
}

/// Empties the log and rewinds its cursor.
pub fn run_log_clear(log: &mut RunLog) {
    *log = RunLog::default();
}

// MARK: - Projects board

/// One field set on a card: a single-select (with its option's colour), text, number, date or iteration, as text.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProjectField {
    pub name: String,
    pub value: String,
    pub color: Option<String>,
}

/// One card of a GitHub Projects v2 board. `kind` (the C's `type`) is issue, pull, draft or redacted; a draft has no
/// repo, number or url.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProjectCard {
    /// The project item's node id, what `project_board_move` moves.
    pub id: Option<String>,
    pub kind: String,
    pub repo: Option<String>,
    pub title: Option<String>,
    pub url: Option<String>,
    pub state: Option<String>,
    pub author: Option<String>,
    pub number: i32,
    pub created_at: Option<i64>,
    pub assignees: Vec<String>,
    pub labels: Vec<PullLabel>,
    /// The epic it is a sub-issue of.
    pub parent: Option<BoardLink>,
    pub fields: Vec<ProjectField>,
}

/// A number field totalled over a column, such as Story Points.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProjectSum {
    pub name: String,
    pub value: f64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProjectColumn {
    /// The single-select option or iteration it stands for; `None` for the "No <field>" column.
    pub id: Option<String>,
    pub name: String,
    /// GitHub's name for a single-select option's colour (GRAY, BLUE, …); `None` for none.
    pub color: Option<String>,
    pub count: i32,
    pub sums: Vec<ProjectSum>,
    pub cards: Vec<ProjectCard>,
}

/// What `project_board` answers: a project's board, filtered and grouped the way its view is on GitHub.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProjectBoard {
    pub title: Option<String>,
    pub url: Option<String>,
    pub view_name: Option<String>,
    pub view_url: Option<String>,
    pub filter: Option<String>,
    pub group_by: Option<String>,
    pub columns: Vec<ProjectColumn>,
    pub truncated: bool,
    /// `projectsError`: why GitHub would not show the board, when it would not.
    pub error: Option<String>,
}

fn project_field_parse(value: &Json) -> Option<ProjectField> {
    let name = value.get("name").str_nonempty()?;
    let v = value.get("value");
    let text = match (v.str(), v.num()) {
        (Some(s), _) => s.to_string(),
        (None, Some(n)) => project_sum_text(n),
        _ => return None,
    };
    Some(ProjectField { name: name.into(), value: text, color: value.get("color").dup_str() })
}

fn project_card_parse(value: &Json) -> Option<ProjectCard> {
    if !value.is_object() {
        return None;
    }
    let assignees = value
        .get("assignees")
        .items()
        .iter()
        .filter_map(|p| p.get("login").str_nonempty().or_else(|| p.str_nonempty()).map(str::to_string))
        .collect();
    Some(ProjectCard {
        id: value.get("id").dup_str(),
        kind: value.get("type").str_or("issue").to_string(),
        repo: value.get("repo").dup_str(),
        number: value.get("number").int_or(0),
        title: value.get("title").dup_str(),
        url: value.get("url").dup_str(),
        state: value.get("state").dup_str(),
        author: value.get("author").dup_str(),
        created_at: value.get("createdAt").str().and_then(board_date_parse),
        assignees,
        labels: labels_parse(value.get("labels")),
        parent: board_link_parse(value.get("parent")),
        fields: value.get("fields").items().iter().filter_map(project_field_parse).collect(),
    })
}

fn project_column_parse(value: &Json) -> Option<ProjectColumn> {
    let name = value.get("name").str()?;
    let cards: Vec<ProjectCard> = value.get("items").items().iter().filter_map(project_card_parse).collect();
    let sums = value
        .get("sums")
        .entries()
        .filter_map(|(k, v)| v.num().map(|n| ProjectSum { name: k.to_string(), value: n }))
        .collect();
    Some(ProjectColumn {
        id: value.get("id").dup_str(),
        name: name.into(),
        color: value.get("color").dup_str(),
        count: value.get("count").int_or(cards.len() as i32),
        cards,
        sums,
    })
}

pub fn project_board_parse(value: &Json) -> Option<ProjectBoard> {
    if !value.is_object() {
        return None;
    }
    let project = value.get("project");
    let view = value.get("view");
    Some(ProjectBoard {
        title: project.get("title").dup_str(),
        url: project.get("url").dup_str(),
        view_name: view.get("name").dup_str(),
        view_url: view.get("url").dup_str(),
        filter: view.get("filter").dup_str(),
        group_by: value.get("groupBy").dup_str(),
        columns: value.get("columns").items().iter().filter_map(project_column_parse).collect(),
        truncated: value.get("truncated").bool_is(true),
        error: value.get("projectsError").dup_nonempty(),
    })
}

/// C's `strtod(text, NULL)`: the longest leading decimal number, 0 without one.
fn strtod(text: &str) -> f64 {
    let b = text.as_bytes();
    let mut p = 0;
    while p < b.len() && crate::strutil::is_space(b[p]) {
        p += 1;
    }
    let start = p;
    if p < b.len() && (b[p] == b'+' || b[p] == b'-') {
        p += 1;
    }
    let digits_from = p;
    while p < b.len() && b[p].is_ascii_digit() {
        p += 1;
    }
    let mut mantissa = p - digits_from;
    if p < b.len() && b[p] == b'.' {
        p += 1;
        let f = p;
        while p < b.len() && b[p].is_ascii_digit() {
            p += 1;
        }
        mantissa += p - f;
    }
    if mantissa == 0 {
        return 0.0;
    }
    let mut end = p;
    if p < b.len() && (b[p] == b'e' || b[p] == b'E') {
        let mut q = p + 1;
        if q < b.len() && (b[q] == b'+' || b[q] == b'-') {
            q += 1;
        }
        let e = q;
        while q < b.len() && b[q].is_ascii_digit() {
            q += 1;
        }
        if q > e {
            end = q;
        }
    }
    text[start..end].parse().unwrap_or(0.0)
}

/// Adds a card's number fields to a column's totals, or takes them away for a `sign` of -1.
fn project_column_add(column: &mut ProjectColumn, card: &ProjectCard, sign: i32) {
    column.count += sign;
    for sum in &mut column.sums {
        if let Some(f) = project_card_field(card, &sum.name) {
            sum.value += sign as f64 * strtod(&f.value);
        }
    }
}

/// Moves card `card` of column `from` to the end of column `to`, as a drop shows it before the server answers: both
/// columns' counts and number fields' totals follow it. False when an index is out of range or the columns are one.
pub fn project_board_move(board: &mut ProjectBoard, from: usize, card: usize, to: usize) -> bool {
    if from == to || from >= board.columns.len() || to >= board.columns.len() || card >= board.columns[from].cards.len() {
        return false;
    }
    let moved = board.columns[from].cards.remove(card);
    project_column_add(&mut board.columns[from], &moved, -1);
    project_column_add(&mut board.columns[to], &moved, 1);
    board.columns[to].cards.push(moved);
    true
}

/// Where the card with node id `item_id` is, as (column, card): `None` when no column holds it.
pub fn project_board_find(board: &ProjectBoard, item_id: &str) -> Option<(usize, usize)> {
    if item_id.is_empty() {
        return None;
    }
    board.columns.iter().enumerate().find_map(|(k, column)| {
        column.cards.iter().position(|c| c.id.as_deref() == Some(item_id)).map(|i| (k, i))
    })
}

/// The column a move's `columnId` names (`None` for the "No <field>" column), or `None` when the board has none.
pub fn project_board_column(board: &ProjectBoard, column_id: Option<&str>) -> Option<usize> {
    board.columns.iter().position(|c| c.id.as_deref() == column_id)
}

/// A card's field by name (without case), or `None`.
pub fn project_card_field<'a>(card: &'a ProjectCard, name: &str) -> Option<&'a ProjectField> {
    card.fields.iter().find(|f| f.name.eq_ignore_ascii_case(name))
}

/// Whether a card passes the assignee filter: an empty pick passes every card, [`PROJECT_NO_ASSIGNEE`] the unassigned
/// ones, and a login (in any case) the cards assigned to it.
pub fn project_card_assigned(card: &ProjectCard, assignee: &str) -> bool {
    if assignee.is_empty() {
        return true;
    }
    if assignee == PROJECT_NO_ASSIGNEE {
        return card.assignees.is_empty();
    }
    card.assignees.iter().any(|a| a.eq_ignore_ascii_case(assignee))
}

/// The pull requests linked to close an issue card of `repo`, from the `pulls` board read: those its issue row names,
/// then the rows of `pulls` that name it. None for a card of another repository or one that is not an issue.
pub fn project_card_pulls(card: &ProjectCard, repo: &str, issues: &[IssueSummary], pulls: &[PullSummary]) -> Vec<BoardLink> {
    if card.kind != "issue" || card.repo.is_none() || !fold_eq(card.repo.as_deref(), Some(repo)) || card.number < 1 {
        return Vec::new();
    }
    let mut out: Vec<BoardLink> = issues_find(issues, card.number).map(|row| row.pulls.clone()).unwrap_or_default();
    for pull in pulls {
        let closes = pull.issues.iter().any(|l| l.number == card.number && !board_link_is_foreign(l, repo));
        let listed = out.iter().any(|l| l.number == pull.number && !board_link_is_foreign(l, repo));
        if !closes || listed {
            continue;
        }
        out.push(BoardLink {
            number: pull.number,
            title: pull.title.clone(),
            url: pull.url.clone(),
            state: Some("open".into()),
            draft: pull.draft,
            ..BoardLink::default()
        });
    }
    out
}

/// What the assignee filter offers: everyone the board's cards are assigned to, by name, each with how many cards they
/// have, then "No assignee" when some card has nobody. A pick the board no longer holds still lists itself.
pub fn project_board_assignees(board: &ProjectBoard, pick: &str) -> Vec<FilterOption> {
    let mut options: Vec<FilterOption> = Vec::new();
    let mut nobody = 0;
    for card in board.columns.iter().flat_map(|c| &c.cards) {
        if card.assignees.is_empty() {
            nobody += 1;
        }
        for (a, login) in card.assignees.iter().enumerate() {
            if card.assignees[..a].iter().any(|b| fold_eq(Some(b), Some(login))) {
                continue;
            }
            match options.iter_mut().find(|o| fold_eq(Some(&o.text), Some(login))) {
                Some(o) => o.count += 1,
                None => options.push(FilterOption { value: login.clone(), text: login.clone(), count: 1 }),
            }
        }
    }
    if !pick.is_empty() && pick != PROJECT_NO_ASSIGNEE && !options.iter().any(|o| fold_eq(Some(&o.value), Some(pick))) {
        options.push(FilterOption { value: pick.into(), text: pick.into(), count: 0 });
    }
    options.sort_by(compare_options);
    if nobody > 0 || pick == PROJECT_NO_ASSIGNEE {
        options.push(no_assignee_option(nobody));
    }
    options
}

/// How many of a column's cards pass the assignee filter, and each of its number fields totalled over them into
/// `sums` (as long as the column's `sums`) when given.
pub fn project_column_matching(column: &ProjectColumn, assignee: &str, mut sums: Option<&mut [f64]>) -> i32 {
    if let Some(sums) = sums.as_deref_mut() {
        sums.iter_mut().take(column.sums.len()).for_each(|s| *s = 0.0);
    }
    let mut matching = 0;
    for card in &column.cards {
        if !project_card_assigned(card, assignee) {
            continue;
        }
        matching += 1;
        if let Some(sums) = sums.as_deref_mut() {
            for (s, sum) in column.sums.iter().enumerate() {
                if let Some(f) = project_card_field(card, &sum.name) {
                    sums[s] += strtod(&f.value);
                }
            }
        }
    }
    matching
}

/// Drops the cards that are not `repo`'s (drafts and private items among them), as a board shared by several
/// repositories shows one project only its own. A column that lost cards has its count and totals redone over the rest.
pub fn project_board_keep_repo(board: &mut ProjectBoard, repo: &str) {
    if repo.is_empty() {
        return;
    }
    for column in &mut board.columns {
        let before = column.cards.len();
        column.cards.retain(|c| c.repo.as_deref().is_some_and(|r| r.eq_ignore_ascii_case(repo)));
        if column.cards.len() == before {
            continue;
        }
        let mut sums = vec![0.0; column.sums.len()];
        column.count = project_column_matching(column, "", Some(&mut sums));
        for (sum, value) in column.sums.iter_mut().zip(sums) {
            sum.value = value;
        }
    }
}

/// GitHub's named colours for single-select options as red, green and blue; `None` for a name it does not use.
pub fn project_color_rgb(name: &str) -> Option<[i32; 3]> {
    // GitHub's Primer colours behind the option colours, as its board draws them.
    const COLORS: &[(&str, [i32; 3])] = &[
        ("GRAY", [0x9A, 0xA0, 0xA6]),
        ("BLUE", [0x40, 0x8C, 0xFF]),
        ("GREEN", [0x3F, 0xB9, 0x50]),
        ("YELLOW", [0xD2, 0x99, 0x22]),
        ("ORANGE", [0xDB, 0x6D, 0x28]),
        ("RED", [0xF8, 0x51, 0x49]),
        ("PINK", [0xDB, 0x61, 0xA2]),
        ("PURPLE", [0xA3, 0x71, 0xF7]),
    ];
    COLORS.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, rgb)| *rgb)
}

/// A number as a column's total shows it: whole numbers without decimals, the rest with up to two.
pub fn project_sum_text(value: f64) -> String {
    if value.is_finite() && value == value.trunc() && value.abs() < 9.2e18 {
        return format!("{}", value as i64);
    }
    let text = format!("{value:.2}");
    let text = text.trim_end_matches('0');
    text.strip_suffix('.').unwrap_or(text).to_string()
}

/// A run of digits that is the whole of `part`, as a positive int; 0 otherwise.
fn whole_number(part: &str) -> i32 {
    if part.is_empty() || part.len() > 9 || !part.bytes().all(|c| c.is_ascii_digit()) {
        return 0;
    }
    part.parse().unwrap_or(0)
}

fn project_board_path_complete(parts: &[&str], number: i32, view: i32) -> bool {
    if parts.is_empty() || parts[0].is_empty() || number == 0 {
        return false;
    }
    match parts.len() {
        3 => true,
        4 => parts[3].is_empty(),
        5 => view != 0,
        6 => view != 0 && parts[5].is_empty(),
        _ => false,
    }
}

/// The project setting that names a board, `{ owner, ownerType, number, view }`, from its address on GitHub
/// (https://github.com/orgs/<org>/projects/<n>[/views/<v>] or …/users/<login>/projects/<n>…). `None` when it is not
/// one.
pub fn project_board_setting_from_url(url: &str) -> Option<Json> {
    let mut p = url.trim_start_matches(|c: char| c.is_ascii() && crate::strutil::is_space(c as u8));
    if let Some(rest) = p.strip_prefix("https://") {
        p = rest;
    } else if let Some(rest) = p.strip_prefix("http://") {
        p = rest;
    }
    let p = p.strip_prefix("github.com/")?;
    let (kind, p) = match p.strip_prefix("orgs/") {
        Some(rest) => ("organization", rest),
        None => ("user", p.strip_prefix("users/")?),
    };
    // orgs/<owner>/projects/<n>[/views/<v>], with anything after a ? or # left alone.
    let path = &p[..p.find(['?', '#', ' ', '\t', '\r', '\n']).unwrap_or(p.len())];
    let parts: Vec<&str> = path.split('/').collect();
    let number = if parts.len() >= 3 && parts[1] == "projects" { whole_number(parts[2]) } else { 0 };
    let view = if parts.len() >= 5 && parts[3] == "views" { whole_number(parts[4]) } else { 0 };
    if !project_board_path_complete(&parts, number, view) {
        return None;
    }
    let mut out = Json::object();
    out.set_str("owner", Some(parts[0]));
    out.set_str("ownerType", Some(kind));
    out.set_num("number", number as f64);
    if view != 0 {
        out.set_num("view", view as f64);
    } else {
        out.set("view", Json::null());
    }
    Some(out)
}

/// The board's address on GitHub, from the setting; `None` when the setting names none.
pub fn project_board_setting_url(setting: &Json) -> Option<String> {
    let owner = setting.get("owner").str_nonempty()?;
    let number = setting.get("number").int_or(0);
    let view = setting.get("view").int_or(0);
    if number < 1 {
        return None;
    }
    let kind = if setting.get("ownerType").str() == Some("user") { "users" } else { "orgs" };
    Some(if view > 0 {
        format!("https://github.com/{kind}/{owner}/projects/{number}/views/{view}")
    } else {
        format!("https://github.com/{kind}/{owner}/projects/{number}")
    })
}

// MARK: - Edits

fn names_have(names: &Json, name: &str) -> bool {
    names.items().iter().any(|n| fold_eq(n.str(), Some(name)))
}

/// What an edit box of labels or assignees holds, as the list `update_pull` and `update_issue` send: split at commas
/// and line breaks, trimmed, empty ones dropped and each name once, compared without case as GitHub does. A name in
/// double quotes keeps its commas (`""` is a quote inside it), so a label such as `needs: review, qa` makes the round
/// trip. `logins` also drops a leading `@`. Always an array; an empty one clears the list.
pub fn board_names_parse(text: &str, logins: bool) -> Json {
    let mut out = Json::array();
    let b = text.as_bytes();
    let mut p = 0;
    while p < b.len() {
        while p < b.len() && (b[p] == b' ' || b[p] == b'\t') {
            p += 1;
        }
        let mut raw: Vec<u8> = Vec::new();
        if p < b.len() && b[p] == b'"' {
            // A quoted name keeps its commas; "" inside it is one quote.
            p += 1;
            while p < b.len() && !(b[p] == b'"' && b.get(p + 1) != Some(&b'"')) {
                raw.push(b[p]);
                if b[p] == b'"' {
                    p += 1;
                }
                p += 1;
            }
            if p < b.len() {
                p += 1;
            }
        }
        let n = b[p..].iter().position(|&c| matches!(c, b',' | b'\r' | b'\n')).unwrap_or(b.len() - p);
        raw.extend_from_slice(&b[p..p + n]);
        let joined = String::from_utf8_lossy(&raw).into_owned();
        let name = trim(&joined);
        let kept = if logins { name.strip_prefix('@').unwrap_or(name) } else { name };
        if !kept.is_empty() && !names_have(&out, kept) {
            out.push(kept);
        }
        p += n;
        if p < b.len() {
            p += 1;
        }
    }
    out
}

/// A name as an edit box holds it: quoted when a comma, a line break or a leading quote would split or change it.
fn names_append(out: &mut String, name: &str) {
    if !name.contains([',', '\r', '\n']) && !name.starts_with('"') {
        out.push_str(name);
        return;
    }
    out.push('"');
    for c in name.chars() {
        if c == '"' {
            out.push('"');
        }
        out.push(c);
    }
    out.push('"');
}

/// The names as such a box shows them, comma separated, quoting those with a comma.
pub fn board_names_join(names: &[String]) -> String {
    let mut out = String::new();
    for (i, name) in names.iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        names_append(&mut out, name);
    }
    out
}

pub fn board_label_names_join(labels: &[PullLabel]) -> String {
    let mut out = String::new();
    for (i, label) in labels.iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        names_append(&mut out, &label.name);
    }
    out
}

/// The assignees with `login` added, or taken off when it is one of them already; the bool says whether it was added.
pub fn board_assignees_toggle(assignees: &[String], login: &str) -> (Json, bool) {
    let mut out = Json::array();
    let mut had = false;
    for a in assignees {
        if fold_eq(Some(a), Some(login)) {
            had = true;
            continue;
        }
        out.push(a.as_str());
    }
    if !had && !login.is_empty() {
        out.push(login);
    }
    (out, !had)
}
