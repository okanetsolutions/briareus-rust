//! The Files tab (app/project_files*.c). The project-files case of tests/app_repository_errors_tests.c, plus the tree,
//! the finder keys, the tabs and the index's request sequence.

use crate::doc::Doc;
use crate::project::files::internal::*;
use crate::project::files::{ProjectFiles, mode_for_keys};
use crate::project::{ProjectTab, TabScreen};
use crate::screens::{Cx, HeaderInfo, ScreenRef};
use crate::store;
use crate::testing::{ScreenFixture, action, draw};
use crate::theme::{FontId, font, theme_dpi, theme_set_dpi};
use briareus_core::api::TransportResponse;
use briareus_core::models::Route;
use briareus_core::strutil::utf8_to_wide;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::VK_F5;
use windows::Win32::UI::WindowsAndMessaging::{SendMessageW, SetWindowTextW, WM_GETFONT, WM_KEYDOWN};
use windows::core::PCWSTR;

const BASE: i32 = 1000;
const EN_CHANGE: i32 = 0x0300;

fn route(method: &str, path: &str) -> Route {
    Route { method: method.into(), path: path.into(), access: "read".into() }
}

fn routes() -> Vec<Route> {
    vec![route("GET", "/repo/tree"), route("GET", "/repo/file"), route("GET", "/commits/{sha}")]
}

fn host() -> ScreenRef {
    TabScreen::new(Some("files:o/r"), "Files", |host| ProjectFiles::new("o/r", host, BASE, 9))
}

/// Runs `f` on the hosted tab.
fn tab<R>(s: &ScreenRef, f: impl FnOnce(&mut ProjectFiles, &Cx) -> R) -> R {
    s.with_as(|h: &mut TabScreen<ProjectFiles>, cx| f(&mut h.tab, cx)).expect("the host is not busy")
}

fn contains(doc: &Doc, text: &str) -> bool {
    doc.items.iter().any(|i| i.text.as_deref().is_some_and(|t| t.contains(text)))
}

/// Runs completions as they arrive until `done` holds (async index reads included), for sequences whose completions
/// start more requests.
#[track_caller]
fn settle(s: &ScreenRef, done: impl Fn(&ProjectFiles) -> bool) {
    let end = Instant::now() + Duration::from_secs(10);
    loop {
        store::dispatch();
        if tab(s, |p, _| done(p)) {
            return;
        }
        assert!(Instant::now() < end, "the tab did not settle");
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn json_response(status: i32, body: &str) -> Result<TransportResponse, Option<String>> {
    Ok(TransportResponse { status, content_type: Some("application/json".into()), retry_after: None, body: body.as_bytes().to_vec() })
}

/// A repository the transport serves: its tree, its files' contents, and how a commit answers.
#[derive(Default)]
struct Repo {
    tree: String,
    files: HashMap<String, String>,
    commit_status: i32,
    commit: String,
    seen: Vec<String>,
}

fn query_value(url: &str, key: &str) -> Option<String> {
    let query = url.split_once('?')?.1;
    query.split('&').find_map(|kv| kv.strip_prefix(&format!("{key}="))).map(|v| v.replace("%2F", "/"))
}

fn serve(f: &ScreenFixture, repo: Arc<Mutex<Repo>>) {
    f.wrap_transport(move |t, r| {
        t.state().reads += 1;
        let mut repo = repo.lock().unwrap();
        repo.seen.push(r.url.to_string());
        if r.url.contains("/repo/tree") {
            return json_response(200, &repo.tree);
        }
        if r.url.contains("/commits/") {
            return json_response(repo.commit_status, &repo.commit);
        }
        let path = query_value(r.url, "path").unwrap_or_default();
        match repo.files.get(&path) {
            Some(content) => {
                let mut body = briareus_core::json::Json::object();
                body.set_str("path", Some(&path));
                body.set_str("content", Some(content));
                body.set_num("size", content.len() as f64);
                json_response(200, &body.serialize(false))
            }
            None => json_response(404, r#"{"error":"Not Found"}"#),
        }
    });
}

fn tree_json(sha: Option<&str>, entries: &[(&str, bool)]) -> String {
    let list: Vec<String> = entries
        .iter()
        .map(|(path, folder)| format!(r#"{{"path":"{path}","type":"{}","size":20}}"#, if *folder { "tree" } else { "blob" }))
        .collect();
    let sha = sha.map(|s| format!(r#","sha":"{s}""#)).unwrap_or_default();
    format!(r#"{{"ref":"main"{sha},"entries":[{}]}}"#, list.join(","))
}

// MARK: - Ported from app_repository_errors_tests.c

#[test]
fn files_tree_and_file_errors_remain_visible() {
    let errors = ["no GitHub token for o/r", "GitHub account registry is unavailable; initialize it before use"];
    for error in errors {
        let f = ScreenFixture::new(vec![route("GET", "/repo/tree"), route("GET", "/repo/file")]);
        let failure = format!(r#"{{"error":"{error}"}}"#);
        {
            let mut s = f.state();
            s.read_status = 503;
            s.read_response = Some(failure.clone());
        }
        let files = host();
        tab(&files, |p, cx| p.open(cx));
        f.pump(1);
        assert!(contains(&draw(&files), error));
        assert_eq!(f.reads(), 1);
        // Omit sha deliberately: indexing would start reading files.
        {
            let mut s = f.state();
            s.read_status = 200;
            s.read_response = Some(r#"{"ref":"main","entries":[]}"#.into());
        }
        tab(&files, |p, cx| p.refresh(cx));
        f.pump(1);
        assert!(tab(&files, |p, _| p.tree.is_some()));
        {
            let mut s = f.state();
            s.read_status = 503;
            s.read_response = Some(failure.clone());
        }
        tab(&files, |p, cx| p.open_path(cx, "README.md"));
        f.pump(1);
        assert!(contains(&draw(&files), error));
        assert_eq!(f.reads(), 3);
        files.destroy();
    }
}

#[test]
fn archive_action_uses_the_tree_commit_and_requires_the_route() {
    let f = ScreenFixture::new(routes());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    f.wrap_transport(move |_, req| {
        if req.url.contains("/repo/archive") {
            log.lock().unwrap().push(req.url.to_owned());
            return json_response(503, r#"{"error":"Archive unavailable"}"#);
        }
        json_response(200, r#"{"ref":"main","sha":"tree-commit","entries":[]}"#)
    });
    let files = host();
    tab(&files, |p, cx| p.open(cx));
    f.pump(1);
    assert!(crate::testing::find(&draw(&files), "Download archive").is_none());
    action(&files, BASE + A_ARCHIVE, 0);
    assert!(!tab(&files, |p, _| store::is_pending(&p.archive.request)));

    store::with_store(|s| s.routes.push(route("GET", "/repo/archive")));
    crate::testing::click(&files, "Download archive");
    f.pump(1);
    assert_eq!(*seen.lock().unwrap(), ["https://example.com/api/v1/repo/archive?repo=o%2Fr&ref=tree-commit"]);
    assert!(contains(&draw(&files), "Archive unavailable"));
    files.destroy();
}

// MARK: - The tree

fn row_args(doc: &Doc) -> Vec<isize> {
    doc.items.iter().filter(|i| i.action == BASE + A_ROW).map(|i| i.arg).collect()
}

#[test]
fn tree_lists_folders_first_unfolds_and_reveals() {
    let f = ScreenFixture::new(routes());
    let repo = Arc::new(Mutex::new(Repo {
        tree: tree_json(None, &[("README.md", false), ("src/deep/x.rs", false), ("src/main.rs", false), ("build.rs", false)]),
        files: HashMap::from([("src/deep/x.rs".to_string(), "fn x() {}\n".to_string())]),
        ..Default::default()
    }));
    serve(&f, repo.clone());
    let files = host();
    tab(&files, |p, cx| p.open(cx));
    f.pump(1);
    // The folders a listing skipped come back, above the files in them, and folders come first.
    let (first, depth0) = tab(&files, |p, _| {
        let tree = p.tree.as_ref().unwrap();
        let roots: Vec<(String, bool)> = tree.entries.iter().filter(|e| e.depth == 0).map(|e| (e.path.clone(), e.folder)).collect();
        (tree.entries[0].path.clone(), roots)
    });
    assert_eq!(first, "src");
    assert!(depth0[0].1 && depth0[1..].iter().all(|(_, folder)| !folder), "{depth0:?}");
    // Folded, only the root rows show.
    assert_eq!(row_args(&draw(&files)).len(), 3);
    // A click on a folder unfolds it: its folder and file show under it.
    action(&files, BASE + A_ROW, 0);
    assert_eq!(row_args(&draw(&files)).len(), 5);
    // Unfolded folders stay so in the tree read again.
    tab(&files, |p, cx| p.refresh(cx));
    f.pump(1);
    assert!(tab(&files, |p, _| p.tree.as_ref().unwrap().entries[0].open));
    // Opening a file deep in the tree unfolds the folders that hold it.
    tab(&files, |p, cx| p.open_path(cx, "src/deep/x.rs"));
    f.pump(1);
    tab(&files, |p, _| {
        let tree = p.tree.as_ref().unwrap();
        assert!(tree.entries[tree.find("src/deep").unwrap()].open);
        assert_eq!(p.active_file().map(|t| t.path.as_str()), Some("src/deep/x.rs"));
        assert!(p.active_file().unwrap().loaded);
        assert_eq!(p.active_file().unwrap().read_at.as_deref(), Some("main"));
    });
    // Its numbered, coloured line is laid out, and the tab shows with its path as tip.
    let doc = draw(&files);
    assert!(crate::testing::find(&doc, "src/deep/x.rs").is_some());
    assert!(contains(&doc, "1 line"));
    let mut header = HeaderInfo::default();
    tab(&files, |p, cx| p.header(cx, &mut header));
    assert_eq!(header.subtitle, "o/r \u{B7} 4 files");
    assert_eq!(header.buttons[0].label, "\u{2387} main \u{25BE}");
    assert_eq!(header.buttons[0].action, BASE + A_BRANCH);
    files.destroy();
}

#[test]
fn go_to_file_finds_and_opens_a_file() {
    let mut f = ScreenFixture::new(routes());
    let repo = Arc::new(Mutex::new(Repo {
        tree: tree_json(None, &[("src/main.rs", false), ("src/lib.rs", false), ("docs/guide.md", false)]),
        files: HashMap::from([("src/main.rs".to_string(), "fn main() {}\n".to_string())]),
        ..Default::default()
    }));
    serve(&f, repo);
    let files = host();
    let _pane = f.mount(&files);
    tab(&files, |p, cx| p.open(cx));
    f.pump(1);
    draw(&files);
    let find = tab(&files, |p, _| p.find).expect("the finder's edit is made once the tree is laid out");
    let text = utf8_to_wide("mainrs");
    // SAFETY: the tab's own edit; the text outlives the call.
    unsafe { SetWindowTextW(find, PCWSTR(text.as_ptr())).unwrap() };
    tab(&files, |p, cx| p.command(cx, ID_FIND, EN_CHANGE));
    let doc = draw(&files);
    assert!(crate::testing::find(&doc, "src/main.rs").is_some(), "the result's tip is its path");
    action(&files, BASE + A_RESULT, 0);
    f.pump(1);
    tab(&files, |p, _| {
        // Go to File closes as PhpStorm's does, and the file opens.
        assert_eq!(p.query, None);
        assert_eq!(p.active_file().map(|t| t.path.as_str()), Some("src/main.rs"));
    });
    files.destroy();
}

// MARK: - Finder keys

#[test]
fn finder_f5_refreshes_the_tree_and_placement_updates_its_font() {
    let mut f = ScreenFixture::new(routes());
    let repo = Arc::new(Mutex::new(Repo { tree: tree_json(None, &[("a.rs", false)]), ..Default::default() }));
    serve(&f, repo);
    let files = host();
    let pane = f.mount(&files);
    pane.set_root(Some(files.clone()));
    f.pump(1);
    draw(&files);
    let find = tab(&files, |p, _| p.find).expect("the finder edit");

    let dpi = theme_dpi();
    theme_set_dpi(dpi * 2);
    let content = pane.content_rect();
    tab(&files, |p, cx| p.place(cx, &content, 0, true));
    // SAFETY: a font query to the tab's own edit.
    let placed_font = unsafe { SendMessageW(find, WM_GETFONT, None, None).0 };
    let body_font = font(FontId::Body).0 as isize;
    theme_set_dpi(dpi);
    tab(&files, |p, cx| p.place(cx, &content, 0, true));
    assert_eq!(placed_font, body_font);

    // SAFETY: a key to the tab's own edit.
    unsafe { SendMessageW(find, WM_KEYDOWN, Some(WPARAM(VK_F5.0 as usize)), Some(LPARAM(0))) };
    assert!(tab(&files, |p, _| store::is_pending(&p.req)));
    f.pump(1);
    pane.set_root(None);
}

#[test]
fn finder_keys_pick_their_modes() {
    let n = 'N' as u32;
    assert_eq!(mode_for_keys(n, true, false, false), Some(FIND_CLASSES));
    assert_eq!(mode_for_keys(n, true, true, false), Some(FIND_FILES));
    assert_eq!(mode_for_keys(n, true, true, true), Some(FIND_SYMBOLS));
    assert_eq!(mode_for_keys(n, true, false, true), None);
    assert_eq!(mode_for_keys(n, false, false, false), None);
    assert_eq!(mode_for_keys('P' as u32, true, false, false), Some(FIND_FILES));
    assert_eq!(mode_for_keys('P' as u32, true, true, false), None);
    assert_eq!(mode_for_keys('O' as u32, true, true, false), Some(FIND_FILES));
    assert_eq!(mode_for_keys('O' as u32, true, false, false), None);
    assert_eq!(mode_for_keys('F' as u32, true, true, false), Some(FIND_TEXT));
    assert_eq!(mode_for_keys('F' as u32, true, false, false), None);
    assert_eq!(mode_for_keys('F' as u32, true, true, true), None);
}

#[test]
fn finder_keys_switch_the_mode_once_the_finder_exists() {
    let mut f = ScreenFixture::new(routes());
    let repo = Arc::new(Mutex::new(Repo { tree: tree_json(None, &[("a.rs", false)]), ..Default::default() }));
    serve(&f, repo);
    let files = host();
    let _pane = f.mount(&files);
    // Before the tree is laid out there is no finder to focus.
    assert!(!tab(&files, |p, cx| p.key(cx, 'F' as u32, true, true)));
    tab(&files, |p, cx| p.open(cx));
    f.pump(1);
    draw(&files);
    assert!(tab(&files, |p, cx| p.key(cx, 'F' as u32, true, true)));
    assert_eq!(tab(&files, |p, _| p.mode), FIND_TEXT);
    assert!(!tab(&files, |p, cx| p.key(cx, 'F' as u32, false, false)));
    // The picker's segments choose a mode too.
    action(&files, BASE + A_MODE, FIND_CLASSES as isize);
    assert_eq!(tab(&files, |p, _| p.mode), FIND_CLASSES);
    files.destroy();
}

// MARK: - Tabs

fn paths(p: &ProjectFiles) -> Vec<String> {
    p.tabs.iter().map(|t| t.path.clone()).collect()
}

#[test]
fn tabs_open_activate_and_close_as_an_editor_does() {
    // No tree yet: tabs open without reading their files.
    let _f = ScreenFixture::new(routes());
    let files = host();
    tab(&files, |p, cx| {
        p.open_path(cx, "a.rs");
        p.open_path(cx, "b.rs");
        p.open_path(cx, "c.rs");
        assert_eq!(paths(p), ["a.rs", "b.rs", "c.rs"]);
        assert_eq!(p.active, Some(2));
        // A path already open shows its tab.
        p.open_path(cx, "a.rs");
        assert_eq!(p.tabs.len(), 3);
        assert_eq!(p.active, Some(0));
        p.activate(cx, Some(2));
        // Closing a tab left of the active one keeps the active one.
        p.tab_close(cx, 1);
        assert_eq!(paths(p), ["a.rs", "c.rs"]);
        assert_eq!(p.active, Some(1));
        // Closing the active last tab shows its left neighbour.
        p.tab_close(cx, 1);
        assert_eq!(p.active, Some(0));
        p.tab_close(cx, 0);
        assert_eq!(p.active, None);
        assert!(p.tabs.is_empty());
    });
    // The tab to the right takes a closed active tab's place.
    action(&files, BASE + A_TAB, 0);
    tab(&files, |p, cx| {
        p.open_path(cx, "a.rs");
        p.open_path(cx, "b.rs");
        p.open_path(cx, "c.rs");
        p.activate(cx, Some(1));
    });
    action(&files, BASE + A_TAB_CLOSE, 1);
    tab(&files, |p, _| {
        assert_eq!(paths(p), ["a.rs", "c.rs"]);
        assert_eq!(p.active_file().map(|t| t.path.as_str()), Some("c.rs"));
    });
    action(&files, BASE + A_TAB, 0);
    assert_eq!(tab(&files, |p, _| p.active), Some(0));
    tab(&files, |p, cx| {
        p.close_others(cx, 1);
        assert_eq!(paths(p), ["c.rs"]);
        assert_eq!(p.active, Some(0));
    });
    // Past twenty tabs the oldest other one closes.
    tab(&files, |p, cx| {
        for i in 0..MAX_TABS {
            p.open_path(cx, &format!("f{i}.rs"));
        }
        assert_eq!(p.tabs.len(), MAX_TABS);
        assert_eq!(p.tabs[0].path, "f0.rs");
        assert!(!paths(p).contains(&"c.rs".to_string()));
        assert_eq!(p.active, Some(MAX_TABS - 1));
    });
    files.destroy();
}

// MARK: - The index

fn seen(repo: &Arc<Mutex<Repo>>) -> Vec<String> {
    std::mem::take(&mut repo.lock().unwrap().seen)
}

#[test]
fn index_reads_the_tree_then_walks_back_through_new_commits() {
    let f = ScreenFixture::new(routes());
    let entries = [("src/a.rs", false), ("src/b.rs", false), ("README.md", false), ("logo.png", false)];
    let repo = Arc::new(Mutex::new(Repo {
        tree: tree_json(Some("aaaaaaa1"), &entries),
        files: HashMap::from([
            ("src/a.rs".to_string(), "fn alpha() {}\n".to_string()),
            ("src/b.rs".to_string(), "struct Beta;\n".to_string()),
            ("README.md".to_string(), "# Alpha and beta\n".to_string()),
        ]),
        commit_status: 200,
        ..Default::default()
    }));
    serve(&f, repo.clone());
    let files = host();

    // A first read: the tree, then (no index on disk) every indexable file at the tree's commit.
    tab(&files, |p, cx| p.open(cx));
    settle(&files, |p| p.index.sha.as_deref() == Some("aaaaaaa1") && p.target.is_none());
    let urls = seen(&repo);
    assert_eq!(urls.len(), 4, "{urls:?}");
    assert!(urls[0].contains("/repo/tree"));
    let mut fetched: Vec<String> = urls[1..].iter().map(|u| query_value(u, "path").unwrap()).collect();
    fetched.sort();
    assert_eq!(fetched, ["README.md", "src/a.rs", "src/b.rs"]);
    assert!(urls[1..].iter().all(|u| query_value(u, "ref").as_deref() == Some("aaaaaaa1")));
    tab(&files, |p, cx| {
        assert_eq!(p.index.count(), 3);
        assert!(p.index.symbols.iter().any(|s| s.name == "Beta"));
        // Go to Class and Find in Files search it.
        p.set_mode(cx, FIND_CLASSES);
        p.query = Some("beta".into());
        p.find_update();
        assert_eq!(p.results.len(), 1);
        p.set_mode(cx, FIND_TEXT);
        assert_eq!(p.hits.len(), 2);
        assert_eq!(p.text_total, 2);
    });
    assert!(contains(&draw(&files), "2 lines"));
    tab(&files, |p, _| p.find_clear());

    // The branch moves on: the index walks back to its own commit and reads only what changed.
    {
        let mut r = repo.lock().unwrap();
        r.tree = tree_json(Some("bbbbbbb2"), &entries);
        r.files.insert("src/a.rs".into(), "fn alpha2() {}\n".into());
        r.commit = r#"{"commit":{"parents":["aaaaaaa1"]},"files":[{"filename":"src/a.rs"}]}"#.into();
    }
    tab(&files, |p, cx| p.refresh(cx));
    settle(&files, |p| p.index.sha.as_deref() == Some("bbbbbbb2") && p.target.is_none());
    let urls = seen(&repo);
    assert_eq!(urls.len(), 3, "{urls:?}");
    assert!(urls[0].contains("/repo/tree"));
    assert!(urls[1].contains("/commits/bbbbbbb2"));
    assert_eq!(query_value(&urls[2], "path").as_deref(), Some("src/a.rs"));
    assert_eq!(query_value(&urls[2], "ref").as_deref(), Some("bbbbbbb2"));
    tab(&files, |p, _| {
        assert_eq!(p.index.count(), 3);
        assert!(p.index.symbols.iter().any(|s| s.name == "alpha2"));
        assert!(!p.index.symbols.iter().any(|s| s.name == "alpha"));
    });

    // A commit GitHub no longer has (a force push): the index is read anew.
    {
        let mut r = repo.lock().unwrap();
        r.tree = tree_json(Some("ccccccc3"), &entries);
        r.commit_status = 404;
        r.commit = r#"{"error":"Not Found"}"#.into();
    }
    tab(&files, |p, cx| p.refresh(cx));
    settle(&files, |p| p.index.sha.as_deref() == Some("ccccccc3") && p.target.is_none());
    let urls = seen(&repo);
    assert_eq!(urls.len(), 5, "{urls:?}");
    assert!(urls[1].contains("/commits/ccccccc3"));
    assert!(tab(&files, |p, _| p.index_error.is_none()));
    files.destroy();
}

#[test]
fn index_stops_on_a_failed_read_and_says_why() {
    let f = ScreenFixture::new(routes());
    let repo = Arc::new(Mutex::new(Repo {
        tree: tree_json(Some("aaaaaaa1"), &[("a.rs", false)]),
        commit_status: 200,
        ..Default::default()
    }));
    // Any answer but a 404 or 400 stops the read.
    f.wrap_transport({
        let repo = repo.clone();
        move |_, r| {
            repo.lock().unwrap().seen.push(r.url.to_string());
            if r.url.contains("/repo/tree") {
                return json_response(200, &repo.lock().unwrap().tree.clone());
            }
            json_response(500, r#"{"error":"Server exploded"}"#)
        }
    });
    let files = host();
    tab(&files, |p, cx| p.open(cx));
    settle(&files, |p| p.index_error.is_some());
    tab(&files, |p, _| {
        assert!(p.target.is_none() && p.queue.is_none());
        assert!(p.index.sha.is_none());
    });
    let doc = draw(&files);
    assert!(contains(&doc, "Indexing stopped:"));
    assert!(crate::testing::find(&doc, "Index again").is_some());
    files.destroy();
}

// MARK: - The cache

#[test]
fn tree_and_file_show_from_the_cache_while_the_server_is_read() {
    use briareus_core::cache::DiskCache;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    let f = ScreenFixture::new(routes());
    let dir = std::env::temp_dir().join("briareus-project-files-tests-cache");
    let cache = Arc::new(DiskCache::new(dir.clone()));
    cache.remove_all();
    store::with_store(|s| s.cache = Some(cache.clone()));
    // Only the tree; the index reads nothing (an image is not indexed).
    let tree = Arc::new(Mutex::new(tree_json(Some("c0ffee01"), &[("logo.png", false)])));
    let hold_tree = Arc::new(AtomicBool::new(false));
    let file_reads = Arc::new(AtomicUsize::new(0));
    f.wrap_transport({
        let (tree, hold_tree, file_reads) = (tree.clone(), hold_tree.clone(), file_reads.clone());
        move |t, r| {
            if r.url.contains("/repo/tree") {
                if hold_tree.load(Ordering::SeqCst) {
                    t.entered.set();
                    t.resume.wait(10000);
                }
                return json_response(200, &tree.lock().unwrap());
            }
            if !r.url.contains("/repo/file") {
                return json_response(500, r#"{"error":"Not here"}"#);
            }
            file_reads.fetch_add(1, Ordering::SeqCst);
            json_response(200, r#"{"path":"logo.png","content":"not really a png\n","size":17}"#)
        }
    });

    // A first visit reads both from the server and keeps them.
    let files = host();
    tab(&files, |p, cx| {
        p.open(cx);
        p.open_path(cx, "logo.png");
    });
    settle(&files, |p| p.active_file().is_some_and(|t| t.loaded));
    assert_eq!(file_reads.load(Ordering::SeqCst), 1);
    files.destroy();
    let end = Instant::now() + Duration::from_secs(10);
    let file_key = ProjectFiles::file_key("o/r", "c0ffee01", "logo.png");
    while cache.bytes("repo-tree:o/r@").is_none() || cache.bytes(&file_key).is_none() {
        assert!(Instant::now() < end, "the tree and the file were not kept");
        std::thread::sleep(Duration::from_millis(2));
    }

    // The next visit shows the kept tree while the server is read, and the file at its commit without asking for it.
    hold_tree.store(true, Ordering::SeqCst);
    *tree.lock().unwrap() = tree_json(Some("c0ffee02"), &[("logo.png", false), ("icon.png", false)]);
    let files = host();
    tab(&files, |p, cx| p.open(cx));
    settle(&files, |p| p.active_file().is_some_and(|t| t.loaded));
    tab(&files, |p, _| {
        assert!(p.req.is_some(), "the server has not answered");
        assert_eq!(p.tree.as_ref().and_then(|t| t.sha.as_deref()), Some("c0ffee01"));
        assert_eq!(p.active_file().unwrap().read_at.as_deref(), Some("c0ffee01"));
    });
    assert!(contains(&draw(&files), "Reading"));
    assert_eq!(file_reads.load(Ordering::SeqCst), 1);

    // The server's answer replaces it; the file at the new commit is read from the server.
    f.resume().set();
    settle(&files, |p| p.req.is_none() && p.active_file().is_some_and(|t| t.read_at.as_deref() == Some("c0ffee02")));
    tab(&files, |p, _| assert_eq!(p.tree.as_ref().unwrap().file_count(), 2));
    assert_eq!(file_reads.load(Ordering::SeqCst), 2);
    files.destroy();
    store::with_store(|s| s.cache = None);
    cache.remove_all();
}
