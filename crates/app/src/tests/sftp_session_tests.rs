//! The SFTP sessions (sftp_session.rs) and the project tab (project/sftp/) without sftp.exe: sessions opened with
//! no program behind them, fed what sftp prints. The C has no suite of its own for these; they cover the protocol
//! (echoes and the `version` marker), the tree, the queue and the tab's layout.

use crate::doc::Doc;
use crate::project::sftp::{self as tab, PROJECT_SFTP_ACTIONS, ProjectSftp};
use crate::screens::{Cx, HeaderInfo, Screen, ScreenRef};
use crate::sftp_session::{self as sftp, SessionId, SftpState};
use crate::terminal::TermTarget;
use crate::testing::{self, ScreenFixture};
use briareus_core::models::Route;
use windows::Win32::Foundation::POINT;

const BASE: i32 = 3000;

fn target(key: &str, group: &str, label: &str) -> TermTarget {
    TermTarget { key: key.into(), group: group.into(), label: label.into(), user: "u".into(), host: "example.org".into(), port: 22 }
}

/// A command's echo, its output, the marker's echo and answer.
fn answer(command: &str, output: &str) -> String {
    format!("sftp> {command}\r\n{output}sftp> version\r\nSFTP protocol version 3\r\n")
}

fn last_sent(id: SessionId) -> String {
    sftp::with_session(id, |s| s.sent.last().cloned()).flatten().unwrap_or_default()
}

const DIR: &str = "drwxr-xr-x    2 root     root         4096 Jan  1 12:00";
const FILE: &str = "-rw-r--r--    1 root     root           12 Jan  1 12:00";

/// A session connected at /home/u, the way there listed: "/" (etc, notes.txt; no home), "/home" (u), "/home/u"
/// (empty).
fn connected(group: &str) -> SessionId {
    let id = sftp::open_detached(&target("sftp:1", group, "box"));
    assert_eq!(last_sent(id), "pwd");
    assert_eq!(sftp::state(id), SftpState::Connecting);
    sftp::feed(id, &answer("pwd", "Remote working directory: /home/u\r\n"));
    assert_eq!(sftp::state(id), SftpState::Ready);
    assert_eq!(sftp::home(id).as_deref(), Some("/home/u"));
    assert_eq!(last_sent(id), "ls -la /");
    sftp::feed(id, &answer("ls -la /", &format!("total 8\r\n{DIR} .\r\n{DIR} etc\r\n{FILE} notes.txt\r\n")));
    assert_eq!(last_sent(id), "ls -la /home/");
    sftp::feed(id, &answer("ls -la /home/", &format!("{DIR} u\r\n")));
    assert_eq!(last_sent(id), "ls -la /home/u/");
    sftp::feed(id, &answer("ls -la /home/u/", "total 0\r\n"));
    id
}

#[test]
fn a_session_connects_and_opens_the_way_home() {
    let id = connected("o/r");
    // A folder the listing did not show but the way home passes is added; folders come first.
    assert_eq!(sftp::kid_names(id, "/"), ["etc", "home", "notes.txt"]);
    assert_eq!(sftp::selected(id).as_deref(), Some("/home/u"));
    let home = sftp::node(id, Some("/home/u")).expect("home is in the tree");
    assert!(home.loaded && home.expanded && !home.loading && home.error.is_none());
    assert!(sftp::busy(id).is_none());
    assert_eq!(sftp::live_count(), 1);
    // Listing "/" again keeps the way home, and what was open under it.
    sftp::list(id, "/");
    sftp::feed(id, &answer("ls -la /", &format!("{DIR} etc\r\n")));
    assert_eq!(sftp::kid_names(id, "/"), ["etc", "home"]);
    assert!(sftp::node(id, Some("/home")).is_some_and(|n| n.expanded));
    sftp::shutdown();
    assert_eq!(sftp::count(), 0);
}

#[test]
fn commands_queue_and_report_their_outcome() {
    let id = connected("o/r");
    sftp::mkdir(id, "/home/u/new dir");
    assert_eq!(last_sent(id), "mkdir /home/u/new\\ dir");
    sftp::rename(id, "/home/u/a", "/home/u/b");
    assert_eq!(sftp::busy(id), Some(("Creating new dir\u{2026}".to_string(), 1)));
    sftp::feed(id, &answer("mkdir /home/u/new\\ dir", ""));
    assert_eq!(sftp::status(id), Some(("Created /home/u/new dir".to_string(), false)));
    assert_eq!(last_sent(id), "rename /home/u/a /home/u/b");
    sftp::feed(id, &answer("rename /home/u/a /home/u/b", "Couldn't rename file \"/home/u/a\": No such file or directory\r\n"));
    let (status, failed) = sftp::status(id).expect("a status");
    assert!(failed);
    assert_eq!(status, "Could not rename a: Couldn't rename file \"/home/u/a\": No such file or directory");
    // The folder the change was in is listed again.
    assert_eq!(last_sent(id), "ls -la /home/u/");
    // A name sftp's command line cannot carry is refused at once.
    sftp::download(id, "/home/u/bad\nname", "C:\\Users\\me\\x", false);
    assert_eq!(sftp::status(id), Some(("That name cannot be given to sftp.".to_string(), true)));
    sftp::shutdown();
}

#[test]
fn the_connection_closing_stops_what_runs() {
    let id = connected("o/r");
    // A download runs when the program ends.
    sftp::download(id, "/notes.txt", "C:\\Users\\me\\notes.txt", false);
    assert_eq!(last_sent(id), "get /notes.txt C:/Users/me/notes.txt");
    sftp::feed_eof(id);
    assert_eq!(sftp::state(id), SftpState::Closed);
    assert_eq!(sftp::status(id), Some(("Downloading notes.txt\u{2026} stopped: the connection closed.".to_string(), true)));
    assert_eq!(sftp::live_count(), 0);
    // The tree stays to look at; there is no connect log once it was connected.
    assert!(sftp::with_session(id, |s| s.root().is_some() && s.connect_log().is_none()).unwrap());
    sftp::shutdown();
}

#[test]
fn a_failed_connection_keeps_what_ssh_said() {
    let id = sftp::open_detached(&target("sftp:2", "o/r", ""));
    assert_eq!(sftp::label(id), "example.org");
    sftp::feed(id, "ssh: Could not resolve hostname example.org\r\nConnection closed");
    sftp::feed_eof(id);
    assert_eq!(sftp::state(id), SftpState::Closed);
    let log = sftp::with_session(id, |s| s.connect_log()).flatten();
    assert_eq!(log.as_deref(), Some("ssh: Could not resolve hostname example.org\nConnection closed"));
    assert!(sftp::status(id).is_none());
    sftp::shutdown();
}

#[test]
fn closing_the_active_session_shows_the_projects_next() {
    let a = sftp::open_detached(&target("sftp:1", "o/r", "a"));
    let other = sftp::open_detached(&target("sftp:2", "x/y", "other"));
    let b = sftp::open_detached(&target("sftp:3", "o/r", "b"));
    sftp::set_active(Some(a));
    assert_eq!(tab::session_count("o/r"), 2);
    sftp::close(a);
    assert_eq!(sftp::active(), Some(b));
    sftp::close(b);
    assert_eq!(sftp::active(), None);
    assert_eq!(sftp::count(), 1);
    assert_eq!(sftp::find("sftp:2"), Some(other));
    sftp::shutdown();
}

#[test]
fn the_child_environment_points_ssh_at_this_program() {
    let env = sftp::child_environment().expect("an environment block");
    assert!(env.ends_with(&[0, 0]));
    let text = String::from_utf16_lossy(&env);
    let entries: Vec<&str> = text.split('\0').filter(|e| !e.is_empty()).collect();
    assert_eq!(entries.iter().filter(|e| e.starts_with("SSH_ASKPASS=")).count(), 1);
    assert!(entries.contains(&"SSH_ASKPASS_REQUIRE=force"));
    assert!(entries.contains(&"BRIAREUS_ASKPASS=1"));
    assert!(entries.contains(&"LC_ALL=C.UTF-8"));
}

#[test]
fn askpass_is_off_without_its_flag() {
    // The test runner is not started by ssh.
    assert!(std::env::var_os("BRIAREUS_ASKPASS").is_none());
    assert_eq!(sftp::askpass_main(), None);
}

// MARK: - The tab

struct Host {
    sftp: ProjectSftp,
}

impl Screen for Host {
    fn layout(&mut self, cx: &Cx, doc: &mut Doc) {
        let w = doc.width;
        self.sftp.layout(cx, doc, w);
    }
    fn header(&mut self, cx: &Cx, info: &mut HeaderInfo) {
        self.sftp.header(cx, info);
    }
    fn action(&mut self, cx: &Cx, action: i32, arg: isize, pt: POINT) {
        self.sftp.action(cx, action, arg, pt);
    }
    fn destroy(&mut self, cx: &Cx) {
        self.sftp.destroy(cx);
    }
}

fn host(repo: &str) -> ScreenRef {
    let sftp = ProjectSftp::new(repo, |s| s.as_any_mut().downcast_mut::<Host>().map(|h| &mut h.sftp), BASE);
    ScreenRef::new(Some("sftp-host"), Host { sftp })
}

fn routes() -> Vec<Route> {
    vec![Route { method: "GET".into(), path: "/settings/ssh/servers".into(), access: "admin".into() }]
}

const SERVERS: &str = r#"{"servers":[
    {"id":7,"repo":"o/r","label":"Build box","username":"u","host":"example.org","port":2222},
    {"id":8,"repo":"x/y","label":"Elsewhere","username":"v","host":"example.net"}]}"#;

#[test]
fn the_tab_lists_the_projects_servers() {
    let mut f = ScreenFixture::new(routes());
    f.state().read_response = Some(SERVERS.into());
    let s = host("o/r");
    let _pane = f.mount(&s);
    let doc = testing::draw(&s);
    assert!(testing::find(&doc, "Loading servers\u{2026}").is_some());
    f.pump(1);
    assert_eq!(f.reads(), 1);
    let doc = testing::draw(&s);
    assert!(testing::find(&doc, "Build box").is_some());
    assert!(testing::find(&doc, "Elsewhere").is_none());
    assert!(testing::find(&doc, "No open sessions").is_some());
    // The tab's actions are its own, and nothing else is.
    let took = s.with_as(|h: &mut Host, cx| (h.sftp.action(cx, BASE + PROJECT_SFTP_ACTIONS, 0, POINT::default()), h.sftp.action(cx, BASE + 4, 0, POINT::default()))).unwrap();
    assert_eq!(took, (false, true));
}

#[test]
fn the_tab_needs_an_admin_token() {
    let mut f = ScreenFixture::new(Vec::new());
    let s = host("o/r");
    let _pane = f.mount(&s);
    let doc = testing::draw(&s);
    assert!(doc.items.iter().any(|i| i.text.as_deref().is_some_and(|t| t.starts_with("The SSH servers are read from Settings"))));
    assert_eq!(f.reads(), 0);
}

#[test]
fn the_tab_shows_the_session_and_its_tree() {
    let mut f = ScreenFixture::new(routes());
    f.state().read_response = Some(SERVERS.into());
    let s = host("o/r");
    let _pane = f.mount(&s);
    testing::draw(&s);
    f.pump(1);
    let id = sftp::open_detached(&target("sftp:7", "o/r", "Build box"));
    let doc = testing::draw(&s);
    assert!(testing::find(&doc, "Connecting to u@example.org:22\u{2026}").is_some());
    sftp::feed(id, &answer("pwd", "Remote working directory: /home/u\r\n"));
    sftp::feed(id, &answer("ls -la /", &format!("{DIR} etc\r\n{FILE} notes.txt\r\n")));
    sftp::feed(id, &answer("ls -la /home/", &format!("{DIR} u\r\n")));
    sftp::feed(id, &answer("ls -la /home/u/", ""));
    let doc = testing::draw(&s);
    for name in ["/", "etc", "home", "u", "notes.txt", "Empty folder"] {
        assert!(testing::find(&doc, name).is_some(), "{name} is laid out");
    }
    let mut info = HeaderInfo::default();
    s.with(|s, cx| s.header(cx, &mut info));
    assert_eq!(info.subtitle, "SFTP u@example.org:22 \u{00B7} connected \u{00B7} /home/u");
    assert_eq!(info.status, "idle");
    assert!(info.buttons.iter().all(|b| b.enabled));
    // A click on a folder's row selects and opens it, listing it.
    testing::select(&s, "etc");
    assert_eq!(sftp::selected(id).as_deref(), Some("/etc"));
    assert_eq!(last_sent(id), "ls -la /etc/");
    // Closing its tab, with nothing running, asks nothing.
    sftp::feed(id, &answer("ls -la /etc/", ""));
    testing::action(&s, BASE + 2, 0);
    assert_eq!(tab::session_count("o/r"), 0);
    assert!(testing::find(&testing::draw(&s), "No open sessions").is_some());
    sftp::shutdown();
}
