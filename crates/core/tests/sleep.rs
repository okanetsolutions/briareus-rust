//! Port of tests/core_sleep_tests.c: idle timing and wake gestures, safe tool paths, pane assignment and replay, the
//! ticker, file dwell and limits, selection, the replay round robin, seeding, pointer moves and the bounded inbox.

use briareus_core::json::Json;
use briareus_core::models::Session;
use briareus_core::sleep::*;

fn session(id: &str, status: &str, branch: Option<&str>) -> Session {
    let mut raw = Json::object();
    raw.set_str("id", Some(id));
    raw.set_str("repo", Some("o/r"));
    raw.set_str("status", Some(status));
    raw.set_str("branch", branch);
    Session { raw }
}
fn parse(text: &str) -> Json {
    Json::parse_str(text).unwrap()
}
fn step(kind: SleepKind, writes: bool, text: &str) -> SleepStep {
    SleepStep { kind, writes, text: Some(text.to_string()) }
}
fn pane_id(p: &SleepPane) -> Option<&str> {
    p.session.as_ref().map(Session::id)
}

#[test]
fn idle_and_gestures() {
    assert_eq!(sleep_minutes(-1), 5);
    assert_eq!(sleep_minutes(3), 5);
    for c in SLEEP_CHOICES {
        assert_eq!(sleep_minutes(c), c);
    }
    let mut s = SleepIdle::default();
    assert!(!sleep_due(&mut s, 299999, 5, true));
    assert!(sleep_due(&mut s, 300000, 5, true));
    assert!(sleep_input(&mut s, 300001, 2, true, false));
    assert!(!s.asleep);
    assert!(sleep_input(&mut s, 301000, 2, false, true)); // release long after wake is swallowed
    assert!(!sleep_input(&mut s, 301001, 2, true, false));
    assert!(!sleep_input(&mut s, 301002, 2, false, true));
    assert!(!sleep_due(&mut s, 9999999, 0, true));
    assert!(!sleep_due(&mut s, 9999999, 1, false));
    assert!(!sleep_due(&mut s, 10059998, 1, true));
    assert!(sleep_due(&mut s, 10059999, 1, true));
    assert!(sleep_input(&mut s, 10060000, 1, true, false));
    assert!(sleep_input(&mut s, 10060010, 1, true, false)); // repeat and translated characters
    assert!(sleep_input(&mut s, 10061000, 1, false, true));
    assert!(!sleep_input(&mut s, 10061001, 1, true, false));
    assert!(!sleep_input(&mut s, 10061002, 1, false, true));
    s.asleep = true;
    assert!(sleep_input(&mut s, 11000000, 0, false, false)); // scroll
    assert!(sleep_input(&mut s, 11000020, 0, false, false));
}

#[test]
fn paths_and_tools() {
    assert_eq!(sleep_path(Some("/w/o__r__3/src/a.c"), Some("o/r")).as_deref(), Some("src/a.c"));
    assert_eq!(sleep_path(Some("././src//a.c"), None).as_deref(), Some("src/a.c"));
    let bad = [None, Some(""), Some("../a"), Some("a/../b"), Some("/etc/passwd"), Some("/w/o__r__x/a"), Some("/w/o__r"), Some("C:\\x"), Some("https://x/a"), Some("a\\b"), Some("a\tb")];
    for p in bad {
        assert_eq!(sleep_path(p, Some("o/r")), None, "{p:?}");
    }
    let mut e = parse("{\"kind\":\"tool\",\"name\":\"Edit\",\"summary\":\"src/a.c, src/b.c\"}");
    let s = sleep_step(&e, Some("o/r"));
    assert_eq!(s.kind, SleepKind::File);
    assert!(s.writes);
    assert_eq!(s.text.as_deref(), Some("src/a.c"));
    e.set_str("name", Some("Bash"));
    e.set_str("summary", Some("make test\nignored"));
    let s = sleep_step(&e, Some("o/r"));
    assert_eq!(s.kind, SleepKind::Command);
    assert_eq!(s.text.as_deref(), Some("make test"));
    e.set_str("name", Some("Read"));
    e.set_str("summary", Some("/w/o__r/a.c"));
    assert_eq!(sleep_event_kind(&e), SleepKind::File);
    e.set_str("name", Some("Grep"));
    assert_eq!(sleep_event_kind(&e), SleepKind::None);
    assert_eq!(sleep_step(&e, Some("o/r")).kind, SleepKind::None);
    e.set_str("kind", Some("git"));
    e.set_str("text", Some("git fetch"));
    assert_eq!(sleep_step(&e, Some("o/r")).text.as_deref(), Some("git fetch"));
}

#[test]
fn assignment_replay_and_ticker() {
    let mut w = SleepWall::default();
    let a = session("a", "running", Some("dev"));
    let i = sleep_assign(&mut w, &a, 1000, true).unwrap();
    assert!(w.panes[i].replay);
    assert_eq!(sleep_assign(&mut w, &a, 1001, true), Some(i));
    let live = sleep_assign(&mut w, &a, 2000, false).unwrap();
    assert!(!w.panes[live].replay);
    let cmd = step(SleepKind::Command, false, "make test");
    sleep_apply(&mut w, live, &cmd, 2000, false);
    assert!(!sleep_replay_due(&w, 61999));
    assert!(sleep_replay_due(&w, 62000));
    for _ in 0..40 {
        sleep_apply(&mut w, live, &cmd, 2100, false);
    }
    assert_eq!(w.ticker.len(), 30);
    assert_eq!(w.ticker[29].project, "r");
    assert_eq!(w.panes[live].command.as_deref(), Some("make test"));
    for k in 0..4u64 {
        let b = session(&format!("s{k}"), "running", None);
        sleep_assign(&mut w, &b, 3000 + k, false);
    }
    assert!(!w.panes.iter().any(|p| pane_id(p) == Some("a")));
    if let Some(remove) = w.panes.iter().position(|p| pane_id(p) == Some("s3")) {
        let id = pane_id(&w.panes[remove]).unwrap().to_string();
        sleep_remove(&mut w, &id);
    }
    assert_eq!(w.panes.iter().filter(|p| p.session.is_some()).count(), 3);
    sleep_wall_clear(&mut w);
    assert_eq!(w.ticker.len(), 0);
}

#[test]
fn file_revision_dwell_and_limits() {
    let mut w = SleepWall::default();
    let mut a = session("a", "running", Some("feature/a"));
    let i = sleep_assign(&mut w, &a, 1, false).unwrap();
    let mut file = step(SleepKind::File, false, "a.c");
    sleep_apply(&mut w, i, &file, 2, false);
    let revision = w.panes[i].revision;
    let args = sleep_file_args(&w.panes[i], false);
    assert_eq!(args.get("ref").str(), Some("feature/a"));
    assert_eq!(args.get("repo").str(), Some("o/r"));
    let args = sleep_file_args(&w.panes[i], true);
    assert!(args.get("ref").is_null());
    assert_eq!(args.get("path").str(), Some("a.c"));
    file.text = Some("b.c".into());
    sleep_apply(&mut w, i, &file, 3, false);
    assert_eq!(w.panes[i].path.as_deref(), Some("a.c"));
    assert_eq!(w.panes[i].pending.as_deref(), Some("b.c"));
    sleep_tick(&mut w, 6002);
    assert_eq!(w.panes[i].path.as_deref(), Some("b.c"));
    assert!(!sleep_loaded(&mut w.panes[i], revision, &Json::Null));
    let mut answer = parse("{\"path\":\"b.c\",\"content\":\"int x = 1;\\n\"}");
    let current = w.panes[i].revision;
    assert!(sleep_loaded(&mut w.panes[i], current, &answer));
    assert!(w.panes[i].loaded);
    assert_eq!(w.panes[i].content.as_deref(), Some("int x = 1;\n"));
    sleep_tick(&mut w, 6003);
    assert_eq!(w.panes[i].typed, 7);
    file.text = Some("c.c".into());
    file.writes = true;
    sleep_apply(&mut w, i, &file, 6004, false);
    assert_eq!(w.panes[i].path.as_deref(), Some("c.c"));
    let revision = w.panes[i].revision;
    a.raw.set_str("branch", Some("other"));
    sleep_assign(&mut w, &a, 6005, false);
    assert!(!sleep_loaded(&mut w.panes[i], revision, &answer));
    assert!(w.panes[i].path.is_none());
    file.text = Some("big".into());
    sleep_apply(&mut w, i, &file, 6006, false);
    answer.set_str("content", Some(&"x".repeat(SLEEP_TEXT + 1)));
    let current = w.panes[i].revision;
    assert!(sleep_loaded(&mut w.panes[i], current, &answer));
    assert!(w.panes[i].content.is_none());
    answer.set_str("content", Some("x"));
    answer.set_bool("binary", true);
    assert!(sleep_loaded(&mut w.panes[i], current, &answer));
    assert!(w.panes[i].content.is_none());
}

#[test]
fn selection() {
    let states = ["idle", "running", "closed", "running", "idle", "running"];
    let mut items: Vec<Session> = states.iter().enumerate().map(|(i, s)| session(&format!("s{i}"), s, None)).collect();
    items[1].raw.set_str("updatedAt", Some("2026-10-29T10:00:00Z"));
    items[3].raw.set_str("updatedAt", Some("2026-10-29T11:00:00Z"));
    items[5].raw.set_str("updatedAt", Some("2026-10-29T09:00:00Z"));
    assert_eq!(sleep_select(&items, true), [3, 1, 5]);
    let out = sleep_select(&items, false);
    assert_eq!(out.len(), 4);
    assert_eq!(out[3], 0);
    items[2].raw.set_str("updatedAt", Some("2026-10-29T12:00:00Z"));
    let out = sleep_select(&items, false);
    assert_eq!(out.len(), 4);
    assert_eq!(out[0], 2);
}

#[test]
fn replay_round_robin() {
    let mut r = SleepReplay::default();
    assert!(sleep_replay_next(&mut r).is_none());
    let a = parse("[{\"kind\":\"cmd\",\"text\":\"one\"},{\"kind\":\"text\",\"text\":\"ignored\"},{\"kind\":\"cmd\",\"text\":\"two\"}]");
    let mut b = parse("[{\"kind\":\"cmd\",\"text\":\"other\"}]");
    sleep_replay_load(&mut r, 0, &a, Some("o/r"));
    sleep_replay_load(&mut r, 2, &b, Some("x/y"));
    let next = |r: &mut SleepReplay| sleep_replay_next(r).map(|(pane, s)| (pane, s.text.clone().unwrap_or_default()));
    assert_eq!(next(&mut r), Some((0, "one".into())));
    assert_eq!(next(&mut r), Some((2, "other".into())));
    assert_eq!(next(&mut r), Some((0, "two".into())));
    assert_eq!(next(&mut r), Some((2, "other".into())));
    assert_eq!(next(&mut r), Some((0, "one".into())));
    for i in 0..80 {
        let mut e = Json::object();
        e.set_str("kind", Some("cmd"));
        e.set_str("text", Some(&format!("cmd{i}")));
        b.push(e);
    }
    sleep_replay_load(&mut r, 1, &b, Some("x/y"));
    assert_eq!(r.steps[1].len(), 40);
    assert_eq!(r.steps[1][0].text.as_deref(), Some("cmd40"));
    assert_eq!(r.steps[1][39].text.as_deref(), Some("cmd79"));
    for i in 0..SLEEP_PANES {
        sleep_replay_clear(&mut r, i);
    }
    assert!(sleep_replay_next(&mut r).is_none());
}

#[test]
fn history_seeds_behind_live_text_without_rewinding_live_file() {
    let mut w = SleepWall::default();
    let s = session("s", "running", Some("dev"));
    let i = sleep_assign(&mut w, &s, 1000, false).unwrap();
    w.panes[i].cursor = 100;
    w.last_live = 1500;
    let events = parse(
        "[{\"seq\":98,\"kind\":\"cmd\",\"text\":\"make test\"},{\"seq\":99,\"kind\":\"tool\",\"name\":\"Edit\",\"summary\":\"a.c\"},{\"seq\":100,\"kind\":\"text\",\"text\":\"working\"}]",
    );
    sleep_seed(&mut w, i, &events, 2000);
    assert_eq!(w.panes[i].path.as_deref(), Some("a.c"));
    assert_eq!(w.panes[i].command.as_deref(), Some("make test"));
    assert_eq!(w.last_live, 1500);
    sleep_apply(&mut w, i, &step(SleepKind::File, true, "new.c"), 9000, false);
    w.panes[i].file_cursor = 105;
    sleep_seed(&mut w, i, &events, 9001);
    assert_eq!(w.panes[i].path.as_deref(), Some("new.c"));
}

#[test]
fn ignores_stationary_synthetic_pointer_moves_and_resets_baseline() {
    let mut p = SleepPointer::default();
    assert!(!sleep_pointer_moved(&mut p, 10, 20));
    assert!(!sleep_pointer_moved(&mut p, 10, 20));
    assert!(sleep_pointer_moved(&mut p, 11, 20));
    assert!(sleep_pointer_moved(&mut p, 11, 21));
    assert!(!sleep_pointer_moved(&mut p, 11, 21));
    sleep_pointer_reset(&mut p, -50, 200);
    assert!(!sleep_pointer_moved(&mut p, -50, 200));
    assert!(sleep_pointer_moved(&mut p, -49, 200));
}

#[test]
fn bounded_distinct_connect_records_retain_ordered_live_events() {
    let mut q = SleepInbox::default();
    for k in 0..220 {
        let mut s = Json::object();
        s.set_str("id", Some(&format!("closed{k}")));
        s.set_str("status", Some("closed"));
        assert!(q.push("session", s));
        assert!(q.count() <= SLEEP_BACKLOG);
    }
    assert_eq!(q.count(), 128);
    assert!(q.reconcile);
    assert!(q.push("session.deleted", parse("{\"id\":\"deleted\"}")));
    for k in 1..=3 {
        let mut e = Json::object();
        e.set_num("seq", k as f64);
        assert!(q.push("transcript", e));
    }
    let (batch, reconcile) = q.take();
    assert!(reconcile);
    assert_eq!(batch.count(), 128);
    assert_eq!(q.count(), 0);
    assert_eq!(batch.at(124).get("type").str(), Some("session.deleted"));
    for k in 1..=3usize {
        assert_eq!(batch.at(124 + k).get("data").get("seq").int_or(0), k as i32);
    }
    for k in 0..128 {
        assert!(q.push("transcript", Json::from(k)));
    }
    assert!(q.push("session", Json::object())); // a snapshot alone cannot force a reconnect
    assert!(!q.push("transcript", Json::from(128)));
    assert_eq!(q.count(), 128);
    q.clear();
    assert_eq!(q.count(), 0);
}

#[test]
fn newest_first_backlog_retains_active_sessions_and_recent_archive() {
    let mut q = SleepInbox::default();
    for k in 0..220 {
        let mut s = Json::object();
        s.set_str("id", Some(&format!("s{k}")));
        s.set_str("repo", Some("o/r"));
        s.set_str("status", Some(if k < 5 { "running" } else { "closed" }));
        s.set_str("createdAt", Some(&format!("2026-10-29T10:{:02}:{:02}Z", (219 - k) / 60, (219 - k) % 60)));
        assert!(q.push("session", s));
    }
    let (batch, reconcile) = q.take();
    assert!(reconcile);
    assert_eq!(batch.count(), 128);
    for k in 0..5 {
        let id = format!("s{k}");
        assert!(batch.items().iter().any(|e| e.get("data").get("id").str() == Some(id.as_str())), "{id}");
    }
    assert_eq!(batch.at(127).get("data").get("id").str(), Some("s127"));
}
