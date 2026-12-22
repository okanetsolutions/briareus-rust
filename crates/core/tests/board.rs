//! Port of tests/core_board_tests.c: labels, links, pull request and issue rows, filters, errands, merge warnings,
//! reviews, stacks, ▶ Run, the Projects board and edits. The board cases of tests/core_tests.c close the file.
//!
//! The C's `*_free(NULL)`, post-free field checks and copy-independence pointer checks have no counterpart in Rust:
//! values own their data and `Clone` copies it.

use briareus_core::Json;
use briareus_core::board::*;
use briareus_core::json::NULL;

fn j(text: &str) -> Json {
    Json::parse_str(text).unwrap_or_else(|| panic!("bad JSON: {text}"))
}
fn pull_of(text: &str) -> Option<PullSummary> {
    pull_summary_parse(&j(text))
}
fn issue_of(text: &str) -> Option<IssueSummary> {
    issue_summary_parse(&j(text))
}
fn link_of(text: &str) -> Option<BoardLink> {
    board_link_parse(&j(text))
}
fn label_of(text: &str) -> Option<PullLabel> {
    pull_label_parse(&j(text))
}
fn rgb_of(color: Option<&str>) -> Option<[i32; 3]> {
    pull_label_rgb(&PullLabel { name: "x".into(), color: color.map(str::to_string) })
}

// MARK: - Labels

#[test]
fn labels_read_from_an_object_or_a_bare_name() {
    let l = label_of("{\"name\":\"bug\",\"color\":\"d73a4a\"}").unwrap();
    assert_eq!(l.name, "bug");
    assert_eq!(l.color.as_deref(), Some("d73a4a"));
    let l = label_of("\"backend\"").unwrap();
    assert_eq!(l.name, "backend");
    assert!(l.color.is_none());
    assert!(label_of("{\"name\":\"x\",\"color\":7}").unwrap().color.is_none());
    assert!(label_of("{\"color\":\"ffffff\"}").is_none());
    assert!(label_of("{\"name\":\"\"}").is_none());
    assert!(label_of("\"\"").is_none());
    assert!(label_of("{\"name\":3}").is_none());
    assert!(label_of("12").is_none());
    assert!(label_of("null").is_none());
    assert!(pull_label_parse(&NULL).is_none());
}

#[test]
fn label_colours_read_as_six_hex_digits() {
    assert_eq!(rgb_of(Some("d93f0b")), Some([0xd9, 0x3f, 0x0b]));
    assert_eq!(rgb_of(Some("D93F0B")), Some([0xd9, 0x3f, 0x0b]));
    assert_eq!(rgb_of(Some("000000")), Some([0, 0, 0]));
    assert_eq!(rgb_of(Some("ffffff")), Some([255, 255, 255]));
    assert_eq!(rgb_of(Some("0a0B0c")), Some([10, 11, 12]));
    // GitHub sends its colours bare; anything else is not read.
    for bad in ["#d93f0b", "fff", "#fff", "gggggg", "12345z", "d93f0b0", "d93f0", "", " d93f0"] {
        assert!(rgb_of(Some(bad)).is_none(), "{bad}");
    }
    assert!(rgb_of(None).is_none());
}

// MARK: - Links

#[test]
fn board_links_need_a_number_and_default_their_title() {
    let l = link_of(concat!(
        "{\"number\":4,\"title\":\"Login\",\"url\":\"https://github.com/o/r/issues/4\",\"repo\":\"o/r\",\"draft\":true,",
        "\"state\":\"open\",\"stateReason\":null,\"labels\":[{\"name\":\"bug\"},\"ui\",{\"color\":\"fff\"}]}"
    ))
    .unwrap();
    assert_eq!(l.number, 4);
    assert_eq!(l.title, "Login");
    assert_eq!(l.url.as_deref(), Some("https://github.com/o/r/issues/4"));
    assert_eq!(l.repo.as_deref(), Some("o/r"));
    assert!(l.draft);
    assert_eq!(l.state.as_deref(), Some("open"));
    assert!(l.state_reason.is_none());
    assert_eq!(l.labels.len(), 2);
    assert_eq!(l.labels[0].name, "bug");
    assert_eq!(l.labels[1].name, "ui");
    let l = link_of("{\"number\":9}").unwrap();
    assert_eq!(l.title, "#9");
    assert!(l.url.is_none() && l.repo.is_none() && l.state.is_none() && !l.draft && l.labels.is_empty());
    let l = link_of("{\"number\":9,\"draft\":\"true\",\"title\":5}").unwrap();
    assert!(!l.draft);
    assert_eq!(l.title, "#9");
    assert!(link_of("{\"title\":\"No number\"}").is_none());
    assert!(link_of("{\"number\":\"4\"}").is_none());
    assert!(link_of("[]").is_none());
    assert!(board_link_parse(&NULL).is_none());
}

#[test]
fn board_links_name_their_repository_only_when_foreign() {
    // The C's NULL repository reads as "".
    let l = link_of("{\"number\":3,\"repo\":\"acme/other\"}").unwrap();
    assert!(board_link_is_foreign(&l, "o/r"));
    assert_eq!(board_link_reference(&l, "o/r"), "acme/other#3");
    assert!(!board_link_is_foreign(&l, "Acme/Other"));
    assert_eq!(board_link_reference(&l, "ACME/OTHER"), "#3");
    assert!(board_link_is_foreign(&l, ""));
    assert_eq!(board_link_reference(&l, ""), "acme/other#3");
    // A link that names no repository is this one's.
    let l = link_of("{\"number\":3}").unwrap();
    assert!(!board_link_is_foreign(&l, "o/r"));
    assert!(!board_link_is_foreign(&l, ""));
    assert_eq!(board_link_reference(&l, "o/r"), "#3");
}

#[test]
fn board_links_are_not_planned_only_when_closed_as_such() {
    let cases = [
        ("{\"number\":1,\"state\":\"closed\",\"stateReason\":\"not_planned\"}", true),
        ("{\"number\":1,\"state\":\"closed\",\"stateReason\":\"completed\"}", false),
        ("{\"number\":1,\"state\":\"closed\"}", false),
        ("{\"number\":1,\"state\":\"open\",\"stateReason\":\"not_planned\"}", false),
        ("{\"number\":1,\"stateReason\":\"not_planned\"}", false),
        ("{\"number\":1,\"state\":\"CLOSED\",\"stateReason\":\"NOT_PLANNED\"}", false),
    ];
    for (text, expected) in cases {
        assert_eq!(board_link_not_planned(&link_of(text).unwrap()), expected, "{text}");
    }
}

#[test]
fn board_link_copies_are_independent() {
    let from = link_of(concat!(
        "{\"number\":5,\"title\":\"T\",\"url\":\"https://x\",\"repo\":\"a/b\",\"draft\":true,\"state\":\"closed\",\"stateReason\":\"not_planned\",",
        "\"labels\":[{\"name\":\"bug\",\"color\":\"ff0000\"}]}"
    ))
    .unwrap();
    let into = from.clone();
    drop(from);
    assert_eq!(into.number, 5);
    assert_eq!(into.title, "T");
    assert_eq!(into.url.as_deref(), Some("https://x"));
    assert_eq!(into.repo.as_deref(), Some("a/b"));
    assert!(into.draft);
    assert!(board_link_not_planned(&into));
    assert_eq!(into.labels.len(), 1);
    assert_eq!(into.labels[0].name, "bug");
    assert_eq!(into.labels[0].color.as_deref(), Some("ff0000"));
    let into = link_of("{\"number\":6}").unwrap().clone();
    assert_eq!(into.title, "#6");
    assert!(into.url.is_none() && into.repo.is_none() && into.state.is_none() && into.state_reason.is_none() && into.labels.is_empty());
}

// MARK: - Pull requests

#[test]
fn pull_summaries_read_every_field() {
    let p = pull_of(concat!(
        "{\"number\":7,\"title\":\"Add invoices\",\"url\":\"https://github.com/o/r/pull/7\",\"branch\":\"feat/x\",\"baseBranch\":\"main\",\"draft\":true,",
        "\"author\":\"Ana\",\"assignees\":[\"ana\",3,\"luis\"],",
        "\"reviewers\":[{\"user\":\"luis\",\"state\":\"APPROVED\"},{\"state\":\"approved\"},{\"user\":\"bo\"},\"x\"],",
        "\"labels\":[{\"name\":\"bug\",\"color\":\"d73a4a\"},\"ui\",{}],",
        "\"issues\":[{\"number\":3,\"repo\":\"o/r\"},{\"title\":\"none\"}],",
        "\"mergeable\":\"mergeable\",\"checks\":\"success\",\"reviewDecision\":\"APPROVED\",\"recommended\":\"run\",",
        "\"updatedAt\":\"2026-09-28T15:55:49Z\"}"
    ))
    .unwrap();
    assert_eq!(p.number, 7);
    assert_eq!(p.title, "Add invoices");
    assert_eq!(p.url.as_deref(), Some("https://github.com/o/r/pull/7"));
    assert_eq!(p.branch, "feat/x");
    assert_eq!(p.base_branch, "main");
    assert!(p.draft);
    assert_eq!(p.author.as_deref(), Some("Ana"));
    assert_eq!(p.assignees, ["ana", "luis"]);
    assert_eq!(p.reviewers.len(), 2);
    assert_eq!(p.reviewers[0].user, "luis");
    assert_eq!(p.reviewers[0].state, "APPROVED");
    assert_eq!(p.reviewers[1].user, "bo");
    assert_eq!(p.reviewers[1].state, "");
    assert_eq!(p.labels.len(), 2);
    assert_eq!(p.labels[1].name, "ui");
    assert_eq!(p.issues.len(), 1);
    assert_eq!(p.issues[0].number, 3);
    assert_eq!(p.mergeable, "mergeable");
    assert_eq!(p.checks.as_deref(), Some("success"));
    assert_eq!(p.review_decision.as_deref(), Some("APPROVED"));
    assert_eq!(p.recommended.as_deref(), Some("run"));
    assert!(p.updated_at.is_some());
    assert_eq!(p.raw.get("number").num_or(0.0), 7.0);
    assert_eq!(p.raw.get("title").str(), Some("Add invoices"));
}

#[test]
fn pull_summaries_default_what_the_server_left_out() {
    let p = pull_of("{\"number\":12}").unwrap();
    assert_eq!(p.title, "Pull request #12");
    assert!(p.url.is_none() && p.author.is_none() && p.checks.is_none() && p.review_decision.is_none() && p.recommended.is_none());
    // Branches are never absent, and GitHub's merge answer is unknown until it says.
    assert_eq!(p.branch, "");
    assert_eq!(p.base_branch, "");
    assert_eq!(p.mergeable, "unknown");
    assert!(!p.draft && p.updated_at.is_none());
    assert!(p.assignees.is_empty() && p.reviewers.is_empty() && p.labels.is_empty() && p.issues.is_empty());
    assert!(!pull_conflicting(&p) && !pull_has_conflicts(&p) && !pull_checks_failed(&p) && !pull_awaits_feedback(&p));
    let p = pull_of(
        "{\"number\":12,\"title\":null,\"branch\":4,\"draft\":\"true\",\"mergeable\":false,\"updatedAt\":\"yesterday\",\"reviewers\":{\"user\":\"x\"}}",
    )
    .unwrap();
    assert_eq!(p.title, "Pull request #12");
    assert_eq!(p.branch, "");
    assert!(!p.draft);
    assert_eq!(p.mergeable, "unknown");
    assert!(p.updated_at.is_none());
    assert!(p.reviewers.is_empty());
    assert_eq!(pull_of("{\"number\":7.9}").unwrap().number, 7);
}

#[test]
fn pull_summaries_without_a_positive_number_are_rejected() {
    for bad in ["{\"title\":\"x\"}", "{\"number\":0}", "{\"number\":-3}", "{\"number\":\"7\"}", "{\"number\":null}", "[7]"] {
        assert!(pull_of(bad).is_none(), "{bad}");
    }
    assert!(pull_summary_parse(&NULL).is_none());
}

#[test]
fn pull_summary_lists_keep_only_valid_rows() {
    let p = pull_summaries_parse(&j("[{\"number\":1},{\"number\":0},\"x\",null,{\"title\":\"t\"},{\"number\":2},3]"));
    assert_eq!(p.iter().map(|p| p.number).collect::<Vec<_>>(), [1, 2]);
    assert!(pull_summaries_parse(&j("[]")).is_empty());
    assert!(pull_summaries_parse(&j("{\"number\":1}")).is_empty());
    assert!(pull_summaries_parse(&NULL).is_empty());
}

#[test]
fn pull_summary_copies_are_independent() {
    let from = pull_of(concat!(
        "{\"number\":7,\"title\":\"T\",\"branch\":\"b\",\"baseBranch\":\"main\",\"author\":\"ana\",\"assignees\":[\"x\"],",
        "\"reviewers\":[{\"user\":\"luis\",\"state\":\"approved\"}],\"labels\":[{\"name\":\"has-conflicts\"}],",
        "\"issues\":[{\"number\":3}],\"mergeable\":\"conflicting\",\"checks\":\"error\",\"draft\":true}"
    ))
    .unwrap();
    let into = from.clone();
    drop(from);
    assert_eq!(into.number, 7);
    assert_eq!(into.title, "T");
    assert_eq!(into.branch, "b");
    assert_eq!(into.base_branch, "main");
    assert_eq!(into.author.as_deref(), Some("ana"));
    assert!(into.draft);
    assert_eq!(into.assignees.len(), 1);
    assert_eq!(into.reviewers.len(), 1);
    assert_eq!(into.reviewers[0].user, "luis");
    assert_eq!(into.labels.len(), 1);
    assert_eq!(into.issues.len(), 1);
    assert!(pull_conflicting(&into) && pull_has_conflicts(&into) && pull_checks_failed(&into));
    assert_eq!(into.raw.get("branch").str(), Some("b"));
}

#[test]
fn pull_predicates_read_mergeable_checks_and_labels() {
    let cases = [
        ("{\"number\":1,\"mergeable\":\"conflicting\"}", true, true, false, false),
        ("{\"number\":1,\"mergeable\":\"CONFLICTING\"}", false, false, false, false),
        ("{\"number\":1,\"mergeable\":\"mergeable\"}", false, false, false, false),
        ("{\"number\":1,\"mergeable\":\"unknown\",\"labels\":[\"HAS-CONFLICTS\"]}", false, true, false, false),
        ("{\"number\":1,\"labels\":[{\"name\":\"has-conflicts-maybe\"}]}", false, false, false, false),
        ("{\"number\":1,\"checks\":\"failure\"}", false, false, true, false),
        ("{\"number\":1,\"checks\":\"error\"}", false, false, true, false),
        ("{\"number\":1,\"checks\":\"pending\"}", false, false, false, false),
        ("{\"number\":1,\"checks\":\"expected\"}", false, false, false, false),
        ("{\"number\":1,\"checks\":\"success\"}", false, false, false, false),
        ("{\"number\":1,\"checks\":\"FAILURE\"}", false, false, false, false),
        ("{\"number\":1,\"labels\":[\"Feedback-Given\"]}", false, false, false, true),
        ("{\"number\":1,\"labels\":[\"feedback\"]}", false, false, false, false),
    ];
    for (text, conflicting, conflicts, failed, feedback) in cases {
        let p = pull_of(text).unwrap();
        assert_eq!(pull_conflicting(&p), conflicting, "{text}");
        assert_eq!(pull_has_conflicts(&p), conflicts, "{text}");
        assert_eq!(pull_checks_failed(&p), failed, "{text}");
        assert_eq!(pull_awaits_feedback(&p), feedback, "{text}");
    }
}

// MARK: - Issues

#[test]
fn issue_summaries_read_every_field() {
    let i = issue_of(concat!(
        "{\"number\":20,\"title\":\"Child\",\"url\":\"https://github.com/o/r/issues/20\",\"author\":\"ana\",\"milestone\":\"v2\",",
        "\"assignees\":[\"luis\"],\"labels\":[\"bug\"],\"comments\":4,\"updatedAt\":\"2026-09-28T15:55:49Z\",",
        "\"parent\":{\"number\":21,\"title\":\"Epic\",\"repo\":\"o/r\"},\"subIssues\":{\"total\":2,\"completed\":1},",
        "\"pulls\":[{\"number\":8,\"draft\":true},{\"title\":\"no number\"}]}"
    ))
    .unwrap();
    assert_eq!(i.number, 20);
    assert_eq!(i.title, "Child");
    assert_eq!(i.url.as_deref(), Some("https://github.com/o/r/issues/20"));
    assert_eq!(i.author.as_deref(), Some("ana"));
    assert_eq!(i.milestone.as_deref(), Some("v2"));
    assert_eq!(i.assignees.len(), 1);
    assert_eq!(i.labels.len(), 1);
    assert_eq!(i.comments, 4);
    assert!(i.updated_at.is_some());
    assert!(i.created_at.is_none());
    let parent = i.parent.as_ref().unwrap();
    assert_eq!(parent.number, 21);
    assert_eq!(parent.title, "Epic");
    assert_eq!(i.sub_issues, 2);
    assert_eq!(i.sub_issues_done, 1);
    assert!(issue_is_epic(&i));
    assert_eq!(i.pulls.len(), 1);
    assert!(i.pulls[0].draft);
}

#[test]
fn issue_summaries_read_when_they_were_opened() {
    let i = issue_of("{\"number\":3,\"createdAt\":\"2026-09-28T15:55:49Z\",\"updatedAt\":\"2026-09-30T10:00:00Z\"}").unwrap();
    assert!(i.created_at.unwrap() < i.updated_at.unwrap());
    assert!(issue_of("{\"number\":3,\"createdAt\":\"yesterday\"}").unwrap().created_at.is_none());
}

#[test]
fn issue_open_sub_issues_are_the_epics_children_here() {
    let issues = issue_summaries_parse(&j(concat!(
        "[{\"number\":1,\"subIssues\":{\"total\":4,\"completed\":1}},",
        "{\"number\":2,\"parent\":{\"number\":1,\"repo\":\"o/r\"}},",
        "{\"number\":3,\"parent\":{\"number\":9}},",
        "{\"number\":4,\"parent\":{\"number\":1,\"repo\":\"other/repo\"}},",
        "{\"number\":5,\"parent\":{\"number\":1}}]"
    )));
    assert_eq!(issues.len(), 5);
    let subs = issue_open_sub_issues(&issues, 1, "o/r");
    // #4 has a parent numbered 1 in another repository, which is not this epic.
    assert_eq!(subs.iter().map(|&i| issues[i].number).collect::<Vec<_>>(), [2, 5]);
    assert!(issue_open_sub_issues(&issues, 2, "o/r").is_empty());
    assert!(issue_open_sub_issues(&[], 1, "o/r").is_empty());
    assert!(std::ptr::eq(issues_find(&issues, 3).unwrap(), &issues[2]));
    assert!(issues_find(&issues, 7).is_none());
}

#[test]
fn pulls_find_by_number() {
    let pulls = pull_summaries_parse(&j("[{\"number\":8,\"title\":\"a\"},{\"number\":9,\"title\":\"b\"}]"));
    assert!(std::ptr::eq(pulls_find(&pulls, 9).unwrap(), &pulls[1]));
    assert!(pulls_find(&pulls, 4).is_none());
    assert!(pulls_find(&[], 9).is_none());
}

#[test]
fn issue_summaries_default_what_the_server_left_out() {
    let i = issue_of("{\"number\":5}").unwrap();
    assert_eq!(i.title, "Issue #5");
    assert!(i.url.is_none() && i.author.is_none() && i.milestone.is_none());
    assert!(i.comments == 0 && i.updated_at.is_none() && i.parent.is_none() && i.sub_issues == 0 && i.sub_issues_done == 0);
    assert!(i.assignees.is_empty() && i.labels.is_empty() && i.pulls.is_empty() && !issue_is_epic(&i));
    // A parent without a number is no parent; counts of the wrong type read as none.
    let i = issue_of("{\"number\":5,\"parent\":{\"title\":\"Epic\"},\"comments\":\"4\",\"subIssues\":{\"total\":\"3\"}}").unwrap();
    assert!(i.parent.is_none() && i.comments == 0 && i.sub_issues == 0);
    let i = issue_of("{\"number\":5,\"parent\":null,\"subIssues\":{\"total\":0,\"completed\":0}}").unwrap();
    assert!(i.parent.is_none() && !issue_is_epic(&i));
    assert_eq!(issue_of("{\"number\":5,\"parent\":{\"number\":6}}").unwrap().parent.unwrap().title, "#6");
    for bad in ["{\"title\":\"x\"}", "{\"number\":0}", "{\"number\":-1}", "{\"number\":\"5\"}"] {
        assert!(issue_of(bad).is_none(), "{bad}");
    }
    let list = issue_summaries_parse(&j("[{\"number\":1},{\"number\":0},\"x\",{\"number\":2}]"));
    assert_eq!(list.len(), 2);
    assert_eq!(list[1].number, 2);
    assert!(issue_summaries_parse(&NULL).is_empty());
}

fn nested_text(json: &str, repo: &str) -> String {
    let issues = issue_summaries_parse(&j(json));
    let rows = issues_nested(&issues, repo);
    let mut s = rows.iter().map(|r| format!("{}:{}", issues[r.index].number, r.depth)).collect::<Vec<_>>().join(",");
    if rows.len() != issues.len() {
        s.push_str(&format!(" ({} rows for {} issues)", rows.len(), issues.len()));
    }
    s
}

#[test]
fn issues_nest_depth_first_under_epics_on_the_list() {
    // Children listed before their epic still follow it, in list order, however deep.
    assert_eq!(
        nested_text(
            concat!(
                "[{\"number\":3,\"parent\":{\"number\":2}},{\"number\":4,\"parent\":{\"number\":1}},{\"number\":1},",
                "{\"number\":2,\"parent\":{\"number\":1}},{\"number\":5}]"
            ),
            "o/r"
        ),
        "1:0,4:1,2:1,3:2,5:0"
    );
    // The parent named in this repository's other case is still this one's.
    assert_eq!(nested_text("[{\"number\":1},{\"number\":2,\"parent\":{\"number\":1,\"repo\":\"O/R\"}}]", "o/r"), "1:0,2:1");
    // A parent elsewhere, one not on the list, and an issue its own parent stay flat.
    assert_eq!(
        nested_text(
            concat!(
                "[{\"number\":1},{\"number\":2,\"parent\":{\"number\":1,\"repo\":\"acme/other\"}},",
                "{\"number\":3,\"parent\":{\"number\":99}},{\"number\":4,\"parent\":{\"number\":4}}]"
            ),
            "o/r"
        ),
        "1:0,2:0,3:0,4:0"
    );
    assert_eq!(nested_text("[]", "o/r"), "");
}

#[test]
fn issues_in_a_cycle_are_each_drawn_once() {
    assert_eq!(
        nested_text("[{\"number\":1,\"parent\":{\"number\":3}},{\"number\":2,\"parent\":{\"number\":1}},{\"number\":3,\"parent\":{\"number\":2}}]", "o/r"),
        "1:0,2:1,3:2"
    );
    assert_eq!(
        nested_text(
            concat!(
                "[{\"number\":9},{\"number\":1,\"parent\":{\"number\":2}},{\"number\":2,\"parent\":{\"number\":1}},",
                "{\"number\":5,\"parent\":{\"number\":2}}]"
            ),
            "o/r"
        ),
        "9:0,1:0,2:1,5:2"
    );
}

fn check_folded(text: &str, repo: &str, folds: &IssueFolds, expected: &str) {
    let issues = issue_summaries_parse(&j(text));
    let mut rows = issues_nested(&issues, repo);
    let n = issues_folded(&mut rows, &issues, folds);
    assert_eq!(n, rows.len());
    let out = rows.iter().map(|r| format!("{}:{}:{}", issues[r.index].number, r.depth, r.children)).collect::<Vec<_>>().join(",");
    assert_eq!(out, expected);
}

#[test]
fn epic_folds_preserve_nested_choices() {
    let tree = concat!(
        "[{\"number\":1},{\"number\":2,\"parent\":{\"number\":1}},{\"number\":3,\"parent\":{\"number\":2}},",
        "{\"number\":4,\"parent\":{\"number\":1}},{\"number\":5},{\"number\":6,\"parent\":{\"number\":5}}]"
    );
    let mut f = IssueFolds::default();
    check_folded(tree, "o/r", &f, "1:0:2,2:1:1,3:2:0,4:1:0,5:0:1,6:1:0");
    issue_folds_toggle(&mut f, 2);
    issue_folds_toggle(&mut f, 1);
    check_folded(tree, "o/r", &f, "1:0:2,5:0:1,6:1:0");
    issue_folds_toggle(&mut f, 1);
    check_folded(tree, "o/r", &f, "1:0:2,2:1:1,4:1:0,5:0:1,6:1:0");
    issue_folds_toggle(&mut f, 5);
    check_folded(tree, "o/r", &f, "1:0:2,2:1:1,4:1:0,5:0:1");
    issue_folds_toggle(&mut f, 2);
    issue_folds_toggle(&mut f, 5);
    issue_folds_toggle(&mut f, 3);
    issue_folds_toggle(&mut f, 99);
    check_folded(tree, "o/r", &f, "1:0:2,2:1:1,3:2:0,4:1:0,5:0:1,6:1:0");
    assert!(issue_folds_contains(&f, 3) && issue_folds_contains(&f, 99) && !issue_folds_contains(&f, 1));
}

#[test]
fn epic_folds_missing_foreign_and_cyclic_parents() {
    let mut f = IssueFolds::default();
    issue_folds_toggle(&mut f, 1);
    // The filtered list has no parent 1: matching descendants and standalone rows stay visible, with fresh depths.
    check_folded("[{\"number\":3,\"parent\":{\"number\":2}},{\"number\":2,\"parent\":{\"number\":1}},{\"number\":7}]", "o/r", &f, "2:0:1,3:1:0,7:0:0");
    check_folded(
        "[{\"number\":1,\"subIssues\":{\"total\":10}},{\"number\":2,\"parent\":{\"number\":1,\"repo\":\"other/repo\"}}]",
        "o/r",
        &f,
        "1:0:0,2:0:0",
    );
    check_folded("[{\"number\":1},{\"number\":2,\"parent\":{\"number\":1,\"repo\":\"O/R\"}}]", "o/r", &f, "1:0:1");
    check_folded(
        "[{\"number\":9},{\"number\":1,\"parent\":{\"number\":2}},{\"number\":2,\"parent\":{\"number\":1}},{\"number\":5,\"parent\":{\"number\":2}}]",
        "o/r",
        &f,
        "9:0:0,1:0:1",
    );
    issue_folds_toggle(&mut f, 1);
    check_folded("[{\"number\":1,\"parent\":{\"number\":2}},{\"number\":2,\"parent\":{\"number\":1}}]", "o/r", &f, "1:0:1,2:1:0");
    check_folded("[]", "o/r", &f, "");
}

#[test]
fn issue_prompts_name_the_issue_its_epic_and_how_to_close_it() {
    let p = issue_prompt(&issue_of("{\"number\":20,\"title\":\"Child\"}").unwrap(), "o/r");
    assert!(p.starts_with("Issue #20: Child\n\n"));
    assert!(p.contains("Read o/r issue #20 in full"));
    assert!(p.contains("`gh issue view 20 --repo o/r --comments`"));
    assert!(!p.contains("sub-issue"));
    assert!(p.contains("this session\u{2019}s own branch"));
    assert!(p.contains("`Closes #20`"));
    assert!(p.ends_with("say what is missing and stop rather than guessing at it."));
    assert!(issue_prompt(&issue_of("{\"number\":5}").unwrap(), "o/r").starts_with("Issue #5: Issue #5\n"));
    // An epic named without a repository, or in this one's other case, is read here.
    let p = issue_prompt(&issue_of("{\"number\":20,\"title\":\"Child\",\"parent\":{\"number\":21}}").unwrap(), "o/r");
    assert!(p.contains("It is a sub-issue of o/r#21 (#21). Read that epic too"));
    let p = issue_prompt(&issue_of("{\"number\":20,\"title\":\"Child\",\"parent\":{\"number\":21,\"title\":\"Epic\",\"repo\":\"O/R\"}}").unwrap(), "o/r");
    assert!(p.contains("sub-issue of o/r#21 (Epic)"));
    let p = issue_prompt(
        &issue_of("{\"number\":20,\"title\":\"Child\",\"parent\":{\"number\":21,\"title\":\"Theirs\",\"repo\":\"acme/other\"}}").unwrap(),
        "o/r",
    );
    assert!(p.contains("sub-issue of acme/other#21 (Theirs)"));
    assert!(p.contains("`Closes #20`"));
}

// MARK: - Rows and filters

#[test]
fn board_rows_carry_what_the_pickers_filter_on() {
    let p = pull_of("{\"number\":1,\"author\":\"ana\",\"reviewers\":[{\"user\":\"luis\"}],\"labels\":[\"bug\",\"ui\"]}").unwrap();
    let r = pull_board_row(&p);
    assert_eq!(r.author, p.author.as_deref());
    assert!(std::ptr::eq(r.reviewers, p.reviewers.as_slice()) && r.reviewers.len() == 1);
    assert!(std::ptr::eq(r.labels, p.labels.as_slice()) && r.labels.len() == 2);
    let i = issue_of("{\"number\":2,\"author\":\"bo\",\"assignees\":[\"x\"],\"labels\":[\"bug\"]}").unwrap();
    let r = issue_board_row(&i);
    assert_eq!(r.author, i.author.as_deref());
    assert!(r.reviewers.is_empty());
    assert!(std::ptr::eq(r.labels, i.labels.as_slice()) && r.labels.len() == 1);
    assert!(std::ptr::eq(r.assignees, i.assignees.as_slice()) && r.assignees.len() == 1);
}

#[test]
fn board_filters_keep_their_picks_folded() {
    let mut f = BoardFilter::default();
    assert_eq!(f.author, "");
    assert_eq!(f.reviewer, "");
    assert_eq!(f.label, "");
    assert!(!board_filter_is_on(&f));
    board_filter_set(&mut f, FilterKind::Author, "TheBot");
    assert_eq!(board_filter_get(&f, FilterKind::Author), "thebot");
    assert!(board_filter_is_on(&f));
    board_filter_set(&mut f, FilterKind::Reviewer, "Ana");
    assert_eq!(board_filter_get(&f, FilterKind::Reviewer), "ana");
    board_filter_set(&mut f, FilterKind::Label, "Has-Conflicts");
    assert_eq!(board_filter_get(&f, FilterKind::Label), "has-conflicts");
    board_filter_set(&mut f, FilterKind::Assignee, "Bo");
    assert_eq!(board_filter_get(&f, FilterKind::Assignee), "bo");
    // The C's NULL pick reads as "".
    board_filter_set(&mut f, FilterKind::Author, "");
    assert_eq!(f.author, "");
    board_filter_set(&mut f, FilterKind::Reviewer, "");
    board_filter_set(&mut f, FilterKind::Label, "");
    assert!(board_filter_is_on(&f));
    board_filter_set(&mut f, FilterKind::Assignee, "");
    assert!(!board_filter_is_on(&f));
    board_filter_set(&mut f, FilterKind::Label, "x");
    assert!(board_filter_is_on(&f));
    assert_eq!(filter_kind_name(FilterKind::Author), "author");
    assert_eq!(filter_kind_name(FilterKind::Reviewer), "reviewer");
    assert_eq!(filter_kind_name(FilterKind::Label), "label");
    assert_eq!(filter_kind_name(FilterKind::Assignee), "assignee");
}

#[test]
fn board_filter_copies_compare_equal_and_are_independent() {
    let mut a = BoardFilter::default();
    board_filter_set(&mut a, FilterKind::Author, "Ana");
    board_filter_set(&mut a, FilterKind::Label, "bug");
    let mut b = a.clone();
    assert_eq!(a, b);
    board_filter_set(&mut a, FilterKind::Author, "luis");
    assert_ne!(a, b);
    assert_eq!(b.author, "ana");
    board_filter_set(&mut b, FilterKind::Author, "LUIS");
    assert_eq!(a, b);
    board_filter_set(&mut b, FilterKind::Reviewer, "x");
    assert_ne!(a, b);
    board_filter_set(&mut b, FilterKind::Reviewer, "");
    board_filter_set(&mut b, FilterKind::Assignee, "x");
    assert_ne!(a, b);
    board_filter_set(&mut b, FilterKind::Assignee, "");
    board_filter_set(&mut b, FilterKind::Label, "ui");
    assert_ne!(a, b);
}

/// Three pull requests and two issues the filter tests share.
const FILTER_PULLS: &str = concat!(
    "[{\"number\":1,\"author\":\"Ana\",\"reviewers\":[{\"user\":\"luis\"},{\"user\":\"Bo\"}],\"labels\":[\"bug\",\"UI\",\"Bug\"]},",
    "{\"number\":2,\"author\":\"luis\",\"reviewers\":[{\"user\":\"ana\"}],\"labels\":[\"backend\"]},",
    "{\"number\":3,\"author\":\"ana\",\"reviewers\":[{\"user\":\"LUIS\"}],\"labels\":[\"bug\"]},",
    "{\"number\":4,\"labels\":[\"zeta\",\"alpha\"]}]"
);

fn pulls(json: &str) -> Vec<PullSummary> {
    pull_summaries_parse(&j(json))
}
fn pull_rows(pulls: &[PullSummary]) -> Vec<BoardRow<'_>> {
    pulls.iter().map(pull_board_row).collect()
}
fn passing_numbers(f: &BoardFilter, pulls: &[PullSummary], skipping: Option<FilterKind>) -> String {
    let rows = pull_rows(pulls);
    let passing: Vec<String> = (0..pulls.len()).filter(|&i| board_filter_passes(f, &rows[i], skipping)).map(|i| pulls[i].number.to_string()).collect();
    passing.join(",")
}
fn options(f: &BoardFilter, kind: FilterKind, rows: &[BoardRow<'_>]) -> String {
    let o = board_filter_options(f, kind, rows);
    o.iter().map(|o| format!("{}={} {}", o.value, o.text, o.count)).collect::<Vec<_>>().join(",")
}

#[test]
fn failing_checks_filter_keeps_unfinished_and_absent_checks() {
    let r = pulls(concat!(
        "[{\"number\":1,\"author\":\"Ana\",\"checks\":\"failure\"},",
        "{\"number\":2,\"author\":\"Bo\",\"checks\":\"error\"},",
        "{\"number\":3,\"author\":\"Ana\",\"checks\":\"success\"},",
        "{\"number\":4,\"author\":\"Bo\",\"checks\":\"pending\"},",
        "{\"number\":5,\"author\":\"Bo\",\"checks\":\"expected\"},",
        "{\"number\":6,\"author\":\"Ana\"},",
        "{\"number\":7,\"checks\":null},{\"number\":8,\"checks\":\"unknown\"}]"
    ));
    let mut f = BoardFilter::default();
    assert_eq!(passing_numbers(&f, &r, None), "1,2,3,4,5,6,7,8");
    f.hide_failing_checks = true;
    assert!(board_filter_is_on(&f));
    assert_eq!(passing_numbers(&f, &r, None), "3,4,5,6,7,8");
    assert_eq!(options(&f, FilterKind::Author, &pull_rows(&r)), "ana=Ana 2,bo=Bo 2");
    let mut copy = f.clone();
    assert_eq!(copy, f);
    f.hide_failing_checks = false;
    assert_ne!(copy, f);
    board_filter_set(&mut copy, FilterKind::Author, "Ana");
    assert_eq!(passing_numbers(&copy, &r, None), "3,6");
    assert_eq!(passing_numbers(&copy, &r, Some(FilterKind::Author)), "3,4,5,6,7,8");
    let issue = IssueSummary::default();
    let row = issue_board_row(&issue);
    assert!(!row.checks_failed);
    assert!(board_filter_passes(&copy, &row, Some(FilterKind::Author)));
    assert!(!board_filter_is_on(&BoardFilter::default()));
}

#[test]
fn board_filters_pass_rows_folding_case() {
    let r = pulls(FILTER_PULLS);
    let mut f = BoardFilter::default();
    assert_eq!(passing_numbers(&f, &r, None), "1,2,3,4");
    board_filter_set(&mut f, FilterKind::Author, "ANA");
    assert_eq!(passing_numbers(&f, &r, None), "1,3");
    board_filter_set(&mut f, FilterKind::Reviewer, "luis");
    assert_eq!(passing_numbers(&f, &r, None), "1,3");
    board_filter_set(&mut f, FilterKind::Label, "ui");
    assert_eq!(passing_numbers(&f, &r, None), "1");
    // Skipping a picker leaves it out of the test; the others still apply.
    assert_eq!(passing_numbers(&f, &r, Some(FilterKind::Label)), "1,3");
    assert_eq!(passing_numbers(&f, &r, Some(FilterKind::Author)), "1");
    board_filter_set(&mut f, FilterKind::Author, "luis");
    assert_eq!(passing_numbers(&f, &r, None), "");
    assert_eq!(passing_numbers(&f, &r, Some(FilterKind::Author)), "1");
    // A row without an author never matches an author pick.
    board_filter_set(&mut f, FilterKind::Reviewer, "");
    board_filter_set(&mut f, FilterKind::Label, "");
    board_filter_set(&mut f, FilterKind::Author, "x");
    assert_eq!(passing_numbers(&f, &r, None), "");
}

#[test]
fn a_search_keeps_the_pulls_holding_every_word() {
    let r = pulls(concat!(
        "[{\"number\":12,\"title\":\"Guest checkout\",\"branch\":\"feat/guest\",\"author\":\"Ana\",\"labels\":[\"needs review\"]},",
        "{\"number\":123,\"title\":\"Facturaci\u{d3}n\",\"branch\":\"fix/totals\",\"author\":\"luis\"},",
        "{\"number\":7,\"title\":\"Checkout totals\"}]"
    ));
    let found = |query: &str| {
        let numbers: Vec<String> = r.iter().filter(|p| pull_search_matches(p, query)).map(|p| p.number.to_string()).collect();
        numbers.join(",")
    };
    assert_eq!(found(""), "12,123,7");
    assert_eq!(found("  "), "12,123,7");
    assert_eq!(found("CHECKOUT"), "12,7");
    assert_eq!(found("facturaci\u{f3}n"), "123");
    // By number, with or without its #.
    assert_eq!(found("#12"), "12,123");
    assert_eq!(found("123"), "123");
    assert_eq!(found("#7"), "7");
    // Branch, author and label; the words need not be in one field, nor in order.
    assert_eq!(found("feat/"), "12");
    assert_eq!(found("LUIS"), "123");
    assert_eq!(found("needs review"), "12");
    assert_eq!(found("totals"), "123,7");
    assert_eq!(found("ana  checkout"), "12");
    assert_eq!(found("ana totals"), "");
}

#[test]
fn board_filter_options_are_counted_against_the_other_pickers() {
    let r = pulls(FILTER_PULLS);
    let rows = pull_rows(&r);
    let mut f = BoardFilter::default();
    // Case variants fold into one option named as first seen; a label twice on one row counts once; sorted ignoring case.
    assert_eq!(options(&f, FilterKind::Author, &rows), "ana=Ana 2,luis=luis 1");
    assert_eq!(options(&f, FilterKind::Reviewer, &rows), "ana=ana 1,bo=Bo 1,luis=luis 2");
    assert_eq!(options(&f, FilterKind::Label, &rows), "alpha=alpha 1,backend=backend 1,bug=bug 2,ui=UI 1,zeta=zeta 1");
    board_filter_set(&mut f, FilterKind::Author, "ana");
    // The author picker still counts every author; the others count only Ana's rows.
    assert_eq!(options(&f, FilterKind::Author, &rows), "ana=Ana 2,luis=luis 1");
    assert_eq!(options(&f, FilterKind::Label, &rows), "bug=bug 2,ui=UI 1");
    assert_eq!(options(&f, FilterKind::Reviewer, &rows), "bo=Bo 1,luis=luis 2");
    board_filter_set(&mut f, FilterKind::Label, "UI");
    assert_eq!(options(&f, FilterKind::Author, &rows), "ana=Ana 1");
    assert_eq!(options(&f, FilterKind::Reviewer, &rows), "bo=Bo 1,luis=luis 1");
}

#[test]
fn a_pick_the_others_empty_still_lists_itself() {
    let r = pulls(FILTER_PULLS);
    let rows = pull_rows(&r);
    let mut f = BoardFilter::default();
    board_filter_set(&mut f, FilterKind::Author, "luis");
    board_filter_set(&mut f, FilterKind::Label, "UI");
    assert_eq!(options(&f, FilterKind::Label, &rows), "backend=backend 1,ui=ui 0");
    assert_eq!(options(&f, FilterKind::Author, &rows), "ana=Ana 1,luis=luis 0");
    // A pick nobody carries, or a board with no rows, lists only the pick.
    board_filter_set(&mut f, FilterKind::Author, "Ghost");
    assert_eq!(options(&f, FilterKind::Author, &[]), "ghost=ghost 0");
    board_filter_set(&mut f, FilterKind::Author, "");
    board_filter_set(&mut f, FilterKind::Label, "");
    assert_eq!(options(&f, FilterKind::Author, &[]), "");
    assert!(board_filter_options(&f, FilterKind::Label, &[]).is_empty());
}

#[test]
fn issues_filter_by_assignee() {
    let issues = issue_summaries_parse(&j(
        "[{\"number\":1,\"author\":\"ana\",\"assignees\":[\"Bo\",\"luis\"]},{\"number\":2,\"author\":\"ana\",\"assignees\":[\"bo\"]},{\"number\":3,\"author\":\"luis\"}]",
    ));
    let rows: Vec<BoardRow<'_>> = issues.iter().map(issue_board_row).collect();
    let mut f = BoardFilter::default();
    assert_eq!(options(&f, FilterKind::Assignee, &rows), "bo=Bo 2,luis=luis 1,-=No assignee 1");
    // "No assignee" keeps only the issues nobody has.
    board_filter_set(&mut f, FilterKind::Assignee, PROJECT_NO_ASSIGNEE);
    assert!(!board_filter_passes(&f, &rows[0], None));
    assert!(!board_filter_passes(&f, &rows[1], None));
    assert!(board_filter_passes(&f, &rows[2], None));
    assert!(board_filter_is_on(&f));
    assert_eq!(options(&f, FilterKind::Author, &rows), "luis=luis 1");
    board_filter_set(&mut f, FilterKind::Author, "ana");
    assert_eq!(options(&f, FilterKind::Assignee, &rows), "bo=Bo 2,luis=luis 1,-=No assignee 0");
    board_filter_set(&mut f, FilterKind::Author, "");
    board_filter_set(&mut f, FilterKind::Assignee, "BO");
    assert!(board_filter_passes(&f, &rows[0], None));
    assert!(board_filter_passes(&f, &rows[1], None));
    assert!(!board_filter_passes(&f, &rows[2], None));
    assert_eq!(options(&f, FilterKind::Author, &rows), "ana=ana 2");
    board_filter_set(&mut f, FilterKind::Author, "luis");
    assert_eq!(options(&f, FilterKind::Assignee, &rows), "bo=bo 0,-=No assignee 1");
}

#[test]
fn issue_rows_offer_no_reviewers() {
    let issues = issue_summaries_parse(&j("[{\"number\":1,\"author\":\"ana\",\"labels\":[\"bug\"]},{\"number\":2,\"author\":\"bo\"}]"));
    let rows: Vec<BoardRow<'_>> = issues.iter().map(issue_board_row).collect();
    let mut f = BoardFilter::default();
    assert_eq!(options(&f, FilterKind::Reviewer, &rows), "");
    assert_eq!(options(&f, FilterKind::Author, &rows), "ana=ana 1,bo=bo 1");
    board_filter_set(&mut f, FilterKind::Reviewer, "luis");
    assert!(!board_filter_passes(&f, &rows[0], None));
    assert!(board_filter_passes(&f, &rows[0], Some(FilterKind::Reviewer)));
    assert_eq!(options(&f, FilterKind::Reviewer, &rows), "luis=luis 0");
}

#[test]
fn the_board_opens_on_the_author_only_while_they_have_rows() {
    let r = pulls(FILTER_PULLS);
    let rows = pull_rows(&r);
    let f = board_filter_opening("ANA", &rows);
    assert_eq!(f.author, "ana");
    assert_eq!(f.reviewer, "");
    assert_eq!(f.label, "");
    assert_eq!(board_filter_opening("luis", &rows).author, "luis");
    // Reviewing is not authoring.
    let f = board_filter_opening("Bo", &rows);
    assert!(!board_filter_is_on(&f));
    assert_eq!(f.author, "");
    assert!(!board_filter_is_on(&board_filter_opening("", &rows)));
    let f = board_filter_opening("ana", &[]);
    assert!(!board_filter_is_on(&f));
    assert_eq!(f.author, "");
}

// MARK: - Actions

fn action_ids(a: &[BoardAction]) -> String {
    a.iter().map(|a| a.id.as_str()).collect::<Vec<_>>().join(",")
}
fn offered(catalog: Option<&str>, pull: Option<&str>, failed_checks: i32) -> String {
    let c = catalog.map(j).unwrap_or_default();
    let p = pull.and_then(pull_of);
    action_ids(&board_actions_offered(&c, p.as_ref(), failed_checks))
}
fn known(id: &str) -> &'static BoardAction {
    board_actions_known().iter().find(|k| k.id == id).unwrap_or_else(|| panic!("no errand {id}"))
}

#[test]
fn known_errands_are_listed_in_the_dashboards_order() {
    let k = board_actions_known();
    assert_eq!(
        action_ids(k),
        "run,review,solve-conflicts,fix-checks,implement-feedback,custom-feedback,test-sheet,test-run,pr-body-summary,delete-self-comments"
    );
    for a in k {
        assert!(!a.label.is_empty());
        assert!(!a.hint.is_empty());
        assert_eq!(a.has_input, a.id == "custom-feedback");
    }
    let feedback = known("custom-feedback");
    assert!(feedback.input.required);
    assert_eq!(feedback.label, "Give feedback");
    assert_eq!(feedback.input.label.as_deref(), Some("Your feedback"));
    assert_eq!(feedback.input.placeholder.as_deref(), Some("What should change on this pull request?"));
    assert_eq!(known("run").label, "Run");
    assert_eq!(known("review").label, "Code review");
    assert_eq!(known("test-sheet").label, "Test sheet");
    assert_eq!(known("test-run").label, "Record QA");
    // QA, which writes the sheet and runs it in one session, was removed (#12).
    assert!(!k.iter().any(|a| a.id == "qa"));
}

#[test]
fn errands_start_through_their_own_operation() {
    // Since /api/v1 (#26) every errand but Run and Code review goes through `action`, not an operation named after it.
    for a in board_actions_known() {
        let expected = match a.id.as_str() {
            "run" => "serve_pull",
            "review" => "review",
            _ => "action",
        };
        assert_eq!(board_action_operation(a), expected);
        assert_eq!(board_action_timeout_ms(a), if a.id == "run" { 170000 } else { 0 });
    }
    let served = BoardAction { id: "label-pull".into(), label: "Label it".into(), ..BoardAction::default() };
    assert_eq!(board_action_operation(&served), "action");
    assert_eq!(board_action_timeout_ms(&served), 0);
}

#[test]
fn errand_arguments_take_the_shape_each_route_wants() {
    let a = board_action_arguments(known("run"), "o/r", 9, Some("feat/x"), Some("ignored"));
    assert_eq!(a.count(), 2);
    assert_eq!(a.get("repo").str(), Some("o/r"));
    assert_eq!(a.get("prNumber").num_or(0.0), 9.0);
    assert!(a.get("branch").is_null());
    assert!(a.get("action").is_null());
    let a = board_action_arguments(known("review"), "o/r", 9, Some("feat/x"), None);
    assert_eq!(a.count(), 3);
    assert_eq!(a.get("branch").str(), Some("feat/x"));
    let a = board_action_arguments(known("review"), "o/r", 9, None, None);
    assert_eq!(a.count(), 2);
    assert!(a.get("action").is_null());
    for errand in ["solve-conflicts", "fix-checks", "implement-feedback", "test-sheet", "test-run", "pr-body-summary", "delete-self-comments"] {
        // Errands look the pull request up by number, so the branch is not sent, nor input they do not take.
        let a = board_action_arguments(known(errand), "o/r", 9, Some("feat/x"), Some("text"));
        assert_eq!(a.count(), 3);
        assert_eq!(a.get("action").str(), Some(errand));
        assert!(a.get("branch").is_null());
        assert!(a.get("input").is_null());
    }
    let feedback = known("custom-feedback");
    let a = board_action_arguments(feedback, "o/r", 9, Some("feat/x"), Some("\t Use 404 \r\n"));
    assert_eq!(a.count(), 4);
    assert_eq!(a.get("action").str(), Some("custom-feedback"));
    assert_eq!(a.get("input").str(), Some("Use 404"));
    let a = board_action_arguments(feedback, "o/r", 9, None, Some(" \n\t "));
    assert_eq!(a.count(), 3);
    assert!(a.get("input").is_null());
    assert_eq!(board_action_arguments(feedback, "o/r", 9, None, None).count(), 3);
    let a = board_action_arguments(feedback, "o/r", 9, None, Some("line one\nline two"));
    assert_eq!(a.get("input").str(), Some("line one\nline two"));
}

#[test]
fn only_a_review_through_action_asks_for_another_round() {
    let args = j("{\"repo\":\"o/r\",\"prNumber\":9,\"action\":\"review\",\"provider\":2,\"model\":\"sonnet\"}");
    let again = board_review_round_continued("action", &args).unwrap();
    assert_eq!(again.count(), 6);
    assert!(again.get("continueReview").bool_is(true));
    assert_eq!(again.get("action").str(), Some("review"));
    assert_eq!(again.get("provider").int_or(0), 2);
    assert_eq!(again.get("model").str(), Some("sonnet"));
    assert!(args.get("continueReview").is_null());
    // The extra round itself is never offered again.
    assert!(board_review_round_continued("action", &again).is_none());
    // Another errand, Run and the older review route would be refused with it.
    let others = [
        ("action", "{\"repo\":\"o/r\",\"prNumber\":9,\"action\":\"fix-checks\"}"),
        ("serve_pull", "{\"repo\":\"o/r\",\"prNumber\":9}"),
        ("review", "{\"repo\":\"o/r\",\"prNumber\":9,\"branch\":\"feat/x\"}"),
        ("review", "{\"repo\":\"o/r\",\"prNumber\":9,\"action\":\"review\"}"),
        ("action", "{\"repo\":\"o/r\",\"prNumber\":9}"),
    ];
    for (operation, text) in others {
        assert!(board_review_round_continued(operation, &j(text)).is_none(), "{operation} {text}");
    }
    assert!(board_review_round_continued("action", &NULL).is_none());
}

#[test]
fn the_another_round_question_keeps_what_the_server_said() {
    let q = board_review_round_question(" 2 fixes unresolved. \n");
    assert!(q.starts_with("2 fixes unresolved. "));
    assert!(q.len() > 20);
    // The C's NULL account reads as "".
    let blank = board_review_round_question(" ");
    let none = board_review_round_question("");
    assert!(!blank.starts_with(' ') && !blank.is_empty());
    assert_eq!(blank, none);
}

#[test]
fn errands_are_offered_for_the_state_a_pull_request_is_in() {
    let always = "run,review,custom-feedback,test-sheet,test-run,pr-body-summary,delete-self-comments";
    assert_eq!(offered(None, Some("{\"number\":1,\"mergeable\":\"mergeable\",\"checks\":\"success\"}"), 0), always);
    // A draft is offered the same errands.
    assert_eq!(offered(None, Some("{\"number\":1,\"draft\":true}"), 0), always);
    assert_eq!(
        offered(None, Some("{\"number\":1,\"mergeable\":\"conflicting\"}"), 0),
        "run,review,solve-conflicts,custom-feedback,test-sheet,test-run,pr-body-summary,delete-self-comments"
    );
    assert_eq!(
        offered(None, Some("{\"number\":1,\"labels\":[\"Has-Conflicts\"]}"), 0),
        "run,review,solve-conflicts,custom-feedback,test-sheet,test-run,pr-body-summary,delete-self-comments"
    );
    assert_eq!(
        offered(None, Some("{\"number\":1,\"checks\":\"error\"}"), 0),
        "run,review,fix-checks,custom-feedback,test-sheet,test-run,pr-body-summary,delete-self-comments"
    );
    // A run still going has nothing to fix; the pull detail count of failed checks outweighs the summary.
    assert_eq!(offered(None, Some("{\"number\":1,\"checks\":\"pending\"}"), 0), always);
    assert_eq!(
        offered(None, Some("{\"number\":1,\"checks\":\"success\"}"), 2),
        "run,review,fix-checks,custom-feedback,test-sheet,test-run,pr-body-summary,delete-self-comments"
    );
    assert_eq!(offered(None, Some("{\"number\":1}"), -1), always);
    assert_eq!(
        offered(None, Some("{\"number\":1,\"labels\":[\"FEEDBACK-GIVEN\"]}"), 0),
        "run,review,implement-feedback,custom-feedback,test-sheet,test-run,pr-body-summary,delete-self-comments"
    );
    assert_eq!(
        offered(None, Some("{\"number\":1,\"mergeable\":\"conflicting\",\"checks\":\"failure\",\"labels\":[\"feedback-given\"]}"), 0),
        "run,review,solve-conflicts,fix-checks,implement-feedback,custom-feedback,test-sheet,test-run,pr-body-summary,delete-self-comments"
    );
    // Without a pull request, everything but fixing checks nobody has seen fail.
    assert_eq!(
        offered(None, None, 0),
        "run,review,solve-conflicts,implement-feedback,custom-feedback,test-sheet,test-run,pr-body-summary,delete-self-comments"
    );
    assert_eq!(
        offered(None, None, 1),
        "run,review,solve-conflicts,fix-checks,implement-feedback,custom-feedback,test-sheet,test-run,pr-body-summary,delete-self-comments"
    );
}

#[test]
fn a_known_catalog_restricts_errands_to_those_it_lists() {
    let conflicted = Some("{\"number\":1,\"mergeable\":\"conflicting\",\"checks\":\"failure\",\"labels\":[\"feedback-given\"]}");
    let everything = "run,review,solve-conflicts,fix-checks,implement-feedback,custom-feedback,test-sheet,test-run,pr-body-summary,delete-self-comments";
    // An empty catalog, or one with nothing readable in it, is not known yet.
    assert_eq!(offered(Some("[]"), conflicted, 0), everything);
    assert_eq!(offered(Some("[{\"id\":\"pr-body-summary\"},{\"label\":\"x\"},\"y\"]"), conflicted, 0), everything);
    assert_eq!(
        offered(Some("{\"id\":\"pr-body-summary\",\"label\":\"PR body\"}"), Some("{\"number\":1}"), 0),
        "run,review,custom-feedback,test-sheet,test-run,pr-body-summary,delete-self-comments"
    );
    // Run and Code review have routes of their own and stay.
    assert_eq!(offered(Some("[{\"id\":\"pr-body-summary\",\"label\":\"PR body\"}]"), conflicted, 0), "run,review,pr-body-summary");
    // Listed is not enough: the pull request has to be in the state for it.
    assert_eq!(
        offered(
            Some("[{\"id\":\"solve-conflicts\",\"label\":\"S\"},{\"id\":\"fix-checks\",\"label\":\"F\"},{\"id\":\"implement-feedback\",\"label\":\"I\"}]"),
            Some("{\"number\":1}"),
            0
        ),
        "run,review"
    );
    assert_eq!(
        offered(Some("[{\"id\":\"implement-feedback\",\"label\":\"I\"},{\"id\":\"solve-conflicts\",\"label\":\"S\"}]"), conflicted, 0),
        "run,review,solve-conflicts,implement-feedback"
    );
}

#[test]
fn errands_the_app_does_not_know_follow_in_the_servers_order() {
    let c = j(concat!(
        "[{\"id\":\"zz-last\",\"label\":\"Z\"},{\"id\":\"run\",\"label\":\"Serve\"},{\"id\":\"qa\",\"label\":\"QA\"},{\"id\":\"test-sheet\",\"label\":\"Sheet\"},",
        "{\"id\":\"test-run\",\"label\":\"Run sheet\"},{\"id\":\"aa-first\",\"label\":\"A\",\"hint\":\"Does a\",\"input\":{\"label\":\"Why?\"}},",
        "{\"id\":\"zz-last\",\"label\":\"Z again\",\"hint\":\"later wins\"}]"
    ));
    let a = board_actions_offered(&c, None, 0);
    // QA stays gone even when the server lists it (#12); the test sheet and its run are the app's own and keep its wording.
    assert_eq!(action_ids(&a), "run,review,test-sheet,test-run,zz-last,aa-first");
    // The app words its own errands; the server's label for one it knows is not used.
    assert_eq!(a[0].label, "Run");
    assert!(!a[0].has_input);
    assert_eq!(a[2].label, "Test sheet");
    assert_eq!(a[3].label, "Record QA");
    assert_eq!(a[4].label, "Z again");
    assert_eq!(a[4].hint, "later wins");
    assert!(!a[4].has_input);
    assert_eq!(a[5].label, "A");
    assert_eq!(a[5].hint, "Does a");
    assert!(a[5].has_input);
    assert_eq!(a[5].input.label.as_deref(), Some("Why?"));
    assert_eq!(a[5].input.placeholder.as_deref(), Some(""));
    assert!(!a[5].input.required);
    assert_eq!(board_action_operation(&a[5]), "action");
    let args = board_action_arguments(&a[5], "o/r", 4, Some("b"), Some(" because "));
    assert_eq!(args.count(), 4);
    assert_eq!(args.get("action").str(), Some("aa-first"));
    assert_eq!(args.get("input").str(), Some("because"));
    let args = board_action_arguments(&a[4], "o/r", 4, Some("b"), Some("nothing to take it"));
    assert_eq!(args.count(), 3);
    assert_eq!(args.get("action").str(), Some("zz-last"));
}

#[test]
fn the_server_words_the_question_an_errand_asks() {
    let c = j(concat!(
        "[{\"id\":\"custom-feedback\",\"label\":\"Feedback\",\"input\":{\"label\":\"Tell it\",\"placeholder\":\"e.g. rename\",\"required\":false}},",
        "{\"id\":\"pr-body-summary\",\"label\":\"PR body\",\"input\":{\"label\":\"Tone?\",\"required\":true}},",
        "{\"id\":\"delete-self-comments\",\"label\":\"Delete\",\"input\":{\"placeholder\":\"no label\"}}]"
    ));
    let a = board_actions_offered(&c, None, 0);
    assert_eq!(action_ids(&a), "run,review,custom-feedback,pr-body-summary,delete-self-comments");
    assert_eq!(a[2].label, "Give feedback");
    assert!(a[2].has_input);
    assert_eq!(a[2].input.label.as_deref(), Some("Tell it"));
    assert_eq!(a[2].input.placeholder.as_deref(), Some("e.g. rename"));
    assert!(!a[2].input.required);
    assert!(a[3].has_input);
    assert_eq!(a[3].input.label.as_deref(), Some("Tone?"));
    assert_eq!(a[3].input.placeholder.as_deref(), Some(""));
    assert!(a[3].input.required);
    // An input without a label is no input.
    assert!(!a[4].has_input);
    assert!(a[4].input.label.is_none());
    // Before the catalog is known, the app's own wording.
    for a in board_actions_offered(&NULL, None, 0).iter().filter(|a| a.id == "custom-feedback") {
        assert!(a.has_input && a.input.required);
        assert_eq!(a.input.label.as_deref(), Some("Your feedback"));
    }
}

#[test]
fn an_errand_the_server_lists_without_a_question_keeps_the_apps_own() {
    let a = board_actions_offered(&j("[{\"id\":\"custom-feedback\",\"label\":\"Give feedback\"}]"), None, 0);
    let feedback = a.iter().find(|a| a.id == "custom-feedback").unwrap();
    assert!(feedback.has_input && feedback.input.required);
    assert_eq!(feedback.input.label.as_deref(), Some("Your feedback"));
}

#[test]
fn board_action_copies_are_independent() {
    let from = BoardAction {
        id: "x".into(),
        label: "X".into(),
        has_input: true,
        input: ActionInput { label: Some("Q".into()), placeholder: None, required: true },
        ..BoardAction::default()
    };
    let into = from.clone();
    drop(from);
    assert_eq!(into.id, "x");
    assert_eq!(into.label, "X");
    assert_eq!(into.hint, "");
    assert!(into.has_input && into.input.required);
    assert_eq!(into.input.label.as_deref(), Some("Q"));
    assert!(into.input.placeholder.is_none());
    // Input parts are dropped when there is no input.
    let stray = BoardAction {
        id: "y".into(),
        label: "Y".into(),
        hint: "h".into(),
        has_input: false,
        input: ActionInput { label: Some("stray".into()), placeholder: Some("p".into()), required: true },
        ..BoardAction::default()
    };
    let into = stray.clone();
    assert_eq!(into.hint, "h");
    assert!(!into.has_input && into.input.label.is_none() && into.input.placeholder.is_none() && !into.input.required);
}

// MARK: - Reviews

fn status_of(decision: Option<&str>, reviews: Option<&str>) -> ReviewStatus {
    review_status(decision, &reviews.map(j).unwrap_or_default())
}

#[test]
fn review_status_weighs_the_decision_before_the_reviewers() {
    use ReviewStatus as R;
    assert_eq!(status_of(None, None), R::None);
    assert_eq!(status_of(None, Some("[]")), R::None);
    assert_eq!(status_of(Some(""), Some("[]")), R::None);
    assert_eq!(status_of(Some("APPROVED"), None), R::Approved);
    assert_eq!(status_of(Some("Changes_Requested"), None), R::ChangesRequested);
    assert_eq!(status_of(Some("REVIEW_REQUIRED"), None), R::Requested);
    // GitHub's own decision wins over what reviewers said.
    assert_eq!(status_of(Some("approved"), Some("[{\"state\":\"CHANGES_REQUESTED\"}]")), R::Approved);
    assert_eq!(status_of(Some("changes_requested"), Some("[{\"state\":\"APPROVED\"}]")), R::ChangesRequested);
    // Without one, changes outweigh approval, approval feedback, and feedback a request.
    assert_eq!(
        status_of(None, Some("[{\"state\":\"approved\"},{\"state\":\"changes_requested\"},{\"state\":\"commented\"}]")),
        R::ChangesRequested
    );
    assert_eq!(status_of(None, Some("[{\"state\":\"commented\"},{\"state\":\"APPROVED\"}]")), R::Approved);
    assert_eq!(status_of(None, Some("[{\"state\":\"requested\"},{\"state\":\"Commented\"}]")), R::Feedback);
    assert_eq!(status_of(Some("review_required"), Some("[{\"state\":\"commented\"}]")), R::Feedback);
    assert_eq!(status_of(Some("review_required"), Some("[{\"state\":\"approved\"}]")), R::Approved);
    assert_eq!(status_of(None, Some("[{\"state\":\"REQUESTED\"}]")), R::Requested);
    assert_eq!(status_of(Some("unknown"), Some("[{\"state\":\"dismissed\"},{\"state\":\"pending\"},{},{\"state\":3},\"approved\"]")), R::None);
    assert_eq!(status_of(None, Some("{\"state\":\"approved\"}")), R::None);
}

#[test]
fn review_status_reads_the_board_rows_reviewers() {
    use ReviewStatus as R;
    let r = |user: &str, state: &str| Reviewer { user: user.into(), state: state.into() };
    // The C's NULL state reads as "".
    let reviewers = [r("ana", "requested"), r("luis", "COMMENTED"), r("bo", ""), r("cy", "")];
    assert_eq!(review_status_of_reviewers(None, &reviewers), R::Feedback);
    assert_eq!(review_status_of_reviewers(None, &reviewers[..1]), R::Requested);
    assert_eq!(review_status_of_reviewers(None, &reviewers[2..]), R::None);
    assert_eq!(review_status_of_reviewers(Some("APPROVED"), &reviewers), R::Approved);
    assert_eq!(review_status_of_reviewers(None, &[]), R::None);
    assert_eq!(review_status_of_reviewers(Some("review_required"), &[]), R::Requested);
    let p = pull_of("{\"number\":1,\"reviewers\":[{\"user\":\"a\",\"state\":\"approved\"},{\"user\":\"b\",\"state\":\"changes_requested\"}]}").unwrap();
    assert_eq!(review_status_of_reviewers(p.review_decision.as_deref(), &p.reviewers), R::ChangesRequested);
    assert_eq!(review_status_text(R::None), "");
    assert_eq!(review_status_text(R::Approved), "Approved");
    assert_eq!(review_status_text(R::ChangesRequested), "Changes requested");
    assert_eq!(review_status_text(R::Feedback), "Feedback given");
    assert_eq!(review_status_text(R::Requested), "Review requested");
    // An out-of-range status has no counterpart: the enum is closed.
}

// MARK: - Stacks

fn stack_of(value: &str, stacks: Option<&str>) -> Option<StackPosition> {
    stack_position_parse(&j(value), &stacks.map(j).unwrap_or_default())
}

#[test]
fn stack_positions_need_a_position_and_a_total() {
    assert!(stack_of("{\"total\":3}", None).is_none());
    assert!(stack_of("{\"position\":2}", None).is_none());
    assert!(stack_of("{\"position\":\"2\",\"total\":3}", None).is_none());
    assert!(stack_of("null", None).is_none());
    assert!(stack_position_parse(&NULL, &NULL).is_none());
    let sp = stack_of("{\"position\":2,\"total\":3}", None).unwrap();
    assert!(sp.position == 2 && sp.total == 3 && !sp.partial && sp.base.is_none() && sp.chain.is_empty());
    assert_eq!(stack_position_label(&sp, 0), "2/3");
    let sp = stack_of("{\"position\":2,\"total\":3,\"partial\":true}", None).unwrap();
    assert!(sp.partial);
    assert_eq!(stack_position_label(&sp, 0), "2/3+");
    assert!(!stack_of("{\"position\":2,\"total\":3,\"partial\":\"yes\"}", None).unwrap().partial);
}

#[test]
fn stack_chains_are_found_by_id_number_or_string() {
    let stacks = Some(concat!(
        "{\"5\":[{\"number\":1,\"title\":\"Base\",\"depth\":1,\"branch\":\"b1\"},{\"number\":2,\"depth\":2,\"headRef\":\"b2\"},",
        "{\"title\":\"no number\"},{\"number\":3,\"depth\":3,\"branch\":\"\",\"headRef\":\"b3\",\"draft\":true},{\"number\":4,\"branch\":\"\"}],",
        "\"abc\":[{\"number\":9}]}"
    ));
    let sp = stack_of("{\"id\":5,\"position\":2,\"total\":4}", stacks).unwrap();
    assert_eq!(sp.chain.len(), 4);
    assert_eq!(sp.chain[0].title, "Base");
    assert_eq!(sp.chain[0].branch.as_deref(), Some("b1"));
    assert!(!sp.chain[0].draft);
    assert_eq!(sp.chain[1].title, "Pull request #2");
    assert_eq!(sp.chain[1].branch.as_deref(), Some("b2"));
    assert_eq!(sp.chain[2].branch.as_deref(), Some("b3"));
    assert!(sp.chain[2].draft);
    assert_eq!(sp.chain[2].depth, 3);
    // No depth reads as the bottom, and an empty branch as none.
    assert_eq!(sp.chain[3].depth, 1);
    assert!(sp.chain[3].branch.is_none());
    assert_eq!(stack_of("{\"id\":\"5\",\"position\":1,\"total\":4}", stacks).unwrap().chain.len(), 4);
    assert_eq!(stack_of("{\"id\":\"abc\",\"position\":1,\"total\":1}", stacks).unwrap().chain.len(), 1);
    // An id with no chain, or none at all, still places the pull request.
    let sp = stack_of("{\"id\":6,\"position\":1,\"total\":2}", stacks).unwrap();
    assert!(sp.chain.is_empty() && sp.total == 2);
    assert!(stack_of("{\"position\":1,\"total\":2}", stacks).unwrap().chain.is_empty());
    assert!(stack_of("{\"id\":\"abc\",\"position\":1,\"total\":2}", Some("{\"abc\":{\"number\":1}}")).unwrap().chain.is_empty());
}

#[test]
fn stack_labels_show_each_items_own_depth() {
    let mut sp =
        stack_of("{\"id\":1,\"position\":2,\"total\":3}", Some("{\"1\":[{\"number\":10,\"depth\":1},{\"number\":11,\"depth\":2},{\"number\":12,\"depth\":3}]}"))
            .unwrap();
    assert_eq!(stack_position_label(&sp, 0), "2/3");
    assert_eq!(stack_position_label(&sp, 10), "1/3");
    assert_eq!(stack_position_label(&sp, 12), "3/3");
    // One not in the chain reads as the stack's own position.
    assert_eq!(stack_position_label(&sp, 99), "2/3");
    sp.partial = true;
    assert_eq!(stack_position_label(&sp, 11), "2/3+");
    assert_eq!(stack_position_label(&sp, 0), "2/3+");
}

#[test]
fn stack_branches_come_from_the_boards_rows() {
    let mut sp = stack_of(
        "{\"id\":1,\"position\":3,\"total\":3}",
        Some("{\"1\":[{\"number\":12,\"depth\":3},{\"number\":10,\"depth\":1},{\"number\":11,\"depth\":2,\"branch\":\"own\"}]}"),
    )
    .unwrap();
    let rows = pulls(concat!(
        "[{\"number\":10,\"branch\":\"b10\",\"baseBranch\":\"master\"},{\"number\":11,\"branch\":\"b11\",\"baseBranch\":\"b10\"},",
        "{\"number\":12,\"branch\":\"\",\"baseBranch\":\"b11\"},{\"number\":99,\"branch\":\"x\"}]"
    ));
    stack_position_branches(&mut sp, &rows);
    // A branch the chain names is kept, an empty one in a row is not lent, and the bottom by depth lends its base.
    assert!(sp.chain[0].branch.is_none());
    assert_eq!(sp.chain[1].branch.as_deref(), Some("b10"));
    assert_eq!(sp.chain[2].branch.as_deref(), Some("own"));
    assert_eq!(sp.base.as_deref(), Some("master"));
    // A later look replaces the base; a bottom without one keeps what was known.
    stack_position_branches(&mut sp, &pulls("[{\"number\":10,\"baseBranch\":\"main\"}]"));
    assert_eq!(sp.base.as_deref(), Some("main"));
    assert_eq!(sp.chain[1].branch.as_deref(), Some("b10"));
    stack_position_branches(&mut sp, &pulls("[{\"number\":10}]"));
    assert_eq!(sp.base.as_deref(), Some("main"));
    stack_position_branches(&mut sp, &[]);
    assert_eq!(sp.base.as_deref(), Some("main"));
    // A partial chain that reaches the bottom still knows its base.
    let mut sp =
        stack_of("{\"id\":1,\"position\":2,\"total\":3,\"partial\":true}", Some("{\"1\":[{\"number\":10,\"depth\":1},{\"number\":11,\"depth\":2}]}")).unwrap();
    let rows = pulls("[{\"number\":10,\"branch\":\"b10\",\"baseBranch\":\"master\"}]");
    stack_position_branches(&mut sp, &rows);
    assert_eq!(sp.base.as_deref(), Some("master"));
    // An empty chain learns nothing.
    let mut sp = stack_of("{\"position\":1,\"total\":1}", None).unwrap();
    stack_position_branches(&mut sp, &rows);
    assert!(sp.base.is_none());
}

#[test]
fn stacks_survive_a_save_and_restore() {
    let mut sp = stack_of(
        "{\"id\":1,\"position\":2,\"total\":3,\"partial\":true}",
        Some(concat!(
            "{\"1\":[{\"number\":10,\"title\":\"Bottom\",\"depth\":1,\"branch\":\"b10\"},{\"number\":11,\"title\":\"Mid\",\"depth\":2,\"draft\":true},",
            "{\"number\":12,\"depth\":3,\"branch\":\"b12\"}]}"
        )),
    )
    .unwrap();
    sp.base = Some("master".into());
    let saved = stack_position_json(&sp);
    assert!(saved.get("partial").bool_is(true));
    assert_eq!(saved.get("base").str(), Some("master"));
    let chain = saved.get("chain");
    assert_eq!(chain.count(), 3);
    // Only a draft says so, and an item without a branch leaves it out.
    assert!(chain.at(0).get("draft").is_null());
    assert!(chain.at(1).get("draft").bool_is(true));
    assert!(chain.at(1).get("branch").is_null());
    assert_eq!(chain.at(2).get("title").str(), Some("Pull request #12"));
    let back = stack_position_restore(&saved).unwrap();
    assert!(back.position == 2 && back.total == 3 && back.partial);
    assert_eq!(back.base.as_deref(), Some("master"));
    assert_eq!(back.chain, sp.chain);
    assert_eq!(stack_position_label(&back, 11), "2/3+");
    assert!(saved.equal(&stack_position_json(&back)));
    // Without a base or chain, neither is saved nor restored.
    let sp = stack_of("{\"position\":1,\"total\":1}", None).unwrap();
    let saved = stack_position_json(&sp);
    assert!(saved.get("base").is_null());
    assert_eq!(saved.get("chain").count(), 0);
    assert!(saved.get("partial").bool_is(false));
    let back = stack_position_restore(&saved).unwrap();
    assert!(back.base.is_none() && back.chain.is_empty() && !back.partial);
    assert!(stack_position_restore(&j("{\"position\":1,\"base\":\"\"}")).is_none());
    let back = stack_position_restore(&j("{\"position\":1,\"total\":1,\"base\":\"\",\"chain\":[{\"title\":\"x\"}]}")).unwrap();
    assert!(back.base.is_none() && back.chain.is_empty());
    assert!(stack_position_restore(&NULL).is_none());
}

#[test]
fn stack_copies_are_independent() {
    let mut sp = stack_of(
        "{\"id\":1,\"position\":2,\"total\":2,\"partial\":true}",
        Some("{\"1\":[{\"number\":10,\"title\":\"A\",\"branch\":\"b\"},{\"number\":11,\"depth\":2,\"draft\":true}]}"),
    )
    .unwrap();
    sp.base = Some("main".into());
    let copy = sp.clone();
    drop(sp);
    assert_eq!(copy.chain.len(), 2);
    assert!(copy.position == 2 && copy.total == 2 && copy.partial);
    assert_eq!(copy.base.as_deref(), Some("main"));
    assert_eq!(copy.chain[0].title, "A");
    assert_eq!(copy.chain[0].branch.as_deref(), Some("b"));
    assert!(copy.chain[1].branch.is_none());
    assert!(copy.chain[1].draft && copy.chain[1].depth == 2 && copy.chain[1].number == 11);
    let copy = stack_of("{\"position\":1,\"total\":1}", None).unwrap().clone();
    assert!(copy.base.is_none() && copy.chain.is_empty());
}

fn top_first(chain: &str) -> String {
    let sp = stack_of("{\"id\":1,\"position\":1,\"total\":9}", Some(&format!("{{\"1\":{chain}}}"))).unwrap();
    stack_position_top_first(&sp).iter().map(|&i| sp.chain[i].number.to_string()).collect::<Vec<_>>().join(",")
}

#[test]
fn stack_overviews_list_the_top_first() {
    assert_eq!(top_first("[{\"number\":1,\"depth\":1},{\"number\":2,\"depth\":2},{\"number\":3,\"depth\":3}]"), "3,2,1");
    assert_eq!(top_first("[{\"number\":3,\"depth\":3},{\"number\":1,\"depth\":1},{\"number\":2,\"depth\":2}]"), "3,2,1");
    // Siblings at one depth keep the server's order.
    assert_eq!(
        top_first("[{\"number\":1,\"depth\":1},{\"number\":4,\"depth\":2},{\"number\":2,\"depth\":2},{\"number\":5,\"depth\":3},{\"number\":3,\"depth\":2}]"),
        "5,4,2,3,1"
    );
    assert_eq!(top_first("[{\"number\":7}]"), "7");
    assert_eq!(top_first("[]"), "");
}

// MARK: - Links out

#[test]
fn browser_links_allow_http_and_https_only() {
    for safe in ["http://192.168.1.47:8123", "http://localhost:8123/", "https://example.com/path?q=a@b#x", "HTTP://192.168.1.47:8123", "HTTPS://example.com"] {
        assert!(safe_browser_url(safe), "{safe}");
    }
    // The C's NULL has no counterpart: the check takes &str.
    let unsafe_urls = [
        "",
        "http://",
        "http:///path",
        "https://?q",
        "http://user:pass@host/",
        "https://host@evil/",
        "javascript:alert(1)",
        "file:///C:/x",
        "ftp://host",
        "//host",
        "192.168.1.47:8123",
        "http://host\\@evil",
        "http://host\n/path",
        "http://host /path",
    ];
    for url in unsafe_urls {
        assert!(!safe_browser_url(url), "{url}");
    }
}

#[test]
fn only_https_urls_with_a_host_and_no_credentials_are_opened() {
    let safe = [
        "https://github.com/o/r/pull/1",
        "https://github.com",
        "https://github.com/",
        "https://github.com:443/x",
        "https://a.b?q=1",
        "https://a.b#frag",
        "https://github.com/user@example/x",
        "https://github.com/?u=a@b",
        "https://x#@y",
    ];
    for url in safe {
        assert!(safe_web_url(url), "{url}");
    }
    let unsafe_urls = [
        "",
        "http://github.com",
        "HTTPS://github.com",
        " https://github.com",
        "https:github.com",
        "https:/github.com",
        "https://",
        "https:///path",
        "https://?q",
        "https://#x",
        "https://user@github.com",
        "https://user:pass@github.com/x",
        "https://github.com@evil.example",
        "https://@github.com",
        "javascript:alert(1)",
        "javascript://https://x",
        "file:///C:/x",
        "ftp://github.com",
        "//github.com",
        "github.com",
    ];
    for url in unsafe_urls {
        assert!(!safe_web_url(url), "accepted {url}");
    }
}

// MARK: - ▶ Run

#[test]
fn run_profiles_are_read_for_the_project_default_first() {
    let p = j(concat!(
        "{\"projects\":[{\"repo\":\"o/other\",\"runProfiles\":[\"x\"]},",
        "{\"repo\":\"o/r\",\"runProfiles\":[\"veterinary_central\",\"\",\"demo\",7]}]}"
    ));
    assert_eq!(run_profiles_parse(&p, "o/r"), ["veterinary_central", "demo"]);
    // The bare array reads the same.
    assert_eq!(run_profiles_parse(p.get("projects"), "o/other"), ["x"]);
}

#[test]
fn run_profiles_are_empty_when_none_or_unlisted() {
    let p = j("{\"projects\":[{\"repo\":\"o/r\"},{\"repo\":\"o/s\",\"runProfiles\":[]}]}");
    assert!(run_profiles_parse(&p, "o/r").is_empty());
    assert!(run_profiles_parse(&p, "o/s").is_empty());
    assert!(run_profiles_parse(&p, "o/missing").is_empty());
    assert!(run_profiles_parse(&NULL, "o/r").is_empty());
}

#[test]
fn the_run_being_prepared_is_the_newest_run_session_on_the_pull_request() {
    let s = j(concat!(
        "{\"sessions\":[",
        "{\"id\":\"old\",\"title\":\"Run: #7 Fix\",\"startedOnPr\":7,\"createdAt\":\"2026-10-01T10:00:00Z\"},",
        "{\"id\":\"chat\",\"title\":\"Fix the bug\",\"startedOnPr\":7,\"createdAt\":\"2026-10-01T12:00:00Z\"},",
        "{\"id\":\"other\",\"title\":\"Run: #8\",\"startedOnPr\":8,\"createdAt\":\"2026-10-01T12:00:00Z\"},",
        "{\"id\":\"new\",\"title\":\"Run: #7 Fix\",\"prStatus\":{\"number\":7},\"createdAt\":\"2026-10-01T11:00:00Z\"}]}"
    ));
    assert_eq!(run_session_preparing(&s, 7).as_deref(), Some("new"));
    assert_eq!(run_session_preparing(&s, 8).as_deref(), Some("other"));
    assert!(run_session_preparing(&s, 9).is_none());
    assert!(run_session_preparing(&NULL, 7).is_none());
}

#[test]
fn a_run_already_serving_is_found_by_its_serve_link() {
    let s = j(concat!(
        "{\"sessions\":[",
        "{\"id\":\"idle\",\"startedOnPr\":7,\"serveLinks\":null},",
        "{\"id\":\"local\",\"startedOnPr\":7,\"serveLinks\":[{\"url\":\"http://127.0.0.1:8123\"}]},",
        "{\"id\":\"elsewhere\",\"startedOnPr\":8,\"serveLinks\":[{\"url\":\"https://8124.preview.example.com\"}]},",
        "{\"id\":\"live\",\"startedOnPr\":7,\"serveLinks\":[{\"tenant\":\"a\",\"url\":\"https://a-8125.preview.example.com\"},{\"url\":\"https://b\"}]}]}"
    ));
    // Only an https link is opened in the tab.
    assert_eq!(run_session_serving(&s, 7), Some(("live".into(), "https://a-8125.preview.example.com".into())));
    assert_eq!(run_session_serving(s.get("sessions"), 8).map(|(id, _)| id).as_deref(), Some("elsewhere"));
    assert!(run_session_serving(&s, 9).is_none());
}

#[test]
fn a_branch_run_is_a_preview_with_no_pull_request() {
    let s = j(concat!(
        "{\"sessions\":[",
        "{\"id\":\"chat\",\"title\":\"Run: main\",\"createdAt\":\"2026-10-01T13:00:00Z\",\"serveLinks\":[{\"url\":\"https://chat.example.com\"}]},",
        "{\"id\":\"pr\",\"preview\":true,\"startedOnPr\":7,\"createdAt\":\"2026-10-01T12:00:00Z\",\"serveLinks\":[{\"url\":\"https://pr.example.com\"}]},",
        "{\"id\":\"old\",\"preview\":true,\"createdAt\":\"2026-10-01T10:00:00Z\",\"serveLinks\":[{\"url\":\"https://old.example.com\"}]},",
        "{\"id\":\"new\",\"preview\":true,\"createdAt\":\"2026-10-01T11:00:00Z\",\"serveLinks\":null}]}"
    ));
    assert_eq!(run_session_preparing_branch(&s).as_deref(), Some("new"));
    assert_eq!(run_session_serving_branch(&s), Some(("old".into(), "https://old.example.com".into())));
    let s = j("[{\"id\":\"pr\",\"preview\":true,\"prStatus\":{\"number\":3},\"serveLinks\":[{\"url\":\"https://pr.example.com\"}]}]");
    assert!(run_session_preparing_branch(&s).is_none());
    assert!(run_session_serving_branch(&s).is_none());
    assert!(run_session_preparing_branch(&NULL).is_none());
}

#[test]
fn the_run_log_reads_log_lines_past_its_cursor() {
    let mut log = RunLog::default();
    let events = j(concat!(
        "[",
        "{\"seq\":1,\"kind\":\"user\",\"text\":\"hello\"},",
        "{\"seq\":2,\"kind\":\"info\",\"text\":\"Preparing pull request #7\"},",
        "{\"seq\":3,\"kind\":\"cmd\",\"text\":\"composer install\"},",
        "{\"seq\":4,\"kind\":\"setup\",\"text\":\"Installing\\r\\n\\nDone\"},",
        "{\"seq\":5,\"kind\":\"stderr\",\"text\":\"npm WARN deprecated\"},",
        "{\"seq\":6,\"kind\":\"status\",\"status\":\"idle\"},",
        "{\"seq\":7,\"kind\":\"text\",\"text\":\"the agent speaking\"},",
        "{\"seq\":8,\"kind\":\"git\",\"text\":\"Cloning\"},",
        "{\"seq\":9,\"kind\":\"tool\",\"text\":\"Bash\"}]"
    ));
    assert!(run_log_add_events(&mut log, &events));
    assert_eq!(log.count(), 7);
    assert_eq!(log.cursor as i32, 9);
    assert_eq!(log.lines[0], "Preparing pull request #7");
    assert_eq!(log.lines[1], "$ composer install");
    assert_eq!(log.lines[2], "Installing");
    assert_eq!(log.lines[3], "Done");
    assert_eq!(log.lines[4], "npm WARN deprecated");
    assert!(log.errors[4]);
    assert!(!log.errors[3]);
    assert_eq!(log.lines[5], "\u{2022} idle");
    assert_eq!(log.lines[6], "Cloning");
    // Read again from the same answer: nothing is added twice.
    assert!(!run_log_add_events(&mut log, &events));
    assert_eq!(log.count(), 7);
    let events = j("[{\"seq\":9,\"kind\":\"info\",\"text\":\"again\"},{\"seq\":10,\"kind\":\"info\",\"text\":\"Serving on 8123\"}]");
    assert!(run_log_add_events(&mut log, &events));
    assert_eq!(log.count(), 8);
    assert_eq!(log.lines[7], "Serving on 8123");
    let events = j("[{\"seq\":11,\"kind\":\"claude\",\"text\":\"Agent log\"},{\"seq\":12,\"kind\":\"info\"},{\"seq\":13,\"kind\":\"unknown\",\"text\":\"Hidden\"}]");
    assert!(run_log_add_events(&mut log, &events));
    assert_eq!(log.count(), 9);
    assert_eq!(log.lines[8], "Agent log");
    assert!(!log.errors[8]);
    assert_eq!(log.cursor, 13.0);
    run_log_clear(&mut log);
    assert_eq!(log.count(), 0);
    assert!(log.lines.is_empty());
    assert_eq!(log.cursor as i32, 0);
}

#[test]
fn the_run_log_keeps_its_latest_lines() {
    let mut log = RunLog::default();
    assert_eq!(run_log_add(&mut log, "", false), 0);
    assert_eq!(run_log_add(&mut log, "one\ntwo\n", false), 2);
    for i in 0..RUN_LOG_CAP {
        run_log_add(&mut log, &format!("line {i}"), i % 2 == 0);
    }
    assert_eq!(log.count(), RUN_LOG_CAP);
    assert_eq!(log.lines[0], "line 0");
    assert!(log.errors[0]);
    assert_eq!(log.lines[RUN_LOG_CAP - 1], "line 399");
    assert!(!log.errors[RUN_LOG_CAP - 1]);
    // A full log still reports what it added.
    assert!(run_log_add_events(&mut log, &j("[{\"seq\":1,\"kind\":\"info\",\"text\":\"newest\"}]")));
    assert_eq!(log.count(), RUN_LOG_CAP);
    assert_eq!(log.lines[0], "line 1");
    assert_eq!(log.lines[RUN_LOG_CAP - 1], "newest");
}

// MARK: - Projects board

fn board_of(text: &str) -> ProjectBoard {
    project_board_parse(&j(text)).unwrap()
}

#[test]
fn project_boards_read_columns_cards_and_sums() {
    let b = board_of(concat!(
        "{\"project\":{\"title\":\"HQ\",\"url\":\"https://github.com/orgs/o/projects/1\"},",
        "\"view\":{\"name\":\"This Iteration\",\"number\":42,\"filter\":\"is:issue\",\"url\":\"https://github.com/orgs/o/projects/1/views/42\"},",
        "\"groupBy\":\"Status\",\"truncated\":true,\"unsupportedFilters\":[],\"projectsError\":null,\"columns\":[",
        "{\"id\":null,\"name\":\"No Status\",\"color\":null,\"count\":0,\"sums\":{\"Story Points\":0},\"items\":[]},",
        "{\"id\":\"a\",\"name\":\"In Progress\",\"color\":\"YELLOW\",\"count\":2,\"sums\":{\"Story Points\":5.5,\"Bad\":\"x\"},\"items\":[",
        "{\"id\":\"i1\",\"type\":\"issue\",\"repo\":\"o/r\",\"number\":7,\"title\":\"Fix it\",\"url\":\"https://github.com/o/r/issues/7\",\"state\":\"open\",",
        "\"createdAt\":\"2026-10-01T10:00:00Z\",\"author\":\"ana\",\"assignees\":[{\"login\":\"ana\",\"avatarUrl\":\"u\"},{\"avatarUrl\":\"v\"}],",
        "\"labels\":[{\"name\":\"bug\",\"color\":\"d73a4a\"}],\"parent\":{\"repo\":\"o/r\",\"number\":3,\"title\":\"Epic\",\"url\":\"https://github.com/o/r/issues/3\"},",
        "\"fields\":[{\"name\":\"Priority\",\"value\":\"High\",\"color\":\"RED\"},{\"name\":\"Story Points\",\"value\":3},{\"name\":\"\",\"value\":\"x\"},{\"name\":\"Bad\",\"value\":null}]},",
        "{\"id\":\"i2\",\"type\":\"draft\",\"repo\":null,\"number\":null,\"title\":\"Idea\",\"assignees\":[],\"labels\":[],\"parent\":null,\"fields\":[]},",
        "7]},{\"name\":null}]}"
    ));
    assert_eq!(b.title.as_deref(), Some("HQ"));
    assert_eq!(b.view_name.as_deref(), Some("This Iteration"));
    assert_eq!(b.group_by.as_deref(), Some("Status"));
    assert_eq!(b.filter.as_deref(), Some("is:issue"));
    assert!(b.truncated);
    assert!(b.error.is_none());
    assert_eq!(b.columns.len(), 2);
    assert_eq!(b.columns[0].name, "No Status");
    assert!(b.columns[0].id.is_none());
    assert!(b.columns[0].color.is_none());
    assert!(b.columns[0].cards.is_empty());
    let c = &b.columns[1];
    assert_eq!(c.id.as_deref(), Some("a"));
    assert_eq!(c.cards[0].id.as_deref(), Some("i1"));
    assert_eq!(c.cards[1].id.as_deref(), Some("i2"));
    assert_eq!(c.color.as_deref(), Some("YELLOW"));
    assert_eq!(c.count, 2);
    assert_eq!(c.cards.len(), 2);
    assert_eq!(c.sums.len(), 1);
    assert_eq!(c.sums[0].name, "Story Points");
    assert_eq!(c.sums[0].value, 5.5);
    let k = &c.cards[0];
    assert_eq!(k.kind, "issue");
    assert_eq!(k.repo.as_deref(), Some("o/r"));
    assert_eq!(k.number, 7);
    assert_eq!(k.title.as_deref(), Some("Fix it"));
    assert!(k.created_at.is_some());
    assert_eq!(k.assignees, ["ana"]);
    assert_eq!(k.labels.len(), 1);
    assert_eq!(k.parent.as_ref().unwrap().number, 3);
    assert_eq!(k.fields.len(), 2);
    assert_eq!(project_card_field(k, "priority").unwrap().color.as_deref(), Some("RED"));
    assert_eq!(project_card_field(k, "Story Points").unwrap().value, "3");
    assert!(project_card_field(k, "Type").is_none());
    assert_eq!(c.cards[1].kind, "draft");
    assert!(c.cards[1].repo.is_none());
    assert_eq!(c.cards[1].number, 0);
    assert!(c.cards[1].parent.is_none());
}

#[test]
fn project_boards_carry_why_github_refused() {
    let b = board_of("{\"project\":null,\"view\":null,\"columns\":[],\"projectsError\":\"Resource not accessible\"}");
    assert_eq!(b.error.as_deref(), Some("Resource not accessible"));
    assert!(b.title.is_none() && b.view_name.is_none());
    assert!(b.columns.is_empty());
    assert!(!b.truncated);
    assert!(board_of("{\"columns\":[],\"projectsError\":\"\"}").error.is_none());
    assert!(project_board_parse(&j("[]")).is_none());
}

#[test]
fn project_board_cards_list_their_pull_requests() {
    let b = board_of(concat!(
        "{\"columns\":[{\"name\":\"Todo\",\"count\":4,\"items\":[",
        "{\"type\":\"issue\",\"repo\":\"O/R\",\"number\":7,\"title\":\"a\"},",
        "{\"type\":\"issue\",\"repo\":\"o/other\",\"number\":7,\"title\":\"b\"},",
        "{\"type\":\"pull\",\"repo\":\"o/r\",\"number\":7,\"title\":\"c\"},",
        "{\"type\":\"issue\",\"repo\":\"o/r\",\"number\":9,\"title\":\"d\"}]}]}"
    ));
    let is = issue_summaries_parse(&j(concat!(
        "[{\"number\":7,\"title\":\"a\",\"pulls\":[",
        "{\"number\":20,\"title\":\"Fix a\",\"url\":\"https://github.com/o/r/pull/20\",\"state\":\"open\"},",
        "{\"number\":5,\"title\":\"Elsewhere\",\"repo\":\"o/other\",\"state\":\"open\"}]}]"
    )));
    let ps = pulls(concat!(
        "[{\"number\":20,\"title\":\"Fix a\",\"issues\":[{\"number\":7,\"title\":\"a\"}]},",
        "{\"number\":21,\"title\":\"Also a\",\"draft\":true,\"url\":\"https://github.com/o/r/pull/21\",\"issues\":[{\"number\":7,\"title\":\"a\"}]},",
        "{\"number\":22,\"title\":\"Other 7\",\"issues\":[{\"number\":7,\"title\":\"b\",\"repo\":\"o/other\"}]}]"
    ));
    let cards = &b.columns[0].cards;
    // Those the issue row names first, then the open pull requests naming it that it does not.
    let l = project_card_pulls(&cards[0], "o/r", &is, &ps);
    assert_eq!(l.len(), 3);
    assert_eq!(l[0].number, 20);
    assert_eq!(l[1].number, 5);
    assert_eq!(l[1].repo.as_deref(), Some("o/other"));
    assert_eq!(l[2].number, 21);
    assert_eq!(l[2].title, "Also a");
    assert!(l[2].draft);
    assert_eq!(l[2].state.as_deref(), Some("open"));
    assert!(l[2].repo.is_none());
    // Another repository's issue, a pull request card, and an issue nothing closes have none.
    assert!(project_card_pulls(&cards[1], "o/r", &is, &ps).is_empty());
    assert!(project_card_pulls(&cards[2], "o/r", &is, &ps).is_empty());
    assert!(project_card_pulls(&cards[3], "o/r", &is, &ps).is_empty());
    // Without the pulls read yet, nothing.
    assert!(project_card_pulls(&cards[0], "o/r", &[], &[]).is_empty());
}

#[test]
fn project_boards_filter_by_assignee() {
    let b = board_of(concat!(
        "{\"columns\":[",
        "{\"name\":\"Todo\",\"count\":3,\"sums\":{\"Story Points\":9},\"items\":[",
        "{\"title\":\"a\",\"assignees\":[{\"login\":\"Ana\"},{\"login\":\"bo\"}],\"fields\":[{\"name\":\"Story Points\",\"value\":2}]},",
        "{\"title\":\"b\",\"assignees\":[\"ana\"],\"fields\":[{\"name\":\"Story Points\",\"value\":5.5}]},",
        "{\"title\":\"c\",\"assignees\":[],\"fields\":[{\"name\":\"Story Points\",\"value\":1.5}]}]},",
        "{\"name\":\"Done\",\"count\":1,\"sums\":{\"Story Points\":0},\"items\":[{\"title\":\"d\",\"assignees\":[{\"login\":\"cy\"},{\"login\":\"CY\"}]}]}]}"
    ));
    let a = &b.columns[0].cards[0];
    let c = &b.columns[0].cards[2];
    // The C's NULL pick reads as "".
    assert!(project_card_assigned(a, ""));
    assert!(project_card_assigned(a, "ANA"));
    assert!(project_card_assigned(a, "bo"));
    assert!(!project_card_assigned(a, "cy"));
    assert!(!project_card_assigned(a, PROJECT_NO_ASSIGNEE));
    assert!(project_card_assigned(c, PROJECT_NO_ASSIGNEE));
    assert!(!project_card_assigned(c, "ana"));
    // Everyone by name, counted once a card however their login is written, and the unassigned last.
    let o = project_board_assignees(&b, "");
    assert_eq!(o.len(), 4);
    assert_eq!((o[0].text.as_str(), o[0].count), ("Ana", 2));
    assert_eq!((o[1].text.as_str(), o[1].count), ("bo", 1));
    assert_eq!((o[2].text.as_str(), o[2].count), ("cy", 1));
    assert_eq!(o[3].value, PROJECT_NO_ASSIGNEE);
    assert_eq!(o[3].text, "No assignee");
    assert_eq!(o[3].count, 1);
    // A pick the board has lost stays listed, so it can be seen and cleared.
    let o = project_board_assignees(&b, "dee");
    assert_eq!(o.len(), 5);
    assert_eq!((o[3].text.as_str(), o[3].count), ("dee", 0));
    assert_eq!(project_board_assignees(&b, "ANA").len(), 4);
    // The columns count and total only what passes.
    let mut sums = [0.0];
    assert_eq!(project_column_matching(&b.columns[0], "ana", Some(&mut sums)), 2);
    assert_eq!(sums[0], 7.5);
    assert_eq!(project_column_matching(&b.columns[0], PROJECT_NO_ASSIGNEE, Some(&mut sums)), 1);
    assert_eq!(sums[0], 1.5);
    assert_eq!(project_column_matching(&b.columns[0], "", Some(&mut sums)), 3);
    assert_eq!(sums[0], 9.0);
    assert_eq!(project_column_matching(&b.columns[1], "ana", Some(&mut sums)), 0);
    assert_eq!(sums[0], 0.0);
    assert_eq!(project_column_matching(&b.columns[1], "cy", None), 1);
    // A board with everyone assigned offers no "No assignee", unless it is the pick.
    let b = board_of("{\"columns\":[{\"name\":\"Todo\",\"items\":[{\"assignees\":[\"ana\"]}]}]}");
    assert_eq!(project_board_assignees(&b, "").len(), 1);
    let o = project_board_assignees(&b, PROJECT_NO_ASSIGNEE);
    assert_eq!(o.len(), 2);
    assert_eq!(o[1].count, 0);
}

#[test]
fn project_boards_keep_only_the_projects_cards() {
    let mut b = board_of(concat!(
        "{\"columns\":[",
        "{\"name\":\"Todo\",\"count\":4,\"sums\":{\"Story Points\":10},\"items\":[",
        "{\"repo\":\"hq/core\",\"number\":1,\"fields\":[{\"name\":\"Story Points\",\"value\":2}]},",
        "{\"repo\":\"hq/app\",\"number\":2,\"fields\":[{\"name\":\"Story Points\",\"value\":5}]},",
        "{\"type\":\"draft\",\"title\":\"idea\"},",
        "{\"repo\":\"HQ/Core\",\"number\":3,\"fields\":[{\"name\":\"Story Points\",\"value\":3}]}]},",
        "{\"name\":\"Done\",\"count\":9,\"sums\":{\"Story Points\":40},\"items\":[{\"repo\":\"hq/core\",\"number\":4}]}]}"
    ));
    project_board_keep_repo(&mut b, "hq/core");
    assert_eq!(b.columns.len(), 2);
    assert_eq!(b.columns[0].cards.len(), 2);
    assert_eq!(b.columns[0].count, 2);
    assert_eq!(b.columns[0].cards[0].number, 1);
    assert_eq!(b.columns[0].cards[1].number, 3);
    assert_eq!(b.columns[0].sums[0].value, 5.0);
    // A column that lost nothing keeps the server's count and totals, which reach past the cards it was sent.
    assert_eq!(b.columns[1].cards.len(), 1);
    assert_eq!(b.columns[1].count, 9);
    assert_eq!(b.columns[1].sums[0].value, 40.0);
}

#[test]
fn project_boards_move_a_card_and_its_totals() {
    let mut b = board_of(concat!(
        "{\"columns\":[",
        "{\"id\":null,\"name\":\"No Status\",\"count\":0,\"sums\":{\"Story Points\":0},\"items\":[]},",
        "{\"id\":\"t\",\"name\":\"Todo\",\"count\":2,\"sums\":{\"Story Points\":7.5},\"items\":[",
        "{\"id\":\"a\",\"fields\":[{\"name\":\"Story Points\",\"value\":2}]},{\"id\":\"b\",\"fields\":[{\"name\":\"Story Points\",\"value\":5.5}]}]},",
        "{\"id\":\"d\",\"name\":\"Done\",\"count\":1,\"sums\":{\"Story Points\":1},\"items\":[{\"id\":\"c\",\"fields\":[]}]}]}"
    ));
    // The card leaves its column and lands at the end of the other, its points with it.
    assert!(project_board_move(&mut b, 1, 0, 2));
    assert_eq!(b.columns[1].cards.len(), 1);
    assert_eq!(b.columns[1].count, 1);
    assert_eq!(b.columns[1].cards[0].id.as_deref(), Some("b"));
    assert_eq!(b.columns[1].sums[0].value, 5.5);
    assert_eq!(b.columns[2].cards.len(), 2);
    assert_eq!(b.columns[2].count, 2);
    assert_eq!(b.columns[2].cards[1].id.as_deref(), Some("a"));
    assert_eq!(b.columns[2].sums[0].value, 3.0);
    // Into the empty "No Status" column, and a card without points moves none.
    assert!(project_board_move(&mut b, 2, 0, 0));
    assert_eq!(b.columns[0].cards.len(), 1);
    assert_eq!(b.columns[0].cards[0].id.as_deref(), Some("c"));
    assert_eq!(b.columns[0].sums[0].value, 0.0);
    assert_eq!(b.columns[2].sums[0].value, 3.0);
    assert!(!project_board_move(&mut b, 1, 0, 1));
    assert!(!project_board_move(&mut b, 1, 1, 2));
    assert!(!project_board_move(&mut b, 1, 0, 3));
    assert!(!project_board_move(&mut b, 3, 0, 1));
    assert_eq!(b.columns[1].cards.len(), 1);
}

#[test]
fn project_boards_find_cards_and_columns_by_id() {
    let b = board_of(concat!(
        "{\"columns\":[",
        "{\"id\":null,\"name\":\"No Status\",\"count\":0,\"items\":[]},",
        "{\"id\":\"t\",\"name\":\"Todo\",\"count\":2,\"items\":[{\"id\":\"a\"},{\"id\":\"b\"}]},",
        "{\"id\":\"d\",\"name\":\"Done\",\"count\":1,\"items\":[{\"id\":\"c\"}]}]}"
    ));
    assert_eq!(project_board_find(&b, "b"), Some((1, 1)));
    assert_eq!(project_board_find(&b, "c"), Some((2, 0)));
    assert_eq!(project_board_find(&b, "z"), None);
    assert_eq!(project_board_find(&b, ""), None);
    // A move's null columnId is the "No Status" column.
    assert_eq!(project_board_column(&b, None), Some(0));
    assert_eq!(project_board_column(&b, Some("d")), Some(2));
    assert_eq!(project_board_column(&b, Some("x")), None);
}

#[test]
fn project_option_colours_are_githubs_names() {
    let rgb = project_color_rgb("GREEN").unwrap();
    assert!(rgb[1] > rgb[0] && rgb[1] > rgb[2]);
    assert!(project_color_rgb("purple").is_some());
    assert!(project_color_rgb("TEAL").is_none());
    assert!(project_color_rgb("").is_none());
}

#[test]
fn column_sums_drop_needless_decimals() {
    assert_eq!(project_sum_text(21.0), "21");
    assert_eq!(project_sum_text(5.5), "5.5");
    assert_eq!(project_sum_text(0.126), "0.13");
    assert_eq!(project_sum_text(-2.0), "-2");
}

#[test]
fn board_settings_are_read_from_their_github_address() {
    let valid = [
        "https://github.com/orgs/hq/projects/1",
        "https://github.com/orgs/hq/projects/1/",
        "https://github.com/orgs/hq/projects/1/views/2",
        "https://github.com/orgs/hq/projects/1/views/2/",
    ];
    for (i, url) in valid.iter().enumerate() {
        let setting = project_board_setting_from_url(url).unwrap();
        assert_eq!(setting.get("number").int_or(0), 1);
        assert_eq!(setting.get("view").int_or(0), if i < 2 { 0 } else { 2 });
    }
    let invalid = [
        "https://github.com/orgs/hq/projects/1/extra",
        "https://github.com/orgs/hq/projects/1/views/",
        "https://github.com/orgs/hq/projects/1/views/0",
        "https://github.com/orgs/hq/projects/1/views/2/extra",
        "https://github.com/orgs/hq/projects/1/views/2//",
        "https://github.com/orgs//projects/1",
    ];
    for url in invalid {
        assert!(project_board_setting_from_url(url).is_none(), "{url}");
    }
    let s = project_board_setting_from_url(" https://github.com/orgs/hq/projects/1/views/42?filterQuery=x ").unwrap();
    assert_eq!(s.get("owner").str(), Some("hq"));
    assert_eq!(s.get("ownerType").str(), Some("organization"));
    assert_eq!(s.get("number").int_or(0), 1);
    assert_eq!(s.get("view").int_or(0), 42);
    assert_eq!(project_board_setting_url(&s).as_deref(), Some("https://github.com/orgs/hq/projects/1/views/42"));
    let s = project_board_setting_from_url("github.com/users/ana/projects/3/").unwrap();
    assert_eq!(s.get("ownerType").str(), Some("user"));
    assert!(s.get("view").is_null());
    assert!(s.has_key("view"));
    assert_eq!(project_board_setting_url(&s).as_deref(), Some("https://github.com/users/ana/projects/3"));
    // The C's NULL address has no counterpart: the parser takes &str.
    let bad = [
        "",
        "hq/1",
        "https://github.com/hq/projects/1",
        "https://github.com/orgs/hq/projects/x",
        "https://github.com/orgs/hq/projects/0",
        "https://github.com/orgs//projects/1",
        "https://github.com/orgs/hq/projects/1/views/",
        "https://github.com/orgs/hq/projects/1/settings",
        "https://gitlab.com/orgs/hq/projects/1",
    ];
    for url in bad {
        assert!(project_board_setting_from_url(url).is_none(), "read {url}");
    }
    assert!(project_board_setting_url(&j("{\"owner\":\"\",\"number\":1}")).is_none());
    assert!(project_board_setting_url(&NULL).is_none());
}

// MARK: - Edits

fn check_names(text: &str, logins: bool, expected: &str) {
    assert_eq!(board_names_parse(text, logins).serialize(false), expected, "{text:?}");
}

#[test]
fn edited_names_are_split_trimmed_and_listed_once() {
    check_names("bug, good first issue ,,\r\nBug\nui", false, "[\"bug\",\"good first issue\",\"ui\"]");
    // The C's NULL text reads as "".
    check_names("", false, "[]");
    check_names(" , \n ", false, "[]");
    // A login may be typed with its @; a label keeps one.
    check_names("@nadin, Nadin, @, octocat", true, "[\"nadin\",\"octocat\"]");
    check_names("@release", false, "[\"@release\"]");
    // A quoted name keeps its commas, and "" in it is a quote.
    check_names("bug, \"needs: review, qa\" ,\"say \"\"hi\"\"\"", false, "[\"bug\",\"needs: review, qa\",\"say \\\"hi\\\"\"]");
    check_names("\"open, ", false, "[\"open,\"]");
}

#[test]
fn names_join_as_the_edit_box_shows_them() {
    assert_eq!(board_names_join(&["a".to_string(), "b c".to_string()]), "a, b c");
    assert_eq!(board_names_join(&[]), "");
    let label = |name: &str| PullLabel { name: name.into(), color: None };
    // The C's NULL name reads as "".
    let labels = [PullLabel { name: "bug".into(), color: Some("d73a4a".into()) }, label(""), label("ui")];
    assert_eq!(board_label_names_join(&labels), "bug, , ui");
    // A label with a comma is quoted, so saving the box unchanged sends it back as it was.
    let odd = [label("needs: review, qa"), label("\"x\""), label("ui")];
    let joined = board_label_names_join(&odd);
    assert_eq!(joined, "\"needs: review, qa\", \"\"\"x\"\"\", ui");
    check_names(&joined, false, "[\"needs: review, qa\",\"\\\"x\\\"\",\"ui\"]");
}

#[test]
fn review_list_keeps_what_waits_on_my_review() {
    let p = pulls(concat!(
        "[{\"number\":1,\"labels\":[{\"name\":\"requires-dev-review\"}],\"assignees\":[]},",
        "{\"number\":2,\"labels\":[{\"name\":\"Requires-Dev-Review\"}],\"assignees\":[\"Me\"]},",
        "{\"number\":3,\"labels\":[{\"name\":\"requires-dev-review\"}],\"stack\":{\"id\":7,\"position\":1,\"total\":3}},",
        "{\"number\":4,\"labels\":[{\"name\":\"requires-dev-review\"}],\"stack\":{\"id\":7,\"position\":2,\"total\":3}},",
        "{\"number\":5,\"labels\":[{\"name\":\"feedback-implemented\"}],\"reviewers\":[{\"user\":\"me\",\"state\":\"changes_requested\"}],",
        "\"stack\":{\"id\":7,\"position\":2,\"total\":2},\"assignees\":[\"me\"]},",
        "{\"number\":6,\"labels\":[{\"name\":\"feedback-implemented\"}],\"reviewers\":[{\"user\":\"someone\",\"state\":\"requested\"}]},",
        "{\"number\":7,\"labels\":[{\"name\":\"bug\"}],\"reviewers\":[{\"user\":\"me\",\"state\":\"requested\"}]},",
        "{\"number\":8,\"labels\":[{\"name\":\"requires-dev-review\"}],\"stack\":{\"id\":7,\"position\":3,\"total\":3}}]"
    ));
    assert_eq!(p.len(), 8);
    let numbers = |rows: Vec<usize>| rows.iter().map(|&i| p[i].number).collect::<Vec<_>>();
    assert_eq!(numbers(pulls_review_list(&p, "me")), [1, 3, 4, 5, 8]);
    assert_eq!(numbers(pulls_review_list(&p, "someone")), [1, 2, 3, 4, 6, 8]);
    // No login, no list (the C's NULL login reads as "").
    assert!(pulls_review_list(&p, "").is_empty());
    assert!(pulls_review_list(&[], "me").is_empty());
}

#[test]
fn assign_me_adds_or_takes_off_the_login() {
    let assignees = ["octocat".to_string(), "Nadin".to_string()];
    let (out, added) = board_assignees_toggle(&assignees, "nadin");
    assert_eq!(out.serialize(false), "[\"octocat\"]");
    assert!(!added);
    let (out, added) = board_assignees_toggle(&assignees[..1], "nadin");
    assert_eq!(out.serialize(false), "[\"octocat\",\"nadin\"]");
    assert!(added);
    assert_eq!(board_assignees_toggle(&[], "nadin").0.serialize(false), "[\"nadin\"]");
}

#[test]
fn advertised_review_routes_as_action() {
    let catalog = j("[{\"id\":\"review\",\"label\":\"Code review\",\"binary\":\"claude\",\"hint\":\"Current review\"}]");
    let actions = board_actions_offered(&catalog, None, 0);
    let copy = actions.iter().find(|a| a.id == "review").unwrap().clone();
    assert!(copy.advertised);
    assert_eq!(copy.binary.as_deref(), Some("claude"));
    assert_eq!(copy.hint, "Current review");
    assert_eq!(board_action_operation(&copy), "action");
    let args = board_action_arguments(&copy, "o/r", 12, Some("ignored-branch"), None);
    assert_eq!(args.count(), 3);
    assert_eq!(args.get("action").str(), Some("review"));
    assert!(args.get("branch").is_null());
    assert_eq!(args.get("prNumber").int_or(0), 12);
}

// MARK: - From tests/core_tests.c

fn shared_board() -> Json {
    j(concat!(
        "{\"author\":\"TheBot\",\"pulls\":[",
        "{\"number\":7,\"title\":\"Add invoices\",\"branch\":\"feat/invoices\",\"baseBranch\":\"main\",\"draft\":false,\"author\":\"thebot\",\"assignees\":[\"ana\"],",
        "\"reviewers\":[{\"user\":\"Ana\",\"state\":\"requested\"},{\"user\":\"luis\",\"state\":\"approved\"}],",
        "\"labels\":[{\"name\":\"Has-Conflicts\",\"color\":\"d93f0b\"},{\"name\":\"backend\",\"color\":\"zzz\"}],",
        "\"issues\":[{\"number\":3,\"title\":\"Invoices\",\"state\":\"closed\",\"stateReason\":\"not_planned\",\"repo\":\"acme/other\",\"labels\":[]}],",
        "\"mergeable\":\"unknown\",\"checks\":\"failure\",\"reviewDecision\":\"review_required\",\"recommended\":\"solve-conflicts\",\"updatedAt\":\"2026-09-28T15:55:49Z\"},",
        "{\"number\":8,\"title\":\"Fix login\",\"branch\":\"fix/login\",\"author\":\"ana\",\"labels\":[{\"name\":\"feedback-given\",\"color\":\"fbca04\"},{\"name\":\"backend\"}],",
        "\"reviewers\":[{\"user\":\"luis\",\"state\":\"commented\"}],\"mergeable\":\"conflicting\",\"checks\":\"pending\",\"updatedAt\":\"2026-09-28T15:55:49.120Z\"},",
        "{\"number\":9,\"title\":\"Docs\",\"branch\":\"docs\",\"author\":\"luis\",\"mergeable\":\"mergeable\"},",
        "{\"title\":\"No number\"}],",
        "\"issues\":[",
        "{\"number\":20,\"title\":\"Child\",\"author\":\"ana\",\"labels\":[],\"parent\":{\"number\":21,\"title\":\"Epic\",\"repo\":\"o/r\"},\"pulls\":[{\"number\":8,\"title\":\"Fix login\",\"draft\":true,\"repo\":\"o/r\"}]},",
        "{\"number\":21,\"title\":\"Epic\",\"labels\":[{\"name\":\"backend\"}],\"subIssues\":{\"total\":3,\"completed\":1,\"open\":2}},",
        "{\"number\":22,\"title\":\"Elsewhere\",\"parent\":{\"number\":21,\"title\":\"Theirs\",\"repo\":\"acme/other\"}},",
        "{\"number\":23,\"title\":\"Loop a\",\"parent\":{\"number\":24,\"title\":\"Loop b\"}},",
        "{\"number\":24,\"title\":\"Loop b\",\"parent\":{\"number\":23,\"title\":\"Loop a\"}}]}"
    ))
}

#[test]
fn board_rows_read_labels_conflicts_and_what_each_asks_for() {
    let b = shared_board();
    let p = pull_summaries_parse(b.get("pulls"));
    assert_eq!(p.iter().map(|p| p.number).collect::<Vec<_>>(), [7, 8, 9]);
    assert_eq!(p[0].labels.len(), 2);
    assert_eq!(p[0].labels[0].name, "Has-Conflicts");
    assert_eq!(p[0].labels[1].name, "backend");
    assert_eq!(pull_label_rgb(&p[0].labels[0]), Some([0xd9, 0x3f, 0x0b]));
    assert!(pull_label_rgb(&p[0].labels[1]).is_none());
    assert!(!pull_conflicting(&p[0]) && pull_has_conflicts(&p[0]) && pull_checks_failed(&p[0]));
    assert!(pull_conflicting(&p[1]) && pull_awaits_feedback(&p[1]) && !pull_checks_failed(&p[1]));
    assert!(!pull_has_conflicts(&p[2]) && p[2].checks.is_none() && p[2].labels.is_empty());
    assert_eq!(p[0].recommended.as_deref(), Some("solve-conflicts"));
    assert_eq!(p[0].reviewers.len(), 2);
    assert_eq!(p[0].reviewers[0].state, "requested");
    assert_eq!(p[0].reviewers[1].state, "approved");
    assert!(p[0].updated_at.is_some() && p[1].updated_at.is_some() && p[2].updated_at.is_none());
    assert!(p[0].issues.len() == 1 && board_link_not_planned(&p[0].issues[0]));
    assert_eq!(board_link_reference(&p[0].issues[0], "o/r"), "acme/other#3");
    assert_eq!(p[0].raw.get("branch").str(), Some("feat/invoices"));
}

#[test]
fn board_filter_counts_each_picker_against_the_others() {
    let b = shared_board();
    let p = pull_summaries_parse(b.get("pulls"));
    let rows = pull_rows(&p);
    let texts = |o: Vec<FilterOption>, value: bool| {
        o.iter().map(|o| format!("{} {}", if value { &o.value } else { &o.text }, o.count)).collect::<Vec<_>>().join(",")
    };
    let mut f = board_filter_opening("TheBot", &rows);
    assert_eq!(f.author, "thebot");
    assert_eq!(passing_numbers(&f, &p, None), "7");
    assert_eq!(texts(board_filter_options(&f, FilterKind::Author, &rows), false), "ana 1,luis 1,thebot 1");
    assert_eq!(texts(board_filter_options(&f, FilterKind::Label, &rows), true), "backend 1,has-conflicts 1");
    board_filter_set(&mut f, FilterKind::Author, "");
    board_filter_set(&mut f, FilterKind::Label, "Backend");
    assert_eq!(passing_numbers(&f, &p, None), "7,8");
    assert_eq!(texts(board_filter_options(&f, FilterKind::Reviewer, &rows), false), "Ana 1,luis 2");
    board_filter_set(&mut f, FilterKind::Reviewer, "ANA");
    assert_eq!(passing_numbers(&f, &p, None), "7");
    // A pick the other filters have emptied still lists itself, so the board can be widened again.
    board_filter_set(&mut f, FilterKind::Author, "luis");
    assert_eq!(passing_numbers(&f, &p, None), "");
    let o = board_filter_options(&f, FilterKind::Reviewer, &rows);
    assert_eq!(o, [FilterOption { value: "ana".into(), text: "ana".into(), count: 0 }]);
    assert!(board_filter_is_on(&f));
    assert!(!board_filter_is_on(&board_filter_opening("ghost", &rows)));
    assert!(!board_filter_is_on(&board_filter_opening("", &rows)));
}

#[test]
fn board_offers_the_errands_a_pull_request_is_in_a_state_for() {
    let b = shared_board();
    let p = pull_summaries_parse(b.get("pulls"));
    let has = |a: &[BoardAction], id: &str| a.iter().any(|a| a.id == id);
    assert_eq!(
        action_ids(&board_actions_offered(&NULL, Some(&p[0]), 0)),
        "run,review,solve-conflicts,fix-checks,custom-feedback,test-sheet,test-run,pr-body-summary,delete-self-comments"
    );
    assert_eq!(
        action_ids(&board_actions_offered(&NULL, Some(&p[1]), 0)),
        "run,review,solve-conflicts,implement-feedback,custom-feedback,test-sheet,test-run,pr-body-summary,delete-self-comments"
    );
    let a = board_actions_offered(&NULL, Some(&p[2]), 0);
    assert!(!has(&a, "solve-conflicts") && !has(&a, "fix-checks") && !has(&a, "implement-feedback"));
    assert!(has(&board_actions_offered(&NULL, Some(&p[2]), 1), "fix-checks"));
    assert!(has(&board_actions_offered(&NULL, None, 0), "solve-conflicts"));
    let catalog = j(concat!(
        "[{\"id\":\"custom-feedback\",\"label\":\"Give feedback\",\"hint\":\"h\",\"input\":{\"label\":\"Tell it\",\"placeholder\":\"e.g.\",\"required\":true}},",
        "{\"id\":\"label-pull\",\"label\":\"Label it\",\"icon\":\"x\",\"hint\":\"Tag it\",\"input\":null},{\"label\":\"No id\"},",
        "{\"id\":\"qa\",\"label\":\"QA\"},{\"id\":\"test-sheet\",\"label\":\"Test sheet\"},{\"id\":\"test-run\",\"label\":\"Run test sheet\"}]"
    ));
    let a = board_actions_offered(&catalog, Some(&p[2]), 0);
    let last = a.last().unwrap();
    assert_eq!(last.id, "label-pull");
    assert_eq!(board_action_operation(last), "action");
    assert!(!has(&a, "qa") && has(&a, "test-sheet") && has(&a, "test-run"));
    // Run and Review are always there; an errand the server does not list is not offered.
    assert!(has(&a, "run") && has(&a, "review") && has(&a, "custom-feedback"));
    assert!(!has(&a, "pr-body-summary") && !has(&a, "delete-self-comments"));
    let feedback = a.iter().find(|a| a.id == "custom-feedback").unwrap();
    assert!(feedback.has_input);
    assert_eq!(feedback.input.label.as_deref(), Some("Tell it"));
    let args = board_action_arguments(feedback, "o/r", 9, Some("docs"), Some(" Use 404 \n"));
    assert_eq!(args.count(), 4);
    assert_eq!(args.get("repo").str(), Some("o/r"));
    assert_eq!(args.get("prNumber").num_or(0.0), 9.0);
    assert_eq!(args.get("input").str(), Some("Use 404"));
    assert_eq!(args.get("action").str(), Some("custom-feedback"));
    let (run, solve, review) = (known("run"), known("solve-conflicts"), known("review"));
    assert_eq!(board_action_operation(run), "serve_pull");
    assert_eq!(board_action_operation(solve), "action");
    assert_eq!(board_action_operation(review), "review");
    let args = board_action_arguments(solve, "o/r", 9, Some("docs"), None);
    assert_eq!(args.count(), 3);
    assert_eq!(args.get("action").str(), Some("solve-conflicts"));
    assert!(board_action_timeout_ms(run) == 170000 && board_action_timeout_ms(review) == 0);
    let args = board_action_arguments(review, "o/r", 9, Some("docs"), Some("ignored"));
    assert_eq!(args.count(), 3);
    assert_eq!(args.get("branch").str(), Some("docs"));
    assert!(args.get("action").is_null());
    assert_eq!(board_action_arguments(run, "o/r", 9, Some("docs"), None).count(), 2);
}

#[test]
fn issues_nest_under_their_epic_and_word_their_own_session() {
    let b = shared_board();
    let issues = issue_summaries_parse(b.get("issues"));
    assert_eq!(issues.len(), 5);
    let rows = issues_nested(&issues, "o/r");
    let s = rows.iter().map(|r| format!("{}:{}", issues[r.index].number, r.depth)).collect::<Vec<_>>().join(",");
    // A child follows its epic; one whose epic is elsewhere, and a loop of parents, stay flat and are drawn once.
    assert_eq!(s, "21:0,20:1,22:0,23:0,24:1");
    assert!(issue_is_epic(&issues[1]) && issues[1].sub_issues_done == 1 && !issue_is_epic(&issues[0]));
    assert!(issues[0].pulls.len() == 1 && issues[0].pulls[0].number == 8 && issues[0].pulls[0].draft);
    let rows = issues_nested(&issues[..1], "o/r");
    assert!(rows.len() == 1 && rows[0].depth == 0);
    let prompt = issue_prompt(&issues[0], "o/r");
    assert!(prompt.starts_with("Issue #20: Child\n"));
    assert!(prompt.contains("gh issue view 20 --repo o/r --comments"));
    assert!(prompt.contains("sub-issue of o/r#21 (Epic)"));
    assert!(prompt.contains("`Closes #20`"));
    assert!(issue_prompt(&issues[2], "o/r").contains("sub-issue of acme/other#21"));
    assert!(!issue_prompt(&issues[1], "o/r").contains("sub-issue of"));
}

#[test]
fn review_status_and_stacks() {
    let reviews = j("[{\"state\":\"COMMENTED\"},{\"state\":\"approved\"}]");
    assert_eq!(review_status(None, &reviews), ReviewStatus::Approved);
    assert_eq!(review_status(Some("changes_requested"), &reviews), ReviewStatus::ChangesRequested);
    assert_eq!(review_status(Some("review_required"), &NULL), ReviewStatus::Requested);
    assert_eq!(review_status(None, &NULL), ReviewStatus::None);
    let stacks = j("{\"5\":[{\"number\":1,\"title\":\"Base\",\"depth\":1},{\"number\":2,\"title\":\"Top\",\"depth\":2,\"draft\":true}]}");
    let mut sp = stack_position_parse(&j("{\"id\":5,\"position\":2,\"total\":2}"), &stacks).unwrap();
    assert!(sp.chain.len() == 2 && sp.chain[1].draft);
    assert_eq!(stack_position_label(&sp, 0), "2/2");
    assert_eq!(stack_position_label(&sp, 1), "1/2");
    // The board's rows lend each item its branch and the bottom its base; the saved form keeps them, and the overview lists the top first.
    let rs = pulls(
        "[{\"number\":1,\"branch\":\"feature/base\",\"baseBranch\":\"master\"},{\"number\":2,\"branch\":\"feature/top\",\"baseBranch\":\"feature/base\"}]",
    );
    assert_eq!(rs.len(), 2);
    stack_position_branches(&mut sp, &rs);
    assert_eq!(sp.chain[0].branch.as_deref(), Some("feature/base"));
    assert_eq!(sp.chain[1].branch.as_deref(), Some("feature/top"));
    assert_eq!(sp.base.as_deref(), Some("master"));
    assert_eq!(stack_position_top_first(&sp), [1, 0]);
    let back = stack_position_restore(&stack_position_json(&sp)).unwrap();
    assert!(back.position == 2 && back.total == 2 && back.chain.len() == 2 && back.chain[1].draft);
    assert_eq!(back.base.as_deref(), Some("master"));
    assert_eq!(back.chain[1].branch.as_deref(), Some("feature/top"));
    assert_eq!(back.chain[0].title, "Base");
    // A partial chain whose bottom is out of view has no known base.
    sp.partial = true;
    sp.base = None;
    sp.chain[0].depth = 2;
    sp.chain[1].depth = 3;
    stack_position_branches(&mut sp, &rs);
    assert!(sp.base.is_none());
    assert!(safe_web_url("https://github.com/o/r/pull/1") && !safe_web_url("http://github.com"));
    assert!(!safe_web_url("https://user@evil.example") && !safe_web_url("https://"));
}
