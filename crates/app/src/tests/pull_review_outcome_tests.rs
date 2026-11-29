//! Port of tests/app_pull_review_outcome_tests.c: the review outcome, the security pass and the approvals at the head of
//! the Code reviews tab, and an opened review's own security pass.

use crate::doc::Doc;
use crate::screens::pulls::internal::*;
use crate::screens::pulls::pull_reviews::reviews_load;
use crate::screens::{Cx, ScreenRef};
use crate::store::with_store;
use crate::testing::{self, ScreenFixture};
use briareus_core::models::{Project, Route};

const REVIEWS: &str = "\"codeReviews\":[{\"id\":20,\"status\":\"completed\",\"handlingStatus\":\"pending\",\"findings\":[{\"id\":99,\"severity\":\"low\",\
    \"title\":\"Historical duplicate\",\"shouldFix\":\"fix\",\"verification\":\"confirmed\"}]}]";

fn outcome_read() -> String {
    format!(
        "{{{REVIEWS},\"reviewOutcome\":{{\"outcome\":\"changes_required\",\"enforced\":true,\"status\":{{\"published\":false}},\
         \"reasons\":[{{\"code\":\"fix_required\",\"effect\":\"changes_required\",\"message\":\"Fix the guard first\"}}],\
         \"approvals\":{{\"enabled\":true,\"result\":\"pending\",\"tier\":\"high\",\"required\":2,\"valid\":1,\"explanation\":\"Needs two people.\"}}}},\
         \"reviewRounds\":{{\"limit\":3,\"used\":2}}}}"
    )
}

fn routes() -> Vec<Route> {
    let r = |m: &str, p: &str, a: &str| Route { method: m.into(), path: p.into(), access: a.into() };
    vec![
        r("GET", "/pulls/{number}/code-reviews", "read"),
        r("PATCH", "/pulls/{number}/code-reviews/{reviewId}", "manage"),
        r("PATCH", "/pulls/{number}/code-reviews/{reviewId}/findings/{findingId}", "manage"),
    ]
}

fn with<R>(s: &ScreenRef, f: impl FnOnce(&mut PullScreen, &Cx) -> R) -> R {
    s.with_as::<PullScreen, R>(f).expect("the pull request screen is not busy")
}

fn load(s: &ScreenRef, refresh: bool) {
    with(s, |p, cx| reviews_load(p, cx, refresh));
}

fn setup(reviews: &str) -> (ScreenFixture, ScreenRef) {
    let mut f = ScreenFixture::new(routes());
    f.set_permission("manage");
    with_store(|st| st.device.id = "device".into());
    let project = Project { repo: "o/r".into(), ..Default::default() };
    let s = crate::screens::pulls::pull_detail_new(&project, 12, None, None);
    f.mount(&s);
    with(&s, |p, _| {
        p.tab = PR_TAB_CODE_REVIEWS;
        p.shown = true;
        p.reviews.visible = true;
    });
    f.state().read_response = Some(reviews.to_string());
    load(&s, false);
    f.pump(1);
    (f, s)
}

fn cleanup(f: ScreenFixture, s: ScreenRef) {
    s.destroy();
    drop(f);
}

fn draw(s: &ScreenRef, d: &mut Doc) {
    d.begin(1200);
    s.with(|s, cx| s.layout(cx, d)).expect("the screen is not busy");
    d.end();
}

fn contains(d: &Doc, text: &str) -> bool {
    d.items.iter().any(|i| i.text.as_deref().is_some_and(|t| t.contains(text)))
}

fn count_text(d: &Doc, text: &str) -> usize {
    d.items.iter().filter(|i| i.text.as_deref() == Some(text)).count()
}

fn act(s: &ScreenRef, action: i32, arg: isize) {
    testing::action(s, action, arg);
}

fn has_outcome(s: &ScreenRef) -> bool {
    with(s, |p, _| p.reviews.outcome.is_some())
}

#[test]
fn the_outcome_heads_the_tab_and_follows_each_answer() {
    let (f, s) = setup(&outcome_read());
    let mut d = Doc::new();
    draw(&s, &mut d);
    assert!(contains(&d, "Review outcome: Changes required"));
    assert!(contains(&d, "2 of 3 rounds"));
    assert!(contains(&d, "Fix the guard first"));
    assert!(contains(&d, "1 of 2 approvals"));
    assert!(contains(&d, "Needs two people."));
    assert!(contains(&d, "briareus/code-review"));
    // A handling save answers neither the outcome nor the rounds: both stay.
    f.state().write_response =
        Some("{\"review\":{\"id\":20,\"status\":\"completed\",\"handlingStatus\":\"handled\",\"findings\":[]}}".into());
    act(&s, ACT_REVIEW_ROW, 20);
    act(&s, ACT_REVIEW_HANDLING, 20);
    f.pump(1);
    act(&s, ACT_REVIEW_BACK, 0);
    draw(&s, &mut d);
    assert!(contains(&d, "Review outcome: Changes required"));
    assert!(contains(&d, "2 of 3 rounds"));
    // A verdict save answers a fresh outcome, which replaces the old one and keeps the rounds.
    f.state().read_response = Some(outcome_read());
    load(&s, true);
    f.pump(1);
    act(&s, ACT_REVIEW_ROW, 20);
    act(&s, ACT_REVIEW_EDIT, 99);
    act(&s, ACT_REVIEW_VERDICT, 3);
    f.state().write_response = Some(
        "{\"finding\":{\"id\":99,\"severity\":\"low\",\"title\":\"Historical duplicate\",\"verification\":\"confirmed\"},\
         \"reviewOutcome\":{\"outcome\":\"passed\",\"ready\":true}}"
            .into(),
    );
    act(&s, ACT_REVIEW_SAVE, 0);
    f.pump(1);
    assert_eq!(f.writes(), 2);
    assert!(has_outcome(&s));
    act(&s, ACT_REVIEW_BACK, 0);
    draw(&s, &mut d);
    assert!(contains(&d, "Review outcome: Passed"));
    assert!(contains(&d, "2 of 3 rounds"));
    assert!(!contains(&d, "Fix the guard first"));
    // A verdict save without an outcome leaves none standing until the next read.
    act(&s, ACT_REVIEW_ROW, 20);
    act(&s, ACT_REVIEW_EDIT, 99);
    act(&s, ACT_REVIEW_VERDICT, 0);
    f.state().write_response = Some(
        "{\"finding\":{\"id\":99,\"severity\":\"low\",\"title\":\"Historical duplicate\",\"shouldFix\":\"fix\",\"verification\":\"confirmed\"}}"
            .into(),
    );
    act(&s, ACT_REVIEW_SAVE, 0);
    f.pump(1);
    act(&s, ACT_REVIEW_BACK, 0);
    draw(&s, &mut d);
    assert!(!contains(&d, "Review outcome"));
    assert!(!has_outcome(&s));
    assert_eq!(f.reads(), 2);
    cleanup(f, s);
}

#[test]
fn an_older_server_shows_no_outcome() {
    let (f, s) = setup(&format!("{{{REVIEWS}}}"));
    let mut d = Doc::new();
    draw(&s, &mut d);
    assert!(!has_outcome(&s));
    assert!(!contains(&d, "Review outcome"));
    // An empty list with an outcome still shows it, above the empty note.
    f.state().read_response = Some(
        "{\"codeReviews\":[],\"reviewOutcome\":{\"outcome\":\"pending\",\"reasons\":[{\"code\":\"no_review\",\"effect\":\"pending\",\"message\":\"No review yet\"}]}}"
            .into(),
    );
    load(&s, true);
    f.pump(1);
    draw(&s, &mut d);
    assert!(contains(&d, "Review outcome: Pending"));
    assert!(contains(&d, "No review yet"));
    assert!(contains(&d, "No stored code reviews"));
    // A malformed list keeps what was shown.
    f.state().read_response = Some("{\"codeReviews\":null,\"reviewOutcome\":{\"outcome\":\"passed\"}}".into());
    load(&s, true);
    f.pump(1);
    draw(&s, &mut d);
    assert!(contains(&d, "Review outcome: Pending"));
    cleanup(f, s);
}

#[test]
fn the_security_pass_shows_in_full_under_the_outcome() {
    let (f, s) = setup(&format!(
        "{{{REVIEWS},\"reviewOutcome\":{{\"outcome\":\"changes_required\",\"security\":{{\"policy\":\"required\",\
         \"result\":\"failed\",\"blocking\":true,\"requiredByRisk\":\"high\",\"headSha\":\"abcdef1234567\",\"stage\":\"completed\",\
         \"reasons\":[{{\"code\":\"fix_required\",\"effect\":\"failed\",\"message\":\"Fix the logged token\"}}],\
         \"coverage\":{{\"categories\":[{{\"id\":\"secrets\",\"applicable\":true,\"assessment\":\"A token is logged.\",\"findings\":1}}],\
         \"entries\":[{{\"id\":\"s1\",\"severity\":\"high\",\"title\":\"Token in the log\",\"filePath\":\"core/api.c\",\"startLine\":42}}]}},\
         \"counts\":{{\"findings\":1,\"fix\":1}}}}}}}}"
    ));
    let mut d = Doc::new();
    draw(&s, &mut d);
    assert!(contains(&d, "Failed \u{b7} required"));
    assert!(contains(&d, "high risk tier"));
    assert!(contains(&d, "Pass completed on abcdef1"));
    assert!(contains(&d, "1 finding \u{b7} 1 to fix"));
    assert!(contains(&d, "Fix the logged token"));
    assert!(contains(&d, "Token in the log"));
    assert!(contains(&d, "core/api.c:42"));
    // What the pass examined is folded until it is opened.
    assert!(!contains(&d, "A token is logged."));
    assert!(contains(&d, "What the pass examined"));
    act(&s, ACT_REVIEW_SECURITY, 0);
    draw(&s, &mut d);
    assert!(contains(&d, "Secrets"));
    assert!(contains(&d, "Applies \u{b7} 1 finding"));
    assert!(contains(&d, "A token is logged."));
    // A project whose policy is off ran no pass: no block.
    f.state().read_response = Some(format!(
        "{{{REVIEWS},\"reviewOutcome\":{{\"outcome\":\"passed\",\"security\":{{\"policy\":\"off\",\"result\":\"not_required\"}}}}}}"
    ));
    load(&s, true);
    f.pump(1);
    draw(&s, &mut d);
    assert!(contains(&d, "Review outcome: Passed"));
    assert!(!contains(&d, "What the pass examined"));
    assert!(!contains(&d, "Token in the log"));
    cleanup(f, s);
}

/// Review 21 ran a required security pass that failed, with a coverage record and one security finding; review 20 ran
/// none under a policy that is off.
const SECURITY_REVIEWS: &str = "{\"codeReviews\":[\
    {\"id\":21,\"status\":\"completed\",\"security\":{\"policy\":\"required\",\"result\":\"failed\",\"blocking\":true,\"stage\":\"completed\",\
    \"reasons\":[{\"code\":\"fix_required\",\"effect\":\"failed\",\"message\":\"Fix the logged token\"}],\
    \"coverage\":{\"findings\":1,\"categories\":[{\"id\":\"secrets\",\"applicable\":true,\"assessment\":\"Checked the logger\",\"findings\":1},\
    {\"id\":\"dependencies\",\"applicable\":false,\"assessment\":\"No manifest changed\",\"findings\":0}],\
    \"entries\":[{\"id\":1,\"category\":\"secrets\",\"severity\":\"high\",\"title\":\"Token logged\",\"filePath\":\"app/x.c\",\"startLine\":12,\"claim\":\"f-3\"}],\
    \"claims\":[{\"findingRef\":\"f-7\",\"status\":\"fixed\",\"evidence\":\"Guard added\"}]},\
    \"counts\":{\"findings\":1,\"fix\":1}},\
    \"findings\":[{\"id\":101,\"severity\":\"high\",\"title\":\"Token logged\",\"security\":true,\"shouldFix\":\"fix\"},\
    {\"id\":102,\"severity\":\"low\",\"title\":\"Naming\",\"security\":false}]},\
    {\"id\":20,\"status\":\"completed\",\"security\":{\"policy\":\"off\",\"result\":\"not_required\",\"stage\":null},\"findings\":[]}]}";

#[test]
fn an_opened_review_unfolds_its_own_security_pass() {
    let (f, s) = setup(SECURITY_REVIEWS);
    let mut d = Doc::new();
    act(&s, ACT_REVIEW_ROW, 21);
    draw(&s, &mut d);
    assert!(contains(&d, "Security review \u{b7} Failed \u{b7} required"));
    assert!(!contains(&d, "Checked the logger"));
    // The security finding says so in the table and in the inspector; the other one does not.
    assert_eq!(count_text(&d, "Security"), 1);
    assert!(contains(&d, "Security finding"));
    act(&s, ACT_REVIEW_SECURITY, 21);
    draw(&s, &mut d);
    assert!(contains(&d, "Pass completed"));
    assert!(contains(&d, "1 finding \u{b7} 1 to fix"));
    assert!(contains(&d, "Fix the logged token"));
    assert!(contains(&d, "Checked the logger"));
    assert!(contains(&d, "Does not apply"));
    assert!(contains(&d, "No manifest changed"));
    assert!(contains(&d, "Findings the pass recorded (1)"));
    assert!(contains(&d, "app/x.c:12"));
    assert!(contains(&d, "Raises f-3 again"));
    assert!(contains(&d, "f-7: fixed \u{b7} Guard added"));
    act(&s, ACT_REVIEW_FINDING, 102);
    draw(&s, &mut d);
    assert!(!contains(&d, "Security finding"));
    // Folding hides the detail without touching the pull request's block; a review that ran no pass shows no section.
    act(&s, ACT_REVIEW_SECURITY, 21);
    draw(&s, &mut d);
    assert!(!contains(&d, "Checked the logger"));
    assert!(!with(&s, |p, _| p.reviews.security_open));
    act(&s, ACT_REVIEW_BACK, 0);
    act(&s, ACT_REVIEW_ROW, 20);
    draw(&s, &mut d);
    assert!(!contains(&d, "Security review"));
    assert!(!contains(&d, "Checked the logger"));
    cleanup(f, s);
}
