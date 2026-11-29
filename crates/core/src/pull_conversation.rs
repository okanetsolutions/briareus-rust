//! Port of core/pull_conversation.c: a pull request's conversation (comments, submitted reviews and line comment
//! threads) counted and ordered as one timeline. Feed arrays are borrowed; missing or non-array feeds are empty.

use crate::json::Json;
use crate::markdown::visible_markdown;
use crate::models::board_date_parse;
use crate::strutil::ieq;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum PullConversationFeed {
    Comments,
    Reviews,
    ReviewComments,
    Feeds,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PullConversationEntry {
    pub feed: PullConversationFeed,
    pub i: usize,
    /// Seconds since 1970; 0 when the time could not be read.
    pub at: i64,
}

fn feed_count(list: &Json) -> usize {
    if list.is_array() { list.count() } else { 0 }
}

/// The time in `value[field]`, or 0.
pub fn pull_conversation_time(value: &Json, field: &str) -> i64 {
    value.get(field).str().and_then(board_date_parse).unwrap_or(0)
}

fn find_id(list: &Json, id: &Json) -> Option<usize> {
    let want = id.num()?;
    (0..feed_count(list)).find(|&i| list.at(i).get("id").num() == Some(want))
}

/// Follows numeric reply IDs, stopping at a missing parent, self-reference or 64 hops.
pub fn pull_thread_root(lines: &Json, mut index: usize) -> usize {
    for _ in 0..64 {
        match find_id(lines, lines.at(index).get("inReplyTo")) {
            Some(parent) if parent != index => index = parent,
            _ => break,
        }
    }
    index
}

/// Finds a root's submitted review by its numeric ID, excluding pending reviews.
pub fn pull_thread_review(lines: &Json, reviews: &Json, root: usize) -> Option<usize> {
    let review = find_id(reviews, lines.at(root).get("reviewId"))?;
    (!ieq(reviews.at(review).get("state").str(), Some("pending"))).then_some(review)
}

fn review_speaks(review: &Json) -> bool {
    let state = review.get("state").str();
    if ieq(state, Some("pending")) {
        return false;
    }
    if ieq(state, Some("approved")) || ieq(state, Some("changes_requested")) || ieq(state, Some("dismissed")) {
        return true;
    }
    review.get("body").str().is_some_and(|body| !visible_markdown(body).is_empty())
}

fn review_has_threads(lines: &Json, reviews: &Json, review: usize) -> bool {
    (0..feed_count(lines)).any(|i| pull_thread_root(lines, i) == i && pull_thread_review(lines, reviews, i) == Some(review))
}

/// Every conversation and line comment, plus each submitted review with a verdict or visible summary.
pub fn pull_conversation_count(comments: &Json, reviews: &Json, lines: &Json) -> usize {
    feed_count(comments) + feed_count(lines) + (0..feed_count(reviews)).filter(|&i| review_speaks(reviews.at(i))).count()
}

/// Comments, submitted reviews and orphan threads, oldest first with ties by feed then index.
pub fn pull_conversation_timeline(comments: &Json, reviews: &Json, lines: &Json) -> Vec<PullConversationEntry> {
    let mut entries = Vec::new();
    for i in 0..feed_count(comments) {
        entries.push(PullConversationEntry {
            feed: PullConversationFeed::Comments,
            i,
            at: pull_conversation_time(comments.at(i), "createdAt"),
        });
    }
    for i in 0..feed_count(reviews) {
        let review = reviews.at(i);
        if ieq(review.get("state").str(), Some("pending")) {
            continue;
        }
        if review_speaks(review) || review_has_threads(lines, reviews, i) {
            entries.push(PullConversationEntry {
                feed: PullConversationFeed::Reviews,
                i,
                at: pull_conversation_time(review, "submittedAt"),
            });
        }
    }
    for i in 0..feed_count(lines) {
        if pull_thread_root(lines, i) == i && pull_thread_review(lines, reviews, i).is_none() {
            entries.push(PullConversationEntry {
                feed: PullConversationFeed::ReviewComments,
                i,
                at: pull_conversation_time(lines.at(i), "createdAt"),
            });
        }
    }
    entries.sort_by_key(|e| (e.at, e.feed, e.i));
    entries
}
