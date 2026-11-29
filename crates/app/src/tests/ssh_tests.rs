//! The SSH sessions tab (project/ssh/), the terminal sessions under it (terminal.rs) and SQL over SSH (ssh_query.rs).
//! Ported from tests/app_ssh_servers_tests.c (the cases on the tab and its sessions), app_sql_tests.c and the terminal
//! argument case of app_common_tests.c. Sessions start no program: a launcher stands in for ssh.exe.

use crate::doc::Doc;
use crate::pane::Pane;
use crate::project::ssh::internal::{A_FOLDER, A_SERVER, A_TAB};
use crate::project::ssh::{ProjectSsh, offered, servers_ssh_changed, servers_ssh_scope_changed, servers_ssh_sessions_reset};
use crate::screens::{Cx, Screen, ScreenRef};
use crate::ssh_query::{SqlLogin, remote_command, sh_quote, sql_ident, sql_table_parse};
use crate::store;
use crate::terminal::{self as term, TermTarget, target_problem};
use crate::testing::{FIXTURE_TOKEN, ScreenFixture};
use briareus_core::api::{ApiClient, ServerAddress};
use briareus_core::json::Json;
use briareus_core::models::Route;
use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::Graphics::Gdi::{MapWindowPoints, RDW_INVALIDATE, RDW_UPDATENOW, RedrawWindow};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetFocus, SetFocus};
use windows::Win32::UI::WindowsAndMessaging::{GetWindowRect, IsWindowVisible};

const OLD_ROWS: &str = r#"{"servers":[{"id":1,"repo":"o/one","label":"Old"}]}"#;
const NEW_ROWS: &str = r#"{"servers":[{"id":2,"repo":"o/two","label":"New"}]}"#;
const WEB_ROW: &str = r#"{"id":1,"repo":"o/one","label":"Web","username":"deploy","host":"fake.example"}"#;

fn routes() -> Vec<Route> {
    vec![Route { method: "GET".into(), path: "/settings/ssh/servers".into(), access: "admin".into() }]
}

/// A screen hosting the tab, as the project tabs and the SSH servers page do.
struct Host {
    ssh: ProjectSsh,
}

impl Screen for Host {
    fn layout(&mut self, cx: &Cx, doc: &mut Doc) {
        let w = doc.width;
        self.ssh.layout(cx, doc, w);
    }
    fn action(&mut self, cx: &Cx, action: i32, arg: isize, pt: POINT) {
        self.ssh.action(cx, action, arg, pt);
    }
    fn place(&mut self, cx: &Cx, content: &RECT, scroll_y: i32) {
        self.ssh.place(cx, Some(content), scroll_y, true);
    }
    fn destroy(&mut self, cx: &Cx) {
        self.ssh.destroy(cx);
    }
}

fn host(repo: Option<&str>, base: i32) -> ScreenRef {
    let ssh = ProjectSsh::new(repo, |s| s.as_any_mut().downcast_mut::<Host>().map(|h| &mut h.ssh), base);
    ScreenRef::new(Some("ssh-test"), Host { ssh })
}

fn with<R>(s: &ScreenRef, f: impl FnOnce(&mut ProjectSsh, &Cx) -> R) -> R {
    s.with_as(|h: &mut Host, cx| f(&mut h.ssh, cx)).expect("the host is not busy")
}

thread_local! {
    static LAUNCHES: Cell<usize> = const { Cell::new(0) };
}

fn fake_launcher() {
    LAUNCHES.with(|l| l.set(0));
    term::set_launcher(Some(Rc::new(|target: &TermTarget| {
        assert_eq!(target.host, "fake.example");
        LAUNCHES.with(|l| l.set(l.get() + 1));
        Ok(())
    })));
}

fn launches() -> usize {
    LAUNCHES.with(Cell::get)
}

/// Captures the response before blocking: a cancelled old read must not replace a newer answer.
fn snapshot_transport(f: &ScreenFixture) {
    f.wrap_transport(|t, r| {
        let snapshot = t.state().read_response.clone();
        let mut response = t.round_trip(r)?;
        response.body = snapshot.unwrap_or_else(|| "{}".into()).into_bytes();
        Ok(response)
    });
}

fn label_of(p: &ProjectSsh, i: usize) -> String {
    p.rows().at(i).get("label").str_or("").to_string()
}

fn visible(t: term::TermId) -> bool {
    // SAFETY: a plain query.
    unsafe { IsWindowVisible(term::hwnd(t)) }.as_bool()
}

fn focused(t: term::TermId) -> bool {
    // SAFETY: a plain query.
    unsafe { GetFocus() == term::hwnd(t) }
}

fn lay_out(s: &ScreenRef, pane: &Pane, width: i32) -> Doc {
    let mut doc = Doc::new();
    doc.begin(width);
    let _ = pane;
    with(s, |p, cx| p.layout(cx, &mut doc, width));
    doc.end();
    doc
}

fn repaint(pane: &Pane) {
    // SAFETY: the fixture's own pane window.
    unsafe {
        let _ = RedrawWindow(Some(pane.hwnd()), None, None, RDW_INVALIDATE | RDW_UPDATENOW);
    }
}

// MARK: - app_ssh_servers_tests.c

#[test]
fn ssh_settings_and_refresh_supersede_blocked_reads() {
    let f = ScreenFixture::new(routes());
    snapshot_transport(&f);
    let s = host(None, 700);
    {
        let mut st = f.state();
        st.read_response = Some(OLD_ROWS.into());
        st.block_read = true;
    }
    with(&s, |p, cx| p.load(cx));
    assert!(f.entered().wait(10000));
    {
        let mut st = f.state();
        st.block_read = false;
        st.read_response = Some(NEW_ROWS.into());
    }
    // The blocked read is cancelled and a new one asked for.
    servers_ssh_changed();
    assert!(with(&s, |p, _| store::is_pending(&p.req)));
    f.pump(1);
    assert_eq!(with(&s, |p, _| (p.rows().count(), label_of(p, 0))), (1, "New".to_string()));
    f.resume().set();
    f.pump(1);
    assert_eq!(with(&s, |p, _| label_of(p, 0)), "New");
    with(&s, |p, cx| p.refresh(cx));
    f.pump(1);
    assert_eq!(f.reads(), 3);
    f.state().read_response = Some("{}".into());
    with(&s, |p, cx| p.refresh(cx));
    f.pump(1);
    assert!(with(&s, |p, _| p.error().is_some() && p.rows().count() == 1));
    f.state().read_response = Some(NEW_ROWS.into());
    with(&s, |p, cx| p.refresh(cx));
    f.pump(1);
    assert!(with(&s, |p, _| p.error().is_none()));
}

#[test]
fn ssh_auth_and_project_resets_cancel_stale_reads_and_destruction_releases_ownership() {
    let f = ScreenFixture::new(routes());
    let s = host(None, 700);
    {
        let mut st = f.state();
        st.read_response = Some(OLD_ROWS.into());
        st.block_read = true;
    }
    with(&s, |p, cx| p.load(cx));
    assert!(f.entered().wait(10000));
    with(&s, |p, _| briareus_core::ssh_servers::ssh_server_folder_toggle(&mut p.folded, "o/one", Some("")));
    store::with_store(|st| st.device.id = "another-device".into());
    servers_ssh_scope_changed();
    // The stale read was cancelled and everything read for the old scope is gone.
    assert!(with(&s, |p, _| !store::is_pending(&p.req) && p.rows().count() == 0 && p.folded.count() == 0));
    f.resume().set();
    f.pump(1);
    assert_eq!(with(&s, |p, _| p.rows().count()), 0);

    // Same client, changed project scope must invalidate an in-flight list too.
    f.entered().reset();
    f.resume().reset();
    with(&s, |p, cx| p.refresh(cx));
    assert!(f.entered().wait(10000));
    store::with_store(|st| st.device.repos = vec!["o/two".into()]);
    servers_ssh_scope_changed();
    assert!(with(&s, |p, _| !store::is_pending(&p.req)));
    f.resume().set();
    f.pump(1);
    assert_eq!(with(&s, |p, _| p.rows().count()), 0);

    // Sign-out discards old lists, then a subsequent connection can read again.
    let client = store::with_store(|st| st.client.take());
    servers_ssh_scope_changed();
    assert!(!with(&s, |p, _| p.current()));
    store::with_store(|st| st.client = client);
    {
        let mut st = f.state();
        st.block_read = false;
        st.read_response = Some(NEW_ROWS.into());
    }
    with(&s, |p, cx| p.load(cx));
    f.pump(1);
    assert_eq!(with(&s, |p, _| p.rows().count()), 1);

    f.state().block_read = true;
    f.entered().reset();
    f.resume().reset();
    with(&s, |p, cx| p.refresh(cx));
    assert!(f.entered().wait(10000));
    let address = ServerAddress::parse("https://replacement.example").expect("the address parses");
    let replacement = Arc::new(ApiClient::new(&address, FIXTURE_TOKEN).expect("the token is valid"));
    replacement.set_transport(f.transport.clone());
    store::with_store(|st| st.client = Some(replacement.clone()));
    servers_ssh_scope_changed();
    assert!(with(&s, |p, _| !store::is_pending(&p.req) && p.rows().count() == 0));
    f.resume().set();
    f.pump(1);
    assert_eq!(with(&s, |p, _| p.rows().count()), 0);
    f.entered().reset();
    f.resume().reset();
    with(&s, |p, cx| p.refresh(cx));
    assert!(f.entered().wait(10000));
    // Destroying the page releases the read; its answer goes nowhere.
    s.destroy();
    drop(s);
    store::with_store(|st| st.client = Some(f.client.clone()));
    f.resume().set();
    f.pump(1);
}

#[test]
fn ssh_global_and_project_views_reuse_sessions_and_preserve_cycling_and_reconnect() {
    let mut f = ScreenFixture::new(routes());
    let global = host(None, 700);
    let pane = f.mount(&global);
    let project = host(Some("o/one"), 710);
    project.set_pane(Some(&pane));
    let mut row = Json::parse_str(WEB_ROW).expect("the row parses");
    fake_launcher();
    with(&global, |p, cx| p.connect_row(cx, &row));
    assert_eq!((term::count(), launches()), (1, 1));
    let one = term::active().expect("a session is active");
    assert_eq!(term::group(one), "o/one");
    term::place(one, Some(&RECT { left: 0, top: 0, right: 300, bottom: 200 }), true);
    assert!(visible(one));
    // Another page going away leaves the session alone.
    let candidate = host(None, 720);
    candidate.destroy();
    assert!(visible(one));
    with(&project, |p, cx| p.connect_row(cx, &row));
    assert_eq!((term::active(), launches()), (Some(one), 1));
    row.set_num("id", 2.0);
    row.set("repo", "o/two");
    with(&global, |p, cx| p.connect_row(cx, &row));
    let two = term::active().expect("a session is active");
    assert_eq!(term::count(), 2);
    assert_eq!(with(&global, |p, _| p.tab_label(one)), "Web \u{00B7} o/one");
    assert_eq!(with(&global, |p, _| p.tab_label(two)), "Web \u{00B7} o/two");
    assert_eq!(with(&project, |p, _| p.shown_term()), Some(one));
    assert_eq!(with(&global, |p, _| p.shown_term()), Some(two));

    with(&global, |p, _| {
        p.loaded = true;
        p.rows.push(row.clone());
    });
    let doc = lay_out(&global, &pane, pane.content_width());
    let content = pane.content_rect();
    assert_eq!(doc.regions.len(), 1);
    let folder_top = doc.items.iter().find(|i| i.action == 700 + A_FOLDER).map(|i| i.rc.top).expect("a folder");
    assert_eq!(folder_top, doc.regions[0].view.top);
    let term_rc = with(&global, |p, _| p.term_rect());
    let tabs: Vec<_> = doc.items.iter().filter(|i| i.action == 700 + A_TAB).collect();
    assert!(!tabs.is_empty());
    for tab in tabs {
        assert_eq!(tab.rc.top, folder_top);
        assert!(tab.rc.bottom < term_rc.top);
    }
    assert!(term_rc.top > doc.regions[0].view.top);
    assert!(term_rc.bottom <= content.bottom - content.top);
    with(&global, |p, cx| p.place(cx, Some(&content), 0, true));
    let mut rc = RECT::default();
    // SAFETY: plain queries of the session's window.
    unsafe {
        let _ = GetWindowRect(term::hwnd(two), &mut rc);
        let mut pts = [POINT { x: rc.left, y: rc.top }, POINT { x: rc.right, y: rc.bottom }];
        MapWindowPoints(None, Some(pane.hwnd()), &mut pts);
        rc = RECT { left: pts[0].x, top: pts[0].y, right: pts[1].x, bottom: pts[1].y };
    }
    assert_eq!(rc.top, content.top + term_rc.top);
    assert!(rc.bottom <= content.bottom);

    term::cycle_all(two, true);
    term::cycle(two, false);
    assert_eq!(term::active(), Some(one));
    term::cycle_all(one, false);
    term::cycle(one, false);
    assert_eq!(term::active(), Some(one));
    term::cycle_all(one, true);
    term::cycle(one, true);
    assert_eq!(term::active(), Some(two));
    assert_eq!(term::reconnect(one), Ok(()));
    assert_eq!(launches(), 3);
    with(&global, |p, cx| p.connect_row(cx, &row));
    assert_eq!((term::active(), launches()), (Some(two), 3));
    // A scope transition retires sessions as well as lists; the next account cannot reuse a registry id.
    f.set_permission("read");
    servers_ssh_scope_changed();
    assert_eq!(term::count(), 0);
    assert!(!offered());
    with(&global, |p, cx| p.connect_row(cx, &row));
    assert_eq!(launches(), 3);
    servers_ssh_sessions_reset();
    term::set_launcher(None);
}

#[test]
fn ssh_clicks_on_a_session_give_it_back_the_keyboard() {
    // The C drives the SSH servers page (agent `settings`); a host of the global tab stands in for it.
    let mut f = ScreenFixture::new(routes());
    f.state().read_response = Some(format!(r#"{{"servers":[{WEB_ROW}]}}"#));
    let s = host(None, 700);
    let pane = f.mount(&s);
    pane.set_root(Some(s.clone()));
    with(&s, |p, cx| p.load(cx));
    f.pump(1);
    fake_launcher();
    let hwnd = pane.hwnd();
    let click = |action: i32| {
        // Each click first takes the keyboard to the pane, as the pane's mouse_down does; the repaint places the
        // session.
        // SAFETY: the fixture's pane window.
        unsafe {
            let _ = SetFocus(Some(hwnd));
        }
        crate::testing::action(&s, action, 0);
        repaint(&pane);
    };
    click(700 + A_SERVER);
    let t = term::active().expect("a session is open");
    assert_eq!(launches(), 1);
    assert!(focused(t));
    // The session's own tab and its server change nothing else, yet it takes the keyboard back.
    click(700 + A_TAB);
    assert!(focused(t));
    click(700 + A_SERVER);
    assert!(focused(t));
    assert_eq!(launches(), 1);
    // Folding a project in the list leaves the keyboard with the list.
    click(700 + A_FOLDER);
    // SAFETY: a plain query.
    assert_eq!(unsafe { GetFocus() }, hwnd);
    servers_ssh_sessions_reset();
    term::set_launcher(None);
    pane.set_root(None);
}

#[test]
fn ssh_views_in_other_panes_leave_a_shown_session_and_its_keyboard_alone() {
    let mut f = ScreenFixture::new(routes());
    let global = host(None, 700);
    let pane = f.mount(&global);
    let other = Pane::create(f.parent.expect("the fixture's parent"), false);
    other.set_bounds(&RECT { left: 0, top: 0, right: 450, bottom: 2000 });
    other.show(true);
    let project = host(Some("o/one"), 710);
    project.set_pane(Some(&other));
    let row = Json::parse_str(WEB_ROW).expect("the row parses");
    fake_launcher();
    with(&global, |p, cx| p.connect_row(cx, &row));
    let t = term::active().expect("a session is open");
    with(&global, |p, _| {
        p.loaded = true;
        p.rows.push(row.clone());
    });
    let _doc = lay_out(&global, &pane, pane.content_width());
    let content = pane.content_rect();
    with(&global, |p, cx| p.place(cx, Some(&content), 0, true));
    assert!(visible(t) && focused(t));
    // The same project's page on another tab, in its own pane, hides its own sessions only.
    with(&project, |p, cx| p.place(cx, None, 0, false));
    assert!(visible(t) && focused(t));
    project.destroy();
    global.destroy();
    servers_ssh_sessions_reset();
    other.destroy();
    term::set_launcher(None);
}

#[test]
fn ssh_sidebar_reaches_the_last_server_and_retains_scroll_on_resize() {
    let mut f = ScreenFixture::new(routes());
    let s = host(None, 700);
    let pane = f.mount(&s);
    with(&s, |p, _| {
        p.loaded = true;
        for i in 0..40 {
            let mut row = Json::object();
            row.set_num("id", f64::from(i));
            row.set("repo", "o/one");
            row.set("label", "Synthetic server");
            row.set("host", "fake.example");
            p.rows.push(row);
        }
    });
    let mut doc = Doc::new();
    doc.begin(900);
    with(&s, |p, cx| p.layout(cx, &mut doc, 900));
    doc.end();
    let content = pane.content_rect();
    assert_eq!(doc.regions.len(), 1);
    assert!(doc.regions[0].max > 0);
    assert!(doc.regions[0].view.top > 0);
    assert!(doc.regions[0].view.bottom <= content.bottom - content.top);
    let top = doc.regions[0].view.top;
    assert!(doc.region_wheel(1, top + 1, 100000));
    let scroll = doc.regions[0].scroll;
    assert!(scroll > 0);
    let last = doc.items.iter().position(|i| i.action == 700 + A_SERVER && i.arg == 39).expect("the last server");
    let rc = doc.items[last].rc;
    assert_eq!(doc.hit(rc.left + 1, rc.top + 1), Some(last));
    doc.begin(600);
    with(&s, |p, cx| p.layout(cx, &mut doc, 600));
    doc.end();
    assert_eq!(doc.regions[0].scroll, scroll);
}

// Not ported here: "SSH global page refreshes and resets without a search control" and "SSH global navigation uses
// admin capability gating" drive screen_ssh_servers.c and the projects sidebar, which agents `settings` and `home` own.

// MARK: - app_common_tests.c

#[test]
fn terminal_argument_characters() {
    let mut target = TermTarget { host: "Example-09.local".into(), user: "User_09.$".into(), port: 22, ..Default::default() };
    assert_eq!(target_problem(&target), None);
    target.host = "[fe80::1%eth0]".into();
    target.user = "domain\\user".into();
    assert_eq!(target_problem(&target), None);
    target.host = "\u{e9}xample.local".into();
    target.user = "\u{e9}ric".into();
    assert_eq!(target_problem(&target), None);
    for invalid in ["-option", "two words", "host;command", "host\ncommand", "host\"quote"] {
        target.host = invalid.into();
        assert!(target_problem(&target).is_some(), "host {invalid:?}");
        target.host = "localhost".into();
        target.user = invalid.into();
        assert!(target_problem(&target).is_some(), "user {invalid:?}");
        target.user = "user".into();
    }
}

#[test]
fn terminal_sessions_track_titles_and_close_to_the_next() {
    // No C counterpart: the registry's own bookkeeping, with the launcher standing in for ssh.exe.
    let mut f = ScreenFixture::new(routes());
    let s = host(None, 700);
    let pane = f.mount(&s);
    fake_launcher();
    let changes = Rc::new(Cell::new(0));
    let heard = changes.clone();
    let listener = term::add_listener(move || heard.set(heard.get() + 1));
    let target = |key: &str| TermTarget { key: key.into(), group: "o/one".into(), label: String::new(), user: "deploy".into(), host: "fake.example".into(), port: 2222 };
    let a = term::open(pane.hwnd(), &target("ssh:1")).expect("the session opens");
    let b = term::open(pane.hwnd(), &target("ssh:2")).expect("the session opens");
    assert!(changes.get() >= 2);
    // An empty label falls back to the host; the target reads user@host:port.
    assert_eq!(term::label(a), "fake.example");
    assert_eq!(term::target(a), "deploy@fake.example:2222");
    assert_eq!((term::find("ssh:2"), term::count_for("ssh:1")), (Some(b), 1));
    assert!(term::is_window(term::hwnd(a)) && !term::is_window(pane.hwnd()));
    // ConPTY's own title (the client's path) is no title; the shell's is.
    term::feed_for_tests(a, b"\x1b]0;C:\\Git\\usr\\bin\\ssh.exe\x07");
    assert_eq!(term::title(a), None);
    term::feed_for_tests(a, b"\x1b]0;deploy@web: ~\x07");
    assert_eq!(term::title(a).as_deref(), Some("deploy@web: ~"));
    term::set_active(Some(a));
    term::close(a);
    assert_eq!((term::count(), term::active()), (1, Some(b)));
    term::close(b);
    assert_eq!((term::count(), term::active()), (0, None));
    term::remove_listener(listener);
    // A target ssh cannot be given fails before anything starts.
    let bad = TermTarget { host: "-oProxyCommand=x".into(), ..target("ssh:3") };
    assert!(term::open(pane.hwnd(), &bad).is_err());
    assert_eq!(launches(), 2);
    term::set_launcher(None);
}

// MARK: - app_sql_tests.c

#[test]
fn batch_output_splits_into_header_and_rows() {
    let t = sql_table_parse("id\tname\tnote\n1\tAda\tNULL\n2\tGrace\ta\\tb\\nc \\\\ d\n");
    assert_eq!((t.cols, t.rows), (3, 3));
    assert_eq!(t.cell(0, 1), "name");
    assert_eq!(t.cell(1, 2), "NULL");
    assert_eq!(t.cell(2, 1), "Grace");
    assert_eq!(t.cell(2, 2), "a\tb\nc \\ d");
}

#[test]
fn one_column_keeps_empty_values_and_crlf() {
    let t = sql_table_parse("Database\r\ninformation_schema\r\n\r\nshop\r\n");
    assert_eq!((t.cols, t.rows), (1, 4));
    assert_eq!(t.cell(1, 0), "information_schema");
    assert_eq!(t.cell(2, 0), "");
    assert_eq!(t.cell(3, 0), "shop");
}

#[test]
fn short_rows_are_padded_and_empty_output_has_no_rows() {
    let t = sql_table_parse("a\tb\tc\n1\n");
    assert_eq!(t.rows, 2);
    assert_eq!(t.cell(1, 0), "1");
    assert_eq!(t.cell(1, 2), "");
    assert_eq!(sql_table_parse("").rows, 0);
}

#[test]
fn names_and_logins_are_quoted() {
    assert_eq!(sql_ident("my`table"), "`my``table`");
    assert_eq!(sh_quote("it's"), "'it'\"'\"'s'");
    let login = SqlLogin { host: String::new(), port: 0, user: "o'neil".into(), password: "secret".into() };
    let cmd = remote_command(&login);
    assert!(cmd.contains("-h '127.0.0.1' -P 3306 -u 'o'\"'\"'neil'"));
    // No backslash, which Git's msys ssh.exe would read its own way.
    assert!(!cmd.contains('\\'));
    // The password goes in through standard input, never on the command line.
    assert!(!cmd.contains("secret"));
}
