//! A pull request's changed files (app/screen_files*.c) and the Database tab (app/project_db*.c). The C suites have
//! no cases for either; these cover the tree, the diff, the paged read and the Database tab's server list.

use crate::doc::Doc;
use crate::project::db::ProjectDb;
use crate::project::{ProjectTab, TabScreen};
use crate::screens::files::FilesScreen;
use crate::screens::{self, HeaderInfo, ScreenRef};
use crate::testing::{ScreenFixture, click, draw, find};
use briareus_core::api::TransportResponse;
use briareus_core::models::{Project, Route};
use std::sync::{Arc, Mutex};

fn route(method: &str, path: &str) -> Route {
    Route { method: method.into(), path: path.into(), access: "read".into() }
}

fn project() -> Project {
    Project { repo: "o/r".into(), ..Default::default() }
}

fn json_response(status: i32, body: &str) -> Result<TransportResponse, Option<String>> {
    Ok(TransportResponse { status, content_type: Some("application/json".into()), retry_after: None, body: body.as_bytes().to_vec() })
}

fn contains(doc: &Doc, text: &str) -> bool {
    doc.items.iter().any(|i| i.text.as_deref().is_some_and(|t| t.contains(text)))
}

/// The URLs the fixture's transport is asked for, answered as it answers them.
fn record(f: &ScreenFixture) -> Arc<Mutex<Vec<String>>> {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    f.wrap_transport(move |t, r| {
        log.lock().unwrap().push(r.url.to_string());
        t.round_trip(r)
    });
    seen
}

fn last(seen: &Arc<Mutex<Vec<String>>>) -> String {
    seen.lock().unwrap().last().cloned().unwrap_or_default()
}

fn show(s: &ScreenRef) {
    s.with(|s, cx| s.visible(cx, true)).expect("the screen is not busy");
}

const PAGE: &str = r#"{"pr":{"headSha":"h1","baseSha":"b1"},"nextPage":null,"files":[
  {"filename":"src/Services/Export/a.rs","status":"modified","additions":1,"deletions":1,"patch":"@@ -1,2 +1,2 @@\n-old a\n+new a\n same"},
  {"filename":"src/Services/Export/b.rs","status":"added","additions":2,"deletions":0,"patch":"@@ -0,0 +1,2 @@\n+first b\n+second b"},
  {"filename":"README.md","status":"modified","additions":1,"deletions":0,"patch":"@@ -1 +1 @@\n+readme line"},
  {"filename":"docs/logo.png","status":"added","additions":0,"deletions":0}]}"#;

/// The standalone screen of #7 with its one page read.
fn loaded(f: &mut ScreenFixture) -> ScreenRef {
    f.state().read_response = Some(PAGE.into());
    let s = screens::files::new(&project(), 7);
    f.mount(&s);
    show(&s);
    f.pump(1);
    s
}

fn position(doc: &Doc, text: &str) -> usize {
    find(doc, text).unwrap_or_else(|| panic!("no item {text:?}"))
}

#[test]
fn files_screen_header_names_the_pull_request() {
    let _f = ScreenFixture::new(vec![route("GET", "/pulls/{pr}/files")]);
    let s = screens::files::new(&project(), 7);
    assert_eq!(s.id(), Some("files:o/r#7"));
    let mut info = HeaderInfo::default();
    s.with(|s, cx| s.header(cx, &mut info));
    assert_eq!(info.title, "#7");
    assert_eq!(info.subtitle, "Files changed");
}

#[test]
fn archive_action_uses_the_pull_head_and_requires_the_route() {
    let mut f = ScreenFixture::new(vec![route("GET", "/pulls/{pr}/files")]);
    let seen = record(&f);
    let s = loaded(&mut f);
    assert!(find(&draw(&s), "Download archive").is_none());

    crate::store::with_store(|store| store.routes.push(route("GET", "/repo/archive")));
    f.state().read_status = 503;
    f.state().read_response = Some(r#"{"error":"Archive unavailable"}"#.into());
    click(&s, "Download archive");
    f.pump(1);
    assert_eq!(last(&seen), "https://example.com/api/v1/repo/archive?repo=o%2Fr&ref=h1");
    assert!(contains(&draw(&s), "Archive unavailable"));
    s.destroy();
}

#[test]
fn tree_joins_single_child_directories_and_lists_directories_first() {
    let mut f = ScreenFixture::new(vec![route("GET", "/pulls/{pr}/files")]);
    let seen = record(&f);
    let s = loaded(&mut f);
    let url = last(&seen);
    assert!(url.contains("pulls/7/files"), "{url}");
    let doc = draw(&s);
    assert!(find(&doc, "4 files").is_some());
    // `src` holds only `Services`, which holds only `Export`: one row.
    assert!(find(&doc, "src").is_none());
    assert!(find(&doc, "Services").is_none());
    let joined = position(&doc, "src/Services/Export");
    // `docs` holds a file, so it stays a row of its own.
    let docs = position(&doc, "docs");
    let readme = position(&doc, "README.md");
    assert!(docs < joined && joined < readme, "directories first, by name");
    assert!(joined < position(&doc, "a.rs") && position(&doc, "a.rs") < position(&doc, "b.rs"));
}

#[test]
fn toggling_a_folder_hides_and_shows_its_files() {
    let mut f = ScreenFixture::new(vec![route("GET", "/pulls/{pr}/files")]);
    let s = loaded(&mut f);
    click(&s, "src/Services/Export");
    let doc = draw(&s);
    assert!(find(&doc, "src/Services/Export").is_some());
    assert!(find(&doc, "a.rs").is_none() && find(&doc, "b.rs").is_none());
    assert!(find(&doc, "README.md").is_some());
    click(&s, "src/Services/Export");
    let doc = draw(&s);
    assert!(find(&doc, "a.rs").is_some() && find(&doc, "b.rs").is_some());
}

#[test]
fn selecting_a_file_shows_its_diff() {
    let mut f = ScreenFixture::new(vec![route("GET", "/pulls/{pr}/files")]);
    let s = loaded(&mut f);
    // The first file of the list is chosen until another is.
    let doc = draw(&s);
    assert!(find(&doc, "src/Services/Export/a.rs").is_some());
    assert!(find(&doc, "new a").is_some());
    assert!(find(&doc, "first b").is_none());
    click(&s, "b.rs");
    let doc = draw(&s);
    assert!(find(&doc, "src/Services/Export/b.rs").is_some());
    assert!(find(&doc, "first b").is_some() && find(&doc, "second b").is_some());
    assert!(find(&doc, "new a").is_none());
    assert!(find(&doc, "Scroll long lines").is_some());
    // A file without a patch says so.
    click(&s, "logo.png");
    let doc = draw(&s);
    assert!(find(&doc, "No diff available").is_some());
    assert!(find(&doc, "Scroll long lines").is_none());
    // Wrapping toggles.
    click(&s, "README.md");
    click(&s, "Scroll long lines");
    assert!(find(&draw(&s), "Wrap long lines").is_some());
}

#[test]
fn pull_files_reads_page_by_page_pinned_to_the_first_revision() {
    let mut f = ScreenFixture::new(vec![route("GET", "/pulls/{pr}/files")]);
    let seen = Arc::new(Mutex::new(Vec::<String>::new()));
    let log = seen.clone();
    f.wrap_transport(move |t, r| {
        t.state().reads += 1;
        log.lock().unwrap().push(r.url.to_string());
        if r.url.contains("page=2") {
            json_response(200, r#"{"pr":{"headSha":"h1","baseSha":"b1"},"nextPage":null,"files":[{"filename":"b.txt","status":"added"}]}"#)
        } else {
            json_response(200, r#"{"pr":{"headSha":"h1","baseSha":"b1"},"nextPage":2,"files":[{"filename":"a.txt","status":"modified"}]}"#)
        }
    });
    let s = screens::files::new(&project(), 7);
    f.mount(&s);
    show(&s);
    f.pump(1);
    let doc = draw(&s);
    assert!(find(&doc, "1 file").is_some());
    assert!(contains(&doc, "Loading more files"));
    assert!(s.with_as(|h: &mut FilesScreen, _| h.files.started()).unwrap());
    // The layout's one-shot timer reads the next page.
    s.with(|s, cx| s.timer(cx, 5));
    f.pump(1);
    let urls = seen.lock().unwrap().clone();
    assert_eq!(urls.len(), 2);
    assert!(!urls[0].contains("page="), "{}", urls[0]);
    assert!(urls[1].contains("page=2") && urls[1].contains("headSha=h1") && urls[1].contains("baseSha=b1"), "{}", urls[1]);
    let doc = draw(&s);
    assert!(find(&doc, "2 files").is_some());
    assert!(find(&doc, "a.txt").is_some() && find(&doc, "b.txt").is_some());
    assert!(!contains(&doc, "Loading more files"));
}

#[test]
fn a_revision_changed_while_reading_starts_over() {
    let mut f = ScreenFixture::new(vec![route("GET", "/pulls/{pr}/files")]);
    f.wrap_transport(move |t, r| {
        let n = {
            let mut st = t.state();
            st.reads += 1;
            st.reads
        };
        if r.url.contains("page=2") {
            return json_response(409, r#"{"error":"changed"}"#);
        }
        if n == 1 {
            json_response(200, r#"{"pr":{"headSha":"h1","baseSha":"b1"},"nextPage":2,"files":[{"filename":"old.txt"}]}"#)
        } else {
            json_response(200, r#"{"pr":{"headSha":"h2","baseSha":"b1"},"nextPage":null,"files":[{"filename":"new.txt"}]}"#)
        }
    });
    let s = screens::files::new(&project(), 7);
    f.mount(&s);
    show(&s);
    f.pump(1);
    s.with(|s, cx| s.timer(cx, 5));
    // The 409, then page 1 of the new revision.
    f.pump(2);
    let doc = draw(&s);
    assert!(contains(&doc, "This pull request changed while reading."));
    assert!(find(&doc, "new.txt").is_some());
    assert!(find(&doc, "old.txt").is_none());
}

#[test]
fn files_are_not_read_without_the_route() {
    let mut f = ScreenFixture::new(vec![route("GET", "/repo/tree")]);
    let s = screens::files::new(&project(), 7);
    f.mount(&s);
    show(&s);
    assert_eq!(f.reads(), 0);
    assert!(contains(&draw(&s), "Loading changes"));
}

// MARK: - The Database tab

fn db_routes() -> Vec<Route> {
    vec![route("GET", "/settings/ssh/servers"), route("GET", "/settings/ssh/servers/{id}/db-credentials")]
}

fn db_host() -> ScreenRef {
    TabScreen::new(Some("id"), "Database", |host| ProjectDb::new("o/r", host, 1000))
}

const SERVERS: &str = r#"{"servers":[
  {"id":1700000000000,"repo":"o/r","label":"Prod","username":"deploy","host":"db.example.com","port":2222,"hasDbCredentials":true},
  {"id":2,"repo":"other/x","label":"Elsewhere","host":"x.example.com"},
  {"id":3,"repo":"o/r","username":"root","host":"h2"}]}"#;

#[test]
fn database_tab_lists_the_projects_ssh_servers() {
    let mut f = ScreenFixture::new(db_routes());
    assert!(crate::project::db::offered());
    let seen = record(&f);
    f.state().read_response = Some(SERVERS.into());
    let s = db_host();
    f.mount(&s);
    show(&s);
    f.pump(1);
    assert!(last(&seen).contains("settings/ssh/servers"));
    let doc = draw(&s);
    assert!(find(&doc, "Prod").is_some());
    assert!(find(&doc, "root@h2").is_some());
    assert!(find(&doc, "Elsewhere").is_none());
    assert!(find(&doc, "No table selected").is_some());

    // A server without a stored login says where to add one, without a request.
    click(&s, "root@h2");
    assert_eq!(f.reads(), 1);
    assert!(contains(&draw(&s), "No database login is stored for this server."));

    // One with a login reads it, then lists its databases over SSH, which tests never start (`ssh_query::run`).
    f.state().read_response = Some(r#"{"credentials":{"host":"127.0.0.1","port":3306,"username":"u","password":"p"}}"#.into());
    click(&s, "Prod");
    f.pump(1);
    assert!(last(&seen).contains("servers/1700000000000/db-credentials"), "{}", last(&seen));
    assert!(contains(&draw(&s), "Tests do not start ssh.exe."));
}

#[test]
fn database_tab_is_not_offered_without_the_route() {
    let mut f = ScreenFixture::new(vec![route("GET", "/settings/ssh/servers")]);
    assert!(!crate::project::db::offered());
    let s = db_host();
    f.mount(&s);
    show(&s);
    assert_eq!(f.reads(), 0);
    let doc = draw(&s);
    assert!(contains(&doc, "needs an Admin token"));
    assert!(s.with_as(|h: &mut TabScreen<ProjectDb>, cx| { h.tab.refresh(cx); h.tab.servers.is_empty() }).unwrap());
}
