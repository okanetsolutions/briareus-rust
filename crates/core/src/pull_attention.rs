//! Port of core/pull_attention.c: pull requests waiting on a person, as `GET /attention` lists them beside session
//! questions: a passed review whose risk asks for approvals not yet given (`review-approval`), a review refused at the
//! project's round limit (`review-limit`), and a review outcome or approval requirement GitHub would not take as a
//! commit status (`review-status`). The Status page lists them under Need you. No UI here.

use crate::json::Json;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PullAttentionKind {
    Approval,
    Limit,
    Status,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PullAttention {
    pub kind: PullAttentionKind,
    pub id: String,
    pub repo: String,
    pub title: String,
    /// `None` when absent.
    pub summary: Option<String>,
    pub href: Option<String>,
    pub at: Option<String>,
    pub number: i32,
}

fn kind_of(text: Option<&str>) -> Option<PullAttentionKind> {
    match text? {
        "review-approval" => Some(PullAttentionKind::Approval),
        "review-limit" => Some(PullAttentionKind::Limit),
        "review-status" => Some(PullAttentionKind::Status),
        _ => None,
    }
}

fn item_parse(j: &Json) -> Option<PullAttention> {
    let repo = j.get("repo").str_nonempty();
    let number = j.get("prNumber").int_or(0);
    let kind = kind_of(j.get("kind").str())?;
    let repo = repo?;
    if number <= 0 {
        return None;
    }
    Some(PullAttention {
        kind,
        id: j.get("id").str_or("").to_string(),
        repo: repo.to_string(),
        title: j.get("title").dup_nonempty().unwrap_or_else(|| format!("Pull request #{number}")),
        summary: j.get("summary").dup_nonempty(),
        href: j.get("href").dup_nonempty(),
        at: j.get("at").dup_nonempty(),
        number,
    })
}

/// The pull request items of an attention answer (`{ items }`), in the server's order; other kinds and items without
/// a repository or pull request number are left out. `None` for an answer without an item list.
pub fn pull_attention_parse(answer: &Json) -> Option<Vec<PullAttention>> {
    let items = answer.get("items");
    if !items.is_array() {
        return None;
    }
    Some(items.items().iter().filter_map(item_parse).collect())
}

/// "Waiting on approval", "Review rounds used up", "Commit status not published".
pub fn pull_attention_kind_title(kind: PullAttentionKind) -> &'static str {
    match kind {
        PullAttentionKind::Approval => "Waiting on approval",
        PullAttentionKind::Limit => "Review rounds used up",
        PullAttentionKind::Status => "Commit status not published",
    }
}
