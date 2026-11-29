//! Port of tests/app_common_tests.c (common.c): the labels, glyphs and badges the screens share, the poller's backoff
//! bookkeeping, the shared pull-list cooldowns (from tests/app_pulls_tests.c), and the shared rows laid out headless.
//!
//! The C suite's terminal, settings-selection and text-selection cases belong to other modules' suites.

use crate::canvas::font_height;
use crate::common::*;
use crate::doc::{BadgeSpec, ButtonSpec, ButtonStyle, Doc};
use crate::store::with_store;
use crate::theme::{FontId, Palette, StatusKind, draw_chip, rgb, set_theme, theme};
use briareus_core::board::{BoardLink, IssueSummary, PullLabel, PullSummary, ReviewStatus};
use briareus_core::api::{ApiError, ApiErrorKind};
use briareus_core::json::Json;
use briareus_core::models::Session;

/// A label as GitHub sends one.
fn label(name: &str, color: Option<&str>) -> PullLabel {
    PullLabel { name: name.to_string(), color: color.map(str::to_string) }
}

/// A palette whose colours differ, so a test can tell which one a row took (`theme_init` belongs to theme.rs).
fn ensure_theme() {
    if theme().canvas != 0 {
        return;
    }
    let mut p = Palette::default();
    let colors: [&mut u32; 17] = [
        &mut p.canvas,
        &mut p.sidebar,
        &mut p.raise,
        &mut p.line,
        &mut p.ink,
        &mut p.muted,
        &mut p.accent,
        &mut p.accent_dim,
        &mut p.ok,
        &mut p.warn,
        &mut p.danger,
        &mut p.secondary,
        &mut p.tertiary,
        &mut p.success,
        &mut p.warning,
        &mut p.elevated,
        &mut p.text,
    ];
    for (i, c) in colors.into_iter().enumerate() {
        *c = 0x010101 * (i as u32 + 1);
    }
    set_theme(p);
}

fn session_from(json: &str) -> Session {
    Session::parse(&Json::parse_str(json).expect("json")).expect("session")
}

/// The first item whose text is `text`.
fn item_with_text(doc: &Doc, text: &str) -> Option<usize> {
    doc.items.iter().position(|i| i.text.as_deref() == Some(text))
}

fn logins(names: &[&str]) -> Vec<String> {
    names.iter().map(|s| s.to_string()).collect()
}

#[test]
fn settings_form_shortcut_characters_preserve_editing_and_multiline_enter() {
    for multiline in [false, true] {
        assert!(form_shortcut_character('\t', multiline));
        assert!(form_shortcut_character('\u{13}', multiline));
        assert!(form_shortcut_character('\u{01}', multiline));
        assert!(form_shortcut_character('\u{1B}', multiline));
        assert!(!form_shortcut_character('s', multiline));
        assert!(!form_shortcut_character('\u{16}', multiline));
        assert!(!form_shortcut_character('\n', multiline));
    }
    assert!(form_shortcut_character('\r', false));
    assert!(!form_shortcut_character('\r', true));
}

// MARK: - Labels

#[test]
fn session_subtitle_is_status_and_model() {
    assert_eq!(session_subtitle(&session_from(r#"{"id":"s1","status":"waiting","model":"opus"}"#)), "Waiting \u{B7} opus");
    assert_eq!(session_subtitle(&session_from(r#"{"id":"s2","status":"idle"}"#)), "Idle");
    assert_eq!(session_subtitle(&session_from(r#"{"id":"s3","status":"running","model":""}"#)), "Running");
}

#[test]
fn people_lists_logins_up_to_a_limit() {
    let all = logins(&["ana", "bo", "cy", "di"]);
    assert_eq!(people(&all[..1], 2), "@ana");
    assert_eq!(people(&all[..2], 2), "@ana, @bo");
    assert_eq!(people(&all[..3], 2), "@ana, @bo +1");
    assert_eq!(people(&all, 2), "@ana, @bo +2");
    assert_eq!(people(&all, 10), "@ana, @bo, @cy, @di");
    assert_eq!(people(&all[..0], 2), "");
}

// MARK: - Colours and glyphs

#[test]
fn label_colour_is_githubs_hex_or_secondary() {
    ensure_theme();
    assert_eq!(label_color(&label("bug", Some("d73a4a"))), rgb(0xd7, 0x3a, 0x4a));
    assert_eq!(label_color(&label("x", Some("00FF7f"))), rgb(0x00, 0xff, 0x7f));
    for color in [None, Some("#d73a4a"), Some("fff"), Some("zzzzzz")] {
        assert_eq!(label_color(&label("n", color)), theme().secondary);
    }
}

#[test]
fn review_glyphs_and_colours() {
    ensure_theme();
    let t = theme();
    assert_eq!(review_glyph(ReviewStatus::Approved), ('\u{E73E}', t.success));
    assert_eq!(review_glyph(ReviewStatus::ChangesRequested), ('\u{E711}', t.danger));
    assert_eq!(review_glyph(ReviewStatus::Feedback), ('\u{E8BD}', t.warning));
    assert_eq!(review_glyph(ReviewStatus::Requested), ('\u{E823}', t.secondary));
    assert_eq!(review_glyph(ReviewStatus::None), ('\0', t.secondary));
}

// MARK: - Poller

#[test]
fn poller_counts_failures_and_keeps_retry_after() {
    let mut p = Poller { base_ms: 5000, ..Default::default() };
    p.finished(true, 7.0);
    assert_eq!(p.failures, 1);
    assert_eq!(p.retry_after, 7.0);
    p.finished(true, -1.0);
    assert_eq!(p.failures, 2);
    assert_eq!(p.retry_after, -1.0);
    p.finished(false, 30.0);
    assert_eq!(p.failures, 0);
    assert_eq!(p.retry_after, -1.0);
    assert!(!p.running);
}

#[test]
fn a_stopped_poller_never_fires() {
    let mut p = Poller { timer_id: 4, ..Default::default() };
    assert!(!p.fired(4));
    assert!(!p.fired(5));
    p.stop();
    assert!(!p.running);
    p.set_base(45000);
    assert_eq!(p.base_ms, 45000);
}

// MARK: - Pull list cooldowns (tests/app_pulls_tests.c)

fn account(server: &str, device: &str) {
    with_store(|s| {
        s.server = Some(server.to_string());
        s.device.id = device.to_string();
        s.cache = None;
    });
}

#[test]
fn failed_deadline_write_keeps_account_repository_cooldown() {
    // Without a cache the live deadline alone holds the cooldown, scoped by server, device and repository.
    account("https://a.example", "d1");
    let mut e = ApiError::new(ApiErrorKind::Http, 429, Some("Slow down"), 3600.0);
    let now = now_seconds();
    pulls_note_failure("o/r", &e, now);
    assert_eq!(pulls_retry_deadline("o/r"), now + 3600);
    e.retry_after = 60.0;
    pulls_note_failure("o/r", &e, now);
    assert_eq!(pulls_retry_deadline("o/r"), now + 3600);
    account("https://a.example", "d2");
    assert_eq!(pulls_retry_deadline("o/r"), 0);
    account("https://a.example", "d1");
    assert_eq!(pulls_retry_deadline("other/repo"), 0);
    account("https://b.example", "d1");
    assert_eq!(pulls_retry_deadline("o/r"), 0);
    account("https://a.example", "d1");
    pulls_note_failure("expired/repo", &e, now - 61);
    assert_eq!(pulls_retry_deadline("expired/repo"), 0);
    pulls_note_failure("no-cache/repo", &e, now);
    assert_eq!(pulls_retry_deadline("no-cache/repo"), now + 60);
    // A cancelled read says nothing about the server.
    pulls_note_failure("cancelled/repo", &ApiError::cancelled(), now);
    assert_eq!(pulls_retry_deadline("cancelled/repo"), 0);
    // The default 429 delay is a minute, and a success never shortens a cooldown.
    e.retry_after = -1.0;
    pulls_note_failure("slow/repo", &e, now);
    assert_eq!(pulls_retry_deadline("slow/repo"), now + 60);
    pulls_note_success("slow/repo");
    assert_eq!(pulls_retry_deadline("slow/repo"), now + 60);
}

#[test]
fn pull_list_cooldowns_are_saved_with_the_connection() {
    use briareus_core::cache::DiskCache;
    use std::sync::Arc;
    account("https://c.example", "d1");
    let dir = std::env::temp_dir().join(format!("briareus-pulls-retry-{}", std::process::id()));
    let cache = Arc::new(DiskCache::new(&dir));
    with_store(|s| s.cache = Some(cache.clone()));
    let now = now_seconds();
    pulls_note_failure("o/r", &ApiError::new(ApiErrorKind::Http, 503, Some("Unavailable"), 120.0), now);
    let key = "pulls-retry:https://c.example:d1:o/r";
    assert_eq!(cache.value(key).and_then(|v| v.get("until").num()), Some((now + 120) as f64));
    // A deadline saved by an earlier run counts without a live one.
    let mut saved = Json::object();
    saved.set_num("until", (now + 900) as f64);
    cache.store(&saved, "pulls-retry:https://c.example:d1:saved/repo");
    assert_eq!(pulls_retry_deadline("saved/repo"), now + 900);
    cache.remove_all();
    with_store(|s| s.cache = None);
}

#[test]
fn list_failure_backoff_without_a_cache_follows_the_streak() {
    account("https://c.example", "d1");
    let e = ApiError::new(ApiErrorKind::Http, 503, Some("Unavailable"), -1.0);
    let now = now_seconds();
    pulls_note_failure("o/r", &e, now - 120);
    pulls_note_failure("o/r", &e, now);
    assert_eq!(pulls_retry_deadline("o/r"), now + 4);
    pulls_note_success("o/r");
    assert_eq!(pulls_retry_deadline("o/r"), now + 4);
}

#[test]
fn pull_lists_are_dated_by_the_server_then_by_their_receipt() {
    let synced = Json::parse_str(r#"{"syncedAt":"2026-01-02T03:04:05Z","_receivedAt":5}"#).unwrap();
    assert_eq!(pulls_sync_time(&synced, true, 9), 1767323045);
    let saved = Json::parse_str(r#"{"_receivedAt":5}"#).unwrap();
    assert_eq!(pulls_sync_time(&saved, true, 9), 5);
    assert_eq!(pulls_sync_time(&saved, false, 9), 9);
    assert_eq!(pulls_sync_time(&Json::object(), true, 9), 0);
}

// MARK: - Rows laid out without a window

#[test]
fn session_row_lays_out_dot_title_and_subtitle() {
    ensure_theme();
    let s = session_from(r#"{"id":"s1","status":"waiting","model":"opus","title":"Fix the build"}"#);
    let mut doc = Doc::new();
    doc.begin(400);
    let bx = doc_session_row(&mut doc, 0, 400, &s, 7, 42, false, theme().sidebar, 30);
    assert_eq!(bx, 0);
    assert_eq!(doc.count(), 4);
    let b = doc.item(bx).unwrap();
    assert_eq!((b.action, b.arg), (7, 42));
    assert!(b.hand);
    assert_eq!(b.fill, theme().sidebar);
    assert_eq!(b.rc.top, 0);
    assert_eq!(b.rc.bottom, doc.height());
    assert_eq!(doc.height(), 7 + 23 + 2 + font_height(FontId::Caption) + 7);
    let title = item_with_text(&doc, "Fix the build").unwrap();
    assert!(title > bx);
    assert_eq!(doc.items[title].rc.right, 8 + 400 - 16 - 30);
    assert!(item_with_text(&doc, "Waiting \u{B7} opus").unwrap() > title);
    doc.end();
}

#[test]
fn selected_session_row_is_raised() {
    ensure_theme();
    let s = session_from(r#"{"id":"s1","status":"idle"}"#);
    let mut doc = Doc::new();
    doc.begin(300);
    let bx = doc_session_row(&mut doc, 10, 280, &s, 1, 0, true, theme().sidebar, 0);
    assert_eq!(doc.items[bx].fill, theme().raise);
    assert_eq!(doc.items[bx].border, theme().raise);
    assert_eq!((doc.items[bx].rc.left, doc.items[bx].rc.right), (10, 290));
    assert!(item_with_text(&doc, "New conversation").unwrap() > bx);
    assert!(item_with_text(&doc, "Idle").unwrap() > bx);
}

fn pull(number: i32, title: &str) -> PullSummary {
    PullSummary { number, title: title.to_string(), mergeable: "unknown".into(), ..Default::default() }
}

#[test]
fn pull_row_with_a_run_keeps_the_accent_border() {
    // #11: a pull request being worked on is outlined in the accent; the others sit borderless in their card.
    ensure_theme();
    let p = pull(12, "Make it faster");
    let none = PullRowControls::default();
    let mut doc = Doc::new();
    doc.begin(600);
    doc_pull_row(&mut doc, 0, 600, &p, None, "o/r", None, 9, 12, &none, true);
    assert_eq!(doc.items[0].border, theme().accent_dim);
    assert_eq!(doc.items[0].fill, theme().raise);
    assert_eq!((doc.items[0].action, doc.items[0].arg), (9, 12));
    assert_eq!(doc.items[0].rc.bottom, doc.height());
    assert!(item_with_text(&doc, "Make it faster").unwrap() > 0);
    assert!(item_with_text(&doc, "#12").unwrap() > 0);
    doc.begin(600);
    doc_pull_row(&mut doc, 0, 600, &p, None, "o/r", None, 9, 12, &none, false);
    assert_eq!(doc.items[0].border, theme().raise);
}

#[test]
fn pull_row_controls_carry_their_actions() {
    // The pill, "…" and the runs link each fire their own action over the row's; a busy pill fires nothing.
    ensure_theme();
    let p = pull(7, "T");
    let spec = |text: &str, action: i32, enabled: bool| ButtonSpec {
        glyph: '\0',
        text: text.into(),
        style: ButtonStyle::Prominent,
        action,
        arg: 70,
        enabled,
    };
    let controls = PullRowControls {
        review: Some(spec("Code review", 5, true)),
        more: Some((6, 7)),
        runs: Some(spec("1 run \u{203A}", 8, true)),
        note: None,
    };
    let mut doc = Doc::new();
    doc.begin(900);
    doc_pull_row(&mut doc, 0, 900, &p, None, "o/r", None, 1, 7, &controls, false);
    let fires = |doc: &Doc, action: i32| doc.items.iter().filter(|i| i.action == action).count();
    assert_eq!(fires(&doc, 5), 1);
    assert_eq!(fires(&doc, 6), 1);
    assert_eq!(fires(&doc, 8), 1);
    // Each control is inside the row and topmost under its own centre.
    for action in [5, 6, 8] {
        let it = doc.items.iter().find(|i| i.action == action).unwrap();
        assert!(it.rc.top >= doc.items[0].rc.top && it.rc.bottom <= doc.items[0].rc.bottom);
        let hit = doc.hit((it.rc.left + it.rc.right) / 2, (it.rc.top + it.rc.bottom) / 2).unwrap();
        assert_eq!(doc.items[hit].action, action);
    }
    let busy = PullRowControls { review: Some(spec("Code review", 5, false)), ..controls };
    doc.begin(900);
    doc_pull_row(&mut doc, 0, 900, &p, None, "o/r", None, 1, 7, &busy, false);
    assert_eq!(fires(&doc, 5), 0);
}

#[test]
fn pull_status_says_draft_before_the_checks() {
    let mut p = pull(1, "T");
    assert_eq!(pull_status(&p), None);
    for (checks, kind) in [("success", StatusKind::Passed), ("failure", StatusKind::Failing), ("error", StatusKind::Failing), ("pending", StatusKind::Running)] {
        p.checks = Some(checks.into());
        assert_eq!(pull_status(&p), Some(kind), "{checks}");
    }
    p.draft = true;
    assert_eq!(pull_status(&p), Some(StatusKind::Draft));
}

#[test]
fn pull_row_keeps_labels_on_its_title_line_and_grows_with_linked_issues() {
    ensure_theme();
    let mut p = pull(3, "T");
    let none = PullRowControls::default();
    let mut doc = Doc::new();
    doc.begin(600);
    doc_pull_row(&mut doc, 0, 600, &p, None, "o/r", None, 1, 0, &none, false);
    let (bare, items) = (doc.height(), doc.count());
    p.labels = vec![label("bug", Some("d73a4a")), label("ui", Some("00ff00"))];
    doc.begin(600);
    doc_pull_row(&mut doc, 0, 600, &p, None, "o/r", None, 1, 0, &none, false);
    assert_eq!(doc.height(), bare);
    assert_eq!(doc.count(), items + 1);
    p.issues = vec![BoardLink { number: 11, title: "Rates".into(), state: Some("open".into()), ..Default::default() }];
    doc.begin(600);
    doc_pull_row(&mut doc, 0, 600, &p, None, "o/r", None, 1, 0, &none, false);
    assert!(doc.height() > bare);
}

#[test]
fn pull_row_keeps_an_issue_status_on_its_line() {
    // The issue's project Status is a chip after its state, not a line of its own.
    ensure_theme();
    let mut p = pull(4, "T");
    p.issues = vec![BoardLink { number: 11, title: "Rates resubmit".into(), state: Some("open".into()), ..Default::default() }];
    let mut doc = Doc::new();
    doc.begin(600);
    doc_pull_row(&mut doc, 0, 600, &p, None, "o/r", None, 1, 0, &PullRowControls::default(), false);
    let (plain, items) = (doc.height(), doc.count());
    let status = [Some("In Review")];
    doc.begin(600);
    doc_pull_row(&mut doc, 0, 600, &p, None, "o/r", Some(&status), 1, 0, &PullRowControls::default(), false);
    assert_eq!(doc.height(), plain);
    assert_eq!(doc.count(), items);
}

#[test]
fn issue_row_names_its_parent_unless_nested() {
    ensure_theme();
    let mut issue = IssueSummary {
        number: 8,
        title: "Child".into(),
        parent: Some(BoardLink { number: 3, title: "Epic".into(), ..Default::default() }),
        ..Default::default()
    };
    let mut doc = Doc::new();
    doc.begin(600);
    doc_issue_row(&mut doc, 0, 600, &issue, "o/r", false, 2, 8);
    assert!(item_with_text(&doc, "Child").unwrap() > 0);
    assert!(item_with_text(&doc, "Part of #3 Epic").unwrap() > 0);
    assert_eq!(doc.items[0].action, 2);
    let flat = doc.height();
    doc.begin(600);
    doc_issue_row(&mut doc, 0, 600, &issue, "o/r", true, 2, 8);
    assert_eq!(item_with_text(&doc, "Part of #3 Epic"), None);
    assert!(doc.height() < flat);
    issue.parent.as_mut().unwrap().repo = Some("other/repo".into());
    doc.begin(600);
    doc_issue_row(&mut doc, 0, 600, &issue, "o/r", false, 2, 8);
    assert!(item_with_text(&doc, "Part of other/repo#3 Epic").unwrap() > 0);
}

#[test]
fn epic_issue_title_has_the_target_mark() {
    ensure_theme();
    let issue = IssueSummary { number: 3, title: "Epic".into(), sub_issues: 4, sub_issues_done: 1, ..Default::default() };
    let mut doc = Doc::new();
    doc.begin(600);
    doc_issue_row(&mut doc, 0, 600, &issue, "o/r", false, 0, 0);
    assert!(item_with_text(&doc, "\u{25CE} Epic").unwrap() > 0);
    assert_eq!(item_with_text(&doc, "Epic"), None);
}

#[test]
fn label_chips_wrap_within_the_width() {
    ensure_theme();
    let labels = [label("a-rather-long-label", Some("d73a4a")), label("another-long-label", Some("00ff00"))];
    let mut doc = Doc::new();
    doc.begin(600);
    doc_label_chips(&mut doc, 0, 600, &labels[..0], theme().raise);
    assert_eq!(doc.count(), 0);
    assert_eq!(doc.height(), 0);
    doc_label_chips(&mut doc, 0, 600, &labels, theme().raise);
    assert_eq!(doc.count(), 1);
    let chip_h = font_height(FontId::Caption2) + 4;
    let chip_w = draw_chip(None, 0, 0, &labels[0].name, 0, 0).0;
    let spec = BadgeSpec { glyph: '\0', text: labels[0].name.clone(), color: 0, chip: true };
    assert_eq!(doc.badges_width(&[spec]), chip_w);
    assert_eq!(doc.height(), chip_h);
    doc.begin(40);
    doc_label_chips(&mut doc, 0, 40, &labels, theme().raise);
    assert_eq!(doc.height(), chip_h * 2 + 5);
    assert!(doc.items[0].rc.right <= 40);
}

#[test]
fn tabs_run_left_to_right_and_wrap() {
    ensure_theme();
    let mut doc = Doc::new();
    doc.begin(1000);
    let (mut x, mut y) = (0, 0);
    doc_tab(&mut doc, &mut x, &mut y, 0, 1000, 40, '\u{E8BD}', "Conversation", None, true, 5, 1);
    let first = x;
    assert!(first > 0);
    assert_eq!(doc.items[0].rc.left, 0);
    assert_eq!(doc.items[0].action, 0);
    assert!(!doc.items[0].hover_fill);
    assert_eq!(doc.items[0].tip.as_deref(), Some("Conversation"));
    doc_tab(&mut doc, &mut x, &mut y, 0, 1000, 40, '\u{E8BD}', "Files", Some("12"), false, 5, 2);
    assert_eq!((doc.items[1].rc.left, doc.items[1].rc.top), (first, 0));
    assert_eq!((doc.items[1].action, doc.items[1].arg), (5, 2));
    assert_eq!(doc.items[1].tip.as_deref(), Some("Files"));
    assert_eq!(y, 0);
    // A tab past the right edge starts a new line; the first one on a line never wraps however wide it is.
    let right = x + 10;
    doc_tab(&mut doc, &mut x, &mut y, 0, right, 40, '\u{E8BD}', "Checks", None, false, 5, 3);
    assert_eq!((doc.items[2].rc.left, doc.items[2].rc.top), (0, 40));
    assert_eq!(y, 40);
    assert_eq!(x, doc.items[2].rc.right);
    doc_tab(&mut doc, &mut x, &mut y, 0, 1, 40, '\u{E8BD}', "Findings", None, false, 5, 4);
    assert_eq!(y, 80);
    let wide = x;
    x = 0;
    doc_tab(&mut doc, &mut x, &mut y, 0, 1, 40, '\u{E8BD}', "Findings", None, false, 5, 4);
    assert_eq!(y, 80);
    assert_eq!(x, wide);
}

#[test]
fn a_tab_count_makes_it_wider() {
    ensure_theme();
    let mut doc = Doc::new();
    doc.begin(1000);
    let (mut x, mut y) = (0, 0);
    doc_tab(&mut doc, &mut x, &mut y, 0, 1000, 40, '\u{E8BD}', "Files", None, false, 5, 1);
    let plain = x;
    x = 0;
    doc_tab(&mut doc, &mut x, &mut y, 0, 1000, 40, '\u{E8BD}', "Files", Some("3"), false, 5, 1);
    assert!(x > plain);
}
