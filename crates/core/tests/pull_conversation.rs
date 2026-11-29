//! Port of tests/core_pull_conversation_tests.c.

use briareus_core::Json;
use briareus_core::json::NULL;
use briareus_core::pull_conversation::{
    PullConversationFeed as Feed, pull_conversation_count, pull_conversation_time, pull_conversation_timeline, pull_thread_review,
    pull_thread_root,
};

fn j(text: &str) -> Json {
    Json::parse_str(text).unwrap()
}

#[test]
fn thread_roots() {
    let lines = j(concat!(
        "[{\"id\":10},{\"id\":11,\"inReplyTo\":10},{\"id\":12,\"inReplyTo\":11},",
        "{\"id\":13,\"inReplyTo\":99},{\"id\":14,\"inReplyTo\":14},{\"id\":15,\"inReplyTo\":\"10\"}]"
    ));
    assert_eq!(pull_thread_root(&lines, 0), 0);
    assert_eq!(pull_thread_root(&lines, 2), 0);
    assert_eq!(pull_thread_root(&lines, 3), 3);
    assert_eq!(pull_thread_root(&lines, 4), 4);
    assert_eq!(pull_thread_root(&lines, 5), 5);
    assert_eq!(pull_thread_root(&NULL, 0), 0);
}

#[test]
fn thread_hop_limit() {
    let cycle = j("[{\"id\":1,\"inReplyTo\":2},{\"id\":2,\"inReplyTo\":3},{\"id\":3,\"inReplyTo\":1}]");
    assert_eq!(pull_thread_root(&cycle, 0), 1);
    assert_eq!(pull_thread_root(&cycle, 1), 2);
    assert_eq!(pull_thread_root(&cycle, 2), 0);
    assert_eq!(pull_conversation_timeline(&NULL, &NULL, &cycle).len(), 0);
    assert_eq!(pull_conversation_count(&NULL, &NULL, &cycle), 3);
    let mut chain = Json::array();
    for i in 0..70 {
        let mut line = Json::object();
        line.set("id", i);
        if i < 69 {
            line.set("inReplyTo", i + 1);
        }
        chain.push(line);
    }
    assert_eq!(pull_thread_root(&chain, 0), 64);
    assert_eq!(pull_thread_root(&chain, 68), 69);
}

#[test]
fn review_association() {
    let reviews = j("[{\"id\":20,\"state\":\"COMMENTED\"},{\"id\":21,\"state\":\"PeNdInG\"}]");
    let lines = j(concat!(
        "[{\"id\":1,\"reviewId\":20},{\"id\":2,\"inReplyTo\":1,\"reviewId\":21},",
        "{\"id\":3,\"reviewId\":21},{\"id\":4,\"reviewId\":22},{\"id\":5,\"reviewId\":\"20\"}]"
    ));
    assert_eq!(pull_thread_review(&lines, &reviews, 0), Some(0));
    assert_eq!(pull_thread_review(&lines, &reviews, pull_thread_root(&lines, 1)), Some(0));
    assert_eq!(pull_thread_review(&lines, &reviews, 2), None);
    assert_eq!(pull_thread_review(&lines, &reviews, 3), None);
    assert_eq!(pull_thread_review(&lines, &reviews, 4), None);
    assert_eq!(pull_thread_review(&NULL, &reviews, 0), None);
}

#[test]
fn counts_visible_reviews() {
    let comments = j("[{},{}]");
    let lines = j("[{},{}]");
    let reviews = j(concat!(
        "[{\"state\":\"approved\"},{\"state\":\"CHANGES_REQUESTED\"},{\"state\":\"dismissed\"},",
        "{\"state\":\"pending\",\"body\":\"Hidden pending summary\"},{\"body\":\"Summary\"},",
        "{\"body\":\"  \\n\\t\"},{\"body\":\"<!-- internal -->\\n<badge>\"},",
        "{\"body\":\"<details>\\n<summary>Title</summary>\\nReview text\\n</details>\"},",
        "{\"body\":\"```html\\n<code>\\n```\"},{\"body\":7},{}]"
    ));
    assert_eq!(pull_conversation_count(&comments, &reviews, &lines), 10);
    assert_eq!(pull_conversation_count(&NULL, &reviews, &NULL), 6);
}

#[test]
fn timeline_groups_reviews_and_orphans() {
    let reviews = j(concat!(
        "[{\"id\":20,\"state\":\"commented\"},{\"id\":21,\"state\":\"pending\",\"body\":\"Summary\"},",
        "{\"id\":22,\"state\":\"approved\"},{\"id\":23,\"body\":\"<!-- hidden -->\"}]"
    ));
    let lines = j(concat!("[{\"id\":1,\"reviewId\":20},{\"id\":2,\"inReplyTo\":1},", "{\"id\":3,\"reviewId\":21},{\"id\":4,\"reviewId\":99}]"));
    let entries = pull_conversation_timeline(&NULL, &reviews, &lines);
    assert_eq!(entries.len(), 4);
    assert_eq!((entries[0].feed, entries[0].i), (Feed::Reviews, 0));
    assert_eq!((entries[1].feed, entries[1].i), (Feed::Reviews, 2));
    assert_eq!((entries[2].feed, entries[2].i), (Feed::ReviewComments, 2));
    assert_eq!((entries[3].feed, entries[3].i), (Feed::ReviewComments, 3));
    assert_eq!(pull_conversation_count(&NULL, &reviews, &lines), 5);
}

#[test]
fn timeline_chronology_and_ties() {
    let comments = j(concat!(
        "[{\"createdAt\":\"2026-10-14T12:00:00Z\"},{\"createdAt\":\"2026-10-14T12:00:00Z\"},",
        "{\"createdAt\":\"2026-10-14T12:01:00Z\"},{\"createdAt\":\"invalid\"}]"
    ));
    let reviews = j(concat!(
        "[{\"state\":\"approved\",\"submittedAt\":\"2026-10-14T12:00:00Z\"},",
        "{\"state\":\"approved\",\"submittedAt\":\"2026-10-14T11:59:00Z\"}]"
    ));
    let lines = j("[{\"createdAt\":\"2026-10-14T12:00:00Z\"}]");
    let e = pull_conversation_timeline(&comments, &reviews, &lines);
    assert_eq!(e.len(), 7);
    assert_eq!((e[0].feed, e[0].i, e[0].at), (Feed::Comments, 3, 0));
    assert_eq!((e[1].feed, e[1].i), (Feed::Reviews, 1));
    assert_eq!((e[2].feed, e[2].i), (Feed::Comments, 0));
    assert_eq!((e[3].feed, e[3].i), (Feed::Comments, 1));
    assert_eq!((e[4].feed, e[4].i), (Feed::Reviews, 0));
    assert_eq!((e[5].feed, e[5].i), (Feed::ReviewComments, 0));
    assert_eq!((e[6].feed, e[6].i), (Feed::Comments, 2));
    assert!(e[1].at < e[2].at);
    assert!(e[5].at < e[6].at);
}

#[test]
fn empty_and_malformed_feeds() {
    let object = j("{\"not\":\"a feed\"}");
    let malformed = j("[null,7,\"unknown\",{\"body\":false}]");
    assert_eq!(pull_conversation_timeline(&NULL, &object, &object).len(), 0);
    assert_eq!(pull_conversation_count(&object, &object, &NULL), 0);
    assert_eq!(pull_conversation_timeline(&NULL, &malformed, &NULL).len(), 0);
    assert_eq!(pull_conversation_count(&NULL, &malformed, &NULL), 0);
    assert_eq!(pull_conversation_time(&object, "createdAt"), 0);
    assert_eq!(pull_conversation_time(&NULL, "createdAt"), 0);
}
