//! Port of tests/app_repository_errors_tests.c: repository credentials are resolved by the server; its diagnostic must
//! survive each screen's read/write path. The C's bare `Screen host` of the Board and Files tabs is a [`TabScreen`].

use crate::project::board::BoardTab;
use crate::project::files::ProjectFiles;
use crate::project::{ProjectTab, TabScreen};
use crate::screens::{Cx, ScreenRef};
use crate::screens::pulls::internal::{IssueScreen, PullScreen};
use crate::screens::pulls::pull_loading::pull_load;
use crate::screens::pulls::pull_writes::pull_edit;
use crate::screens::pulls::{issue_detail_new, pull_detail_new};
use crate::store::{self, with_store};
use crate::testing::{ScreenFixture, draw};
use briareus_core::board::IssueSummary;
use briareus_core::cache::DiskCache;
use briareus_core::json::Json;
use briareus_core::models::{Project, Route};
use std::sync::Arc;
use std::time::{Duration, Instant};

const ERRORS: [&str; 2] =
    ["no GitHub token for o/r", "GitHub account registry is unavailable; initialize it before use"];

fn project() -> Project {
    Project { repo: "o/r".into(), has_board: true, ..Default::default() }
}

struct Setup {
    f: ScreenFixture,
    cache: Arc<DiskCache>,
}

impl Drop for Setup {
    fn drop(&mut self) {
        self.cache.remove_all();
        with_store(|s| s.cache = None);
    }
}

fn setup(routes: Vec<Route>, message: &str, name: &str) -> Setup {
    let f = ScreenFixture::new(routes);
    let dir = std::env::temp_dir().join(format!("briareus-repository-errors-tests-{name}-{}", std::process::id()));
    let cache = Arc::new(DiskCache::new(dir));
    cache.remove_all();
    with_store(|s| s.cache = Some(cache.clone()));
    let mut body = Json::object();
    body.set_str("error", Some(message));
    {
        let mut s = f.state();
        s.read_status = 503;
        s.read_response = Some(body.serialize(false));
    }
    Setup { f, cache }
}

/// Drain cancelled completions as well as live requests before inspecting worker counters (C `settle`).
fn settle() {
    let end = Instant::now() + Duration::from_millis(400);
    while Instant::now() < end {
        store::dispatch();
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// An item of the screen's layout holds `message` (C `contains` over `screen_fixture_draw`).
fn contains(screen: &ScreenRef, message: &str) -> bool {
    draw(screen).items.iter().any(|i| i.text.as_deref().is_some_and(|t| t.contains(message)))
}

fn route(method: &str, path: &str, access: &str) -> Route {
    Route { method: method.into(), path: path.into(), access: access.into() }
}

/// Runs `f` on the tab a [`TabScreen`] hosts.
fn tab<T: ProjectTab, R>(s: &ScreenRef, f: impl FnOnce(&mut T, &Cx) -> R) -> R {
    s.with_as(|h: &mut TabScreen<T>, cx| f(&mut h.tab, cx)).expect("the host is not busy")
}

#[test]
fn board_credential_failures_surface_the_server_error_and_wait_for_refresh() {
    for (i, error) in ERRORS.iter().enumerate() {
        let mut t = setup(vec![route("GET", "/project-board", "read")], error, &format!("board-{i}"));
        let board = TabScreen::new(Some("board:o/r"), "Board", |host| BoardTab::new(&project(), host, 1000));
        let _pane = t.f.mount(&board);
        tab(&board, |b: &mut BoardTab, cx| ProjectTab::open(b, cx));
        t.f.pump(1);
        for _ in 0..20 {
            assert!(contains(&board, error), "the board shows {error:?}");
        }
        assert!(tab(&board, |b: &mut BoardTab, _| b.req.is_none()));
        settle();
        assert_eq!(t.f.reads(), 1);
        tab(&board, |b: &mut BoardTab, cx| ProjectTab::refresh(b, cx));
        t.f.pump(1);
        assert!(contains(&board, error), "the board still shows {error:?}");
        assert_eq!(t.f.reads(), 2);
        board.destroy();
    }
}

#[test]
fn files_tree_and_file_credential_failures_surface_the_server_error() {
    for (i, error) in ERRORS.iter().enumerate() {
        let routes = vec![route("GET", "/repo/tree", "read"), route("GET", "/repo/file", "read")];
        let mut t = setup(routes, error, &format!("files-{i}"));
        let files = TabScreen::new(Some("files:o/r"), "Files", |host| ProjectFiles::new("o/r", host, 1000, 9));
        let _pane = t.f.mount(&files);
        tab(&files, |p: &mut ProjectFiles, cx| ProjectTab::open(p, cx));
        t.f.pump(1);
        assert!(contains(&files, error), "the tree shows {error:?}");
        assert_eq!(t.f.reads(), 1);
        let failure = t.f.state().read_response.clone();
        // Omit sha deliberately: indexing would retain the cache past this fixture's cleanup.
        {
            let mut s = t.f.state();
            s.read_status = 200;
            s.read_response = Some(r#"{"ref":"main","entries":[]}"#.into());
        }
        tab(&files, |p: &mut ProjectFiles, cx| ProjectTab::refresh(p, cx));
        t.f.pump(1);
        assert!(tab(&files, |p: &mut ProjectFiles, _| p.tree.is_some()));
        {
            let mut s = t.f.state();
            s.read_status = 503;
            s.read_response = failure;
        }
        tab(&files, |p: &mut ProjectFiles, cx| p.open_path(cx, "README.md"));
        t.f.pump(1);
        assert!(contains(&files, error), "the file shows {error:?}");
        assert_eq!(t.f.reads(), 3);
        files.destroy();
    }
}

#[test]
fn issue_and_pr_details_and_pr_edits_surface_credential_errors_without_retrying_writes() {
    let r = |m: &str, p: &str, a: &str| Route { method: m.into(), path: p.into(), access: a.into() };
    for (i, error) in ERRORS.iter().enumerate() {
        let routes = vec![r("GET", "/issues/{number}", "read"), r("GET", "/pulls/{pr}", "read"), r("PATCH", "/pulls/{pr}", "manage")];
        let mut t = setup(routes, error, &i.to_string());
        let summary = IssueSummary { number: 1, ..Default::default() };
        let issue = issue_detail_new(&project(), &summary);
        let _pane = t.f.mount(&issue);
        issue.with_as::<IssueScreen, _>(|s, cx| s.load(cx, false)).expect("the issue is not busy");
        t.f.pump(1);
        assert!(contains(&issue, error), "the issue shows {error:?}");
        issue.destroy();
        let pull = pull_detail_new(&project(), 1, None, None);
        pull.set_pane(t.f.pane.as_ref());
        let with = |f: &mut dyn FnMut(&mut PullScreen, &crate::screens::Cx)| {
            pull.with_as::<PullScreen, _>(|s, cx| f(s, cx)).expect("the pull request screen is not busy")
        };
        with(&mut |s, cx| pull_load(s, cx));
        t.f.pump(1);
        assert!(contains(&pull, error), "the pull request shows {error:?}");
        {
            let mut s = t.f.state();
            s.write_status = 503;
            s.write_response = s.read_response.clone();
        }
        let mut fields = Json::object();
        fields.set_str("title", Some("New title"));
        assert!(store::supports("update_pull"));
        with(&mut |s, cx| pull_edit(s, cx, Some(fields.clone())));
        t.f.pump(2);
        settle();
        assert_eq!(t.f.writes(), 1);
        let (editing, edit_error) = pull.with_as::<PullScreen, _>(|s, _| (s.editing, s.edit_error.clone())).unwrap();
        assert!(!editing);
        assert!(edit_error.as_deref().is_some_and(|e| e.contains(error)), "{edit_error:?}");
        with(&mut |s, _| s.error = None);
        assert!(contains(&pull, error), "the pull request still shows {error:?}");
        pull.destroy();
    }
}
