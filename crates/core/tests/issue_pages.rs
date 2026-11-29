//! Port of tests/core_issue_pages_tests.c: the Issues tab's pages past the board (core/issue_pages.c): when Load more
//! is offered, where each page starts, and how the pages join the board's rows.

use briareus_core::Json;
use briareus_core::board::issue_summaries_parse;
use briareus_core::issue_pages::*;
use briareus_core::json::NULL;

fn rows(numbers: &[i32]) -> String {
    let rows: Vec<String> = numbers.iter().map(|n| format!("{{\"number\":{n},\"title\":\"Issue {n}\"}}")).collect();
    format!("[{}]", rows.join(","))
}
fn board(numbers: &[i32], truncated: bool, error: Option<&str>) -> Json {
    let mut s = format!("{{\"issues\":{},\"issuesTruncated\":{truncated}", rows(numbers));
    if let Some(error) = error {
        s.push_str(&format!(",\"issuesError\":\"{error}\""));
    }
    s.push('}');
    Json::parse_str(&s).unwrap()
}
fn page(numbers: &[i32], next: i32, truncated: bool) -> Json {
    let mut s = format!("{{\"repo\":\"o/r\",\"issues\":{}", rows(numbers));
    if next >= 0 {
        s.push_str(&format!(",\"nextOffset\":{next}"));
    } else {
        s.push_str(",\"nextOffset\":null");
    }
    if truncated {
        s.push_str(",\"issuesTruncated\":true");
    }
    s.push('}');
    Json::parse_str(&s).unwrap()
}
fn receive(p: &mut IssuePages, numbers: &[i32], next: i32) {
    assert!(issue_pages_receive(p, &page(numbers, next, false)));
}
fn range(from: i32, to: i32) -> Vec<i32> {
    (from..=to).collect()
}
fn offset_of(p: &IssuePages, b: &Json) -> i32 {
    issue_pages_query(p, "o/r", b).get("offset").int_or(-1)
}
/// The numbers the Issues tab lists for this board, the board's rows first.
fn check_listed(p: &IssuePages, b: &Json, expected: &[i32]) {
    let board_rows = issue_summaries_parse(b.get("issues"));
    let listed: Vec<i32> = issue_pages_listed(p, b, &board_rows).iter().map(|i| i.number).collect();
    assert_eq!(listed, expected);
}

#[test]
fn offered_only_when_the_board_stopped_short_and_could_read_issues() {
    let p = IssuePages::default();
    let some = [3, 2];
    let (cut, whole, refused) = (board(&some, true, None), board(&some, false, None), board(&[], true, Some("Resource not accessible")));
    assert!(issue_pages_can_load_more(&p, &cut, true));
    assert!(!issue_pages_can_load_more(&p, &whole, true));
    assert!(!issue_pages_can_load_more(&p, &refused, true));
    assert!(!issue_pages_can_load_more(&p, &NULL, true));
    // Only a whole board says an issue missing from it is gone.
    assert!(board_lists_every_issue(&whole));
    assert!(!board_lists_every_issue(&cut));
    assert!(!board_lists_every_issue(&refused));
    assert!(!board_lists_every_issue(&board(&[], false, Some("Resource not accessible"))));
}

#[test]
fn a_server_without_the_route_says_the_list_is_cut_instead() {
    let p = IssuePages::default();
    let (cut, whole) = (board(&[3, 2], true, None), board(&[3, 2], false, None));
    assert!(!issue_pages_can_load_more(&p, &cut, false));
    assert!(issue_pages_cut_short(&p, &cut, false));
    assert!(!issue_pages_cut_short(&p, &cut, true));
    assert!(!issue_pages_cut_short(&p, &whole, false));
}

#[test]
fn pages_that_end_with_nothing_new_leave_the_list_saying_it_is_cut() {
    let cut = board(&[3, 2], true, None);
    let mut p = IssuePages::default();
    receive(&mut p, &[2], -1);
    assert!(!issue_pages_can_load_more(&p, &cut, true));
    assert!(issue_pages_cut_short(&p, &cut, true));
    // Pages that added issues read to the end: nothing is cut.
    let mut read = IssuePages::default();
    receive(&mut read, &[1], -1);
    assert!(!issue_pages_cut_short(&read, &cut, true));
}

#[test]
fn a_mirror_that_stopped_short_leaves_the_list_saying_it_is_cut() {
    let cut = board(&[3, 2], true, None);
    let mut p = IssuePages::default();
    assert!(issue_pages_receive(&mut p, &page(&[1], -1, true)));
    assert!(!issue_pages_can_load_more(&p, &cut, true));
    assert!(issue_pages_cut_short(&p, &cut, true));
}

#[test]
fn first_page_starts_after_the_board_then_follows_next_offset() {
    let b = board(&[9, 8, 7], true, None);
    let mut p = IssuePages::default();
    let q = issue_pages_query(&p, "o/r", &b);
    assert_eq!(q.get("repo").str(), Some("o/r"));
    assert_eq!(q.get("offset").int_or(-1), 0);
    assert_eq!(q.get("limit").int_or(-1), 50);
    receive(&mut p, &[6, 5], 53);
    assert_eq!(offset_of(&p, &b), 43);
    assert!(issue_pages_can_load_more(&p, &b, true));
}

#[test]
fn the_next_page_reaches_only_the_overlap_inside_the_boards_rows() {
    let mut p = IssuePages::default();
    receive(&mut p, &[7], 30);
    // A newer board lists more than the page said to skip.
    let newer = board(&range(1, 50), true, None);
    assert_eq!(offset_of(&p, &newer), 40);
    issue_pages_clear(&mut p);
    assert_eq!(offset_of(&p, &board(&[9, 8], true, None)), 0);
}

#[test]
fn an_issue_a_newer_board_pushes_past_its_edge_stays_listed() {
    // The board lists 2...101; the first page reaches back over its last rows.
    let first = board(&range(2, 101), true, None);
    let mut p = IssuePages::default();
    assert_eq!(offset_of(&p, &first), 90);
    receive(&mut p, &range(92, 141), 140);
    // A new issue 1 pushes 101 off a fresh board, which the pages are not reset for.
    let newer = board(&range(1, 100), true, None);
    check_listed(&p, &newer, &range(1, 141));
    assert_eq!(offset_of(&p, &newer), 130);
}

#[test]
fn keeps_each_issue_once_and_ends_with_the_last_page() {
    let b = board(&[9, 8], true, None);
    let mut p = IssuePages::default();
    // The list moved: 8 is on the board and 6 came back on the second page.
    receive(&mut p, &[8, 7, 6], 5);
    receive(&mut p, &[6, 5], -1);
    assert_eq!(p.issues.len(), 4);
    for (i, issue) in p.issues.iter().enumerate() {
        assert_eq!(issue.number, 8 - i as i32);
    }
    check_listed(&p, &b, &[9, 8, 7, 6, 5]);
    assert!(p.ended);
    assert!(!issue_pages_can_load_more(&p, &b, true));
}

#[test]
fn lists_the_boards_issues_then_those_read_past_them() {
    let (b, newer, whole) = (board(&[9, 8], true, None), board(&[7, 9, 8], true, None), board(&[9, 8], false, None));
    let mut p = IssuePages::default();
    receive(&mut p, &[7, 6], 4);
    check_listed(&p, &b, &[9, 8, 7, 6]);
    // A newer board listing 7 itself keeps it in the board's place.
    check_listed(&p, &newer, &[7, 9, 8, 6]);
    // A board no longer cut short lists every open issue itself.
    check_listed(&p, &whole, &[9, 8]);
}

#[test]
fn an_issue_closed_from_a_loaded_page_is_no_longer_listed() {
    let cut = board(&[3, 2], true, None);
    let mut p = IssuePages::default();
    receive(&mut p, &[5, 4], 60);
    issue_pages_drop(&mut p, 5);
    check_listed(&p, &cut, &[3, 2, 4]);
    issue_pages_drop(&mut p, 42);
    assert_eq!(p.issues.len(), 1);
}

#[test]
fn a_failed_page_is_read_again_from_the_same_offset() {
    let (b, whole) = (board(&[9], true, None), board(&[9], false, None));
    let mut p = IssuePages::default();
    receive(&mut p, &[8], 60);
    issue_pages_fail(&mut p, "offline");
    assert_eq!(p.error.as_deref(), Some("offline"));
    assert!(issue_pages_retries(&p));
    assert!(issue_pages_can_load_more(&p, &b, true));
    assert_eq!(offset_of(&p, &b), 50);
    // The error shows only while Load more can read it again.
    assert_eq!(issue_pages_retry_error(&p, &b, true), Some("offline"));
    assert!(issue_pages_retry_error(&p, &whole, true).is_none());
    assert!(issue_pages_retry_error(&p, &b, false).is_none());
    issue_pages_reading(&mut p);
    assert!(p.error.is_none());
    assert!(!issue_pages_retries(&p));
}

#[test]
fn reads_a_page_answer_and_refuses_one_that_is_not() {
    let mut p = IssuePages::default();
    let j = Json::parse_str("{\"repo\":\"o/r\",\"issues\":[{\"number\":4},{\"number\":3},{\"number\":0},{\"title\":\"No number\"}],\"total\":120,\"nextOffset\":null}").unwrap();
    assert!(issue_pages_receive(&mut p, &j));
    assert_eq!(p.issues.len(), 2);
    assert!(p.ended);
    assert!(!p.mirror_cut);
    assert_eq!(p.issues[0].title, "Issue #4");
    issue_pages_clear(&mut p);
    assert!(issue_pages_receive(&mut p, &Json::parse_str("{\"issues\":[],\"nextOffset\":150}").unwrap()));
    assert!(!p.ended);
    assert_eq!(p.next_offset, 150);
    // Not a page: nothing changes and the read is reported as failed.
    for bad in ["{}", "{\"issues\":{}}", "{\"issues\":[],\"nextOffset\":\"next\"}", "{\"issues\":[],\"nextOffset\":-5}", "[]"] {
        assert!(!issue_pages_receive(&mut p, &Json::parse_str(bad).unwrap()));
        assert_eq!(p.next_offset, 150);
        assert!(!p.ended);
    }
    assert!(!issue_pages_receive(&mut p, &NULL));
    issue_pages_clear(&mut p);
    assert!(p.issues.is_empty());
    assert!(!p.answered);
}
