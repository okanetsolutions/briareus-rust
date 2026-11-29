//! The SFTP sessions tab's sessions (port of app/sftp_session.c): this PC's OpenSSH sftp client run without a console,
//! fed one command at a time through a pipe, its answers read back into a tree of the server's folders. New host keys
//! are saved automatically; password prompts, and a jump host's unknown key, come up as dialogs of the app's own (ssh
//! asks Briareus.exe, as its SSH_ASKPASS). Sessions outlive the screens that show them, as the SSH sessions do, until
//! they are closed or the app quits.
//!
//! sftp.exe runs with its standard input and output on pipes (no console, so ssh asks for passwords through
//! SSH_ASKPASS, which is this program; a new server's key is saved), a reader thread per session hands what it prints
//! to the UI thread through a message-only window, and a queue of commands is written one at a time. After each
//! command the session writes `version`, whose echo and answer mark where the command's own output ended: sftp echoes
//! every command it reads from a pipe as "sftp> <command>", and its errors arrive on the same pipe, in order. Each
//! session runs in a job object, so closing it (or the app) ends sftp and the ssh it started.
//!
//! The registry is the UI thread's own. A session is named by its [`SessionId`]; every function given a closed or
//! unknown id does nothing (or answers as for no session). Listeners run after the registry is released, so they may
//! read it again.

use crate::terminal::{TermTarget, find_program, target_problem};
use briareus_core::sftp::{
    openssh_sftp_args, sftp_basename, sftp_join, sftp_parent, sftp_parse_entry, sftp_path_within, sftp_quote,
};
use briareus_core::strutil::{trim, utf8_to_wide, wide_to_utf8};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use windows::Win32::Foundation::{
    CloseHandle, HANDLE, HANDLE_FLAG_INHERIT, HANDLE_FLAGS, HWND, LPARAM, LRESULT, TRUE, WPARAM,
};
use windows::Win32::Security::SECURITY_ATTRIBUTES;
use windows::Win32::Storage::FileSystem::{ReadFile, WriteFile};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Console::{GetStdHandle, STD_OUTPUT_HANDLE};
use windows::Win32::System::Environment::{FreeEnvironmentStringsW, GetEnvironmentStringsW};
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectExtendedLimitInformation, SetInformationJobObject,
};
use windows::Win32::System::LibraryLoader::{GetModuleFileNameW, GetModuleHandleW};
use windows::Win32::System::Pipes::CreatePipe;
use windows::Win32::System::Threading::{
    CREATE_NO_WINDOW, CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, CreateProcessW, DeleteProcThreadAttributeList,
    EXTENDED_STARTUPINFO_PRESENT, InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST,
    PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROCESS_INFORMATION, ResumeThread, STARTF_USESTDHANDLES, STARTUPINFOEXW,
    TerminateProcess, UpdateProcThreadAttribute,
};
use windows::Win32::UI::Shell::{FOLDERID_Profile, KF_FLAG_DEFAULT, SHGetKnownFolderPath};
use windows::Win32::UI::WindowsAndMessaging::{
    ASFW_ANY, AllowSetForegroundWindow, CreateWindowExW, DefWindowProcW, HWND_MESSAGE, IDYES, MB_DEFBUTTON2,
    MB_ICONINFORMATION, MB_ICONQUESTION, MB_OK, MB_SETFOREGROUND, MB_TOPMOST, MB_YESNO, MessageBoxW, PostMessageW,
    RegisterClassExW, WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WNDCLASSEXW,
};
use windows::core::{PCWSTR, PWSTR, w};

const READ_CHUNK: usize = 16384;
const LOG_LINES: usize = 12;
const WM_SFTP_DATA: u32 = WM_APP + 51;
const WM_SFTP_EOF: u32 = WM_APP + 52;

/// A session's identity in the registry (C `SftpSession *`).
pub type SessionId = i32;

/// A listener's registration, for [`remove_listener`].
pub type ListenerId = usize;

/// A file or folder on the server. Folders hold their entries once listed, folders first, then by name.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SftpNode {
    pub name: String,
    pub path: String,
    pub dir: bool,
    pub link: bool,
    pub size: i64,
    pub when: Option<String>,
    pub expanded: bool,
    pub loaded: bool,
    pub loading: bool,
    /// Why listing it failed.
    pub error: Option<String>,
    pub kids: Vec<SftpNode>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SftpState {
    #[default]
    Connecting,
    Ready,
    Closed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CmdKind {
    Pwd,
    List,
    Get,
    Put,
    Mkdir,
    Rename,
    Rm,
    Rmdir,
}

struct Cmd {
    kind: CmdKind,
    /// What is written to sftp, without the newline.
    line: String,
    /// The remote path it is about (and a rename's new one, an upload's folder).
    path: Option<String>,
    path2: Option<String>,
    /// A transfer's local path.
    local: Option<String>,
    /// What the header says while it runs, for transfers and changes.
    what: Option<String>,
}

/// One session (C `struct SftpSession`). Read it inside [`with_session`].
#[derive(Default)]
pub struct SftpSession {
    id: SessionId,
    spawn: i32,
    key: String,
    group: String,
    label: String,
    user: String,
    host: String,
    target: String,
    port: i32,
    process: Option<HANDLE>,
    job: Option<HANDLE>,
    in_write: Option<HANDLE>,
    state: SftpState,
    /// A line still arriving.
    partial: Vec<u8>,
    log: VecDeque<String>,
    /// The command running, and those waiting behind it.
    cmd: Option<Cmd>,
    queue: VecDeque<Cmd>,
    /// 0: its echo is awaited, 1: its output, 2: the marker's answer.
    phase: i32,
    /// The running command's output lines.
    out: String,
    home: Option<String>,
    selected: Option<String>,
    reveal: Option<String>,
    root: Option<SftpNode>,
    status: Option<String>,
    status_failed: bool,
    last_download: Option<String>,
    /// What was written to sftp, for the tests.
    #[cfg(test)]
    pub(crate) sent: Vec<String>,
}

type Listener = Rc<dyn Fn()>;

struct Registry {
    sessions: Vec<SftpSession>,
    active: Option<SessionId>,
    next_id: SessionId,
    next_spawn: i32,
    listeners: Vec<(ListenerId, Listener)>,
    next_listener: ListenerId,
}

impl Default for Registry {
    fn default() -> Self {
        Registry { sessions: Vec::new(), active: None, next_id: 1, next_spawn: 1, listeners: Vec::new(), next_listener: 1 }
    }
}

thread_local! {
    static REG: RefCell<Registry> = RefCell::new(Registry::default());
}

/// The message-only window the readers post to (an HWND, shared with their threads).
static EVENTS: AtomicUsize = AtomicUsize::new(0);

fn with_reg<R>(f: impl FnOnce(&mut Registry) -> R) -> R {
    REG.with(|r| f(&mut r.borrow_mut()))
}

fn with_id<R>(id: SessionId, f: impl FnOnce(&mut SftpSession) -> R) -> Option<R> {
    with_reg(|r| r.sessions.iter_mut().find(|s| s.id == id).map(f))
}

/// Runs every listener, outside the registry.
fn notify() {
    let listeners: Vec<Listener> = with_reg(|r| r.listeners.iter().map(|(_, f)| f.clone()).collect());
    for f in listeners {
        f();
    }
}

/// Called on the UI thread whenever a session opens, closes, connects, finishes a command or the active one changes
/// (C `sftp_add_listener`).
pub fn add_listener(f: impl Fn() + 'static) -> ListenerId {
    with_reg(|r| {
        let id = r.next_listener;
        r.next_listener += 1;
        r.listeners.push((id, Rc::new(f)));
        id
    })
}

pub fn remove_listener(id: ListenerId) {
    // A tab dropped as its thread ends finds the registry gone already.
    let _ = REG.try_with(|r| r.borrow_mut().listeners.retain(|(l, _)| *l != id));
}

// MARK: - The tree

fn node_new(name: &str, path: &str, dir: bool) -> SftpNode {
    SftpNode { name: name.to_string(), path: path.to_string(), dir, ..Default::default() }
}

fn find_in<'a>(n: &'a SftpNode, path: &str) -> Option<&'a SftpNode> {
    if n.path == path {
        return Some(n);
    }
    if !sftp_path_within(path, &n.path) {
        return None;
    }
    n.kids.iter().find_map(|k| find_in(k, path))
}

fn find_in_mut<'a>(n: &'a mut SftpNode, path: &str) -> Option<&'a mut SftpNode> {
    if n.path == path {
        return Some(n);
    }
    if !sftp_path_within(path, &n.path) {
        return None;
    }
    n.kids.iter_mut().find_map(|k| find_in_mut(k, path))
}

/// `_stricmp`: ASCII letters compared as lower case.
fn stricmp(a: &str, b: &str) -> std::cmp::Ordering {
    a.bytes().map(|c| c.to_ascii_lowercase()).cmp(b.bytes().map(|c| c.to_ascii_lowercase()))
}

/// Folders (and links, which may be folders) first, then by name, case aside.
fn node_cmp(x: &SftpNode, y: &SftpNode) -> std::cmp::Ordering {
    let (fx, fy) = (x.dir || x.link, y.dir || y.link);
    if fx != fy {
        return if fx { std::cmp::Ordering::Less } else { std::cmp::Ordering::Greater };
    }
    stricmp(&x.name, &y.name).then_with(|| x.name.cmp(&y.name))
}

impl SftpSession {
    fn node_mut(&mut self, path: Option<&str>) -> Option<&mut SftpNode> {
        let path = path?;
        self.root.as_mut().and_then(|r| find_in_mut(r, path))
    }
    /// "/" and everything listed under it; `None` until connected (C `sftp_root`).
    pub fn root(&self) -> Option<&SftpNode> {
        self.root.as_ref()
    }
    /// C `sftp_node`.
    pub fn node(&self, path: Option<&str>) -> Option<&SftpNode> {
        let path = path?;
        self.root.as_ref().and_then(|r| find_in(r, path))
    }
    pub fn id(&self) -> SessionId {
        self.id
    }
    pub fn group(&self) -> &str {
        &self.group
    }
    pub fn key(&self) -> &str {
        &self.key
    }
    pub fn label(&self) -> &str {
        &self.label
    }
    /// user@host:port
    pub fn target(&self) -> &str {
        &self.target
    }
    pub fn state(&self) -> SftpState {
        self.state
    }
    /// The folder the server started in, once connected.
    pub fn home(&self) -> Option<&str> {
        self.home.as_deref()
    }
    pub fn selected(&self) -> Option<&str> {
        self.selected.as_deref()
    }
    /// What the client printed while connecting, when it closed before it was ready (the reason it failed)
    /// (C `sftp_connect_log`).
    pub fn connect_log(&self) -> Option<String> {
        if self.state != SftpState::Closed || self.root.is_some() {
            return None;
        }
        let mut buf = String::new();
        for line in &self.log {
            let add = if buf.is_empty() { 0 } else { 1 } + line.len();
            if buf.len() + add >= 2048 {
                break;
            }
            if !buf.is_empty() {
                buf.push('\n');
            }
            buf.push_str(line);
        }
        (!buf.is_empty()).then_some(buf)
    }
    /// What runs now (an upload, a download, a change), and how many wait behind it (C `sftp_busy`).
    pub fn busy(&self) -> Option<(&str, usize)> {
        let n = self.queue.iter().filter(|c| c.what.is_some()).count();
        if let Some(what) = self.cmd.as_ref().and_then(|c| c.what.as_deref()) {
            return Some((what, n));
        }
        self.queue.iter().find_map(|c| c.what.as_deref()).map(|what| (what, n - 1))
    }
    /// The last transfer's or change's outcome, and whether it failed (C `sftp_status`).
    pub fn status(&self) -> Option<(&str, bool)> {
        self.status.as_deref().map(|s| (s, self.status_failed))
    }
    /// The local path of the last finished download, for "Show in folder" (C `sftp_last_download`).
    pub fn last_download(&self) -> Option<&str> {
        self.last_download.as_deref()
    }
}

// MARK: - Commands

fn close_handle(h: &mut Option<HANDLE>) {
    if let Some(h) = h.take() {
        // SAFETY: a handle this module opened and owns, closed once.
        unsafe {
            let _ = CloseHandle(h);
        }
    }
}

fn write_line(s: &mut SftpSession, line: &str) {
    #[cfg(test)]
    s.sent.push(line.to_string());
    let Some(pipe) = s.in_write else { return };
    let text = format!("{line}\nversion\n");
    let mut wrote = 0u32;
    // SAFETY: the pipe is open, and the buffer lives for the call.
    let ok = unsafe { WriteFile(pipe, Some(text.as_bytes()), Some(&mut wrote), None) }.is_ok();
    if !ok {
        close_handle(&mut s.in_write);
    }
}

/// Starts the next command when none runs.
fn pump(s: &mut SftpSession) {
    if s.cmd.is_some() || s.queue.is_empty() || s.state == SftpState::Closed {
        return;
    }
    let cmd = s.queue.pop_front().expect("the queue is not empty");
    s.phase = 0;
    s.out.clear();
    let line = cmd.line.clone();
    s.cmd = Some(cmd);
    write_line(s, &line);
}

fn enqueue(
    s: &mut SftpSession,
    kind: CmdKind,
    line: Option<String>,
    path: Option<&str>,
    path2: Option<&str>,
    local: Option<&str>,
    what: Option<String>,
) -> bool {
    let Some(line) = line else { return false };
    s.queue.push_back(Cmd {
        kind,
        line,
        path: path.map(str::to_string),
        path2: path2.map(str::to_string),
        local: local.map(str::to_string),
        what,
    });
    pump(s);
    true
}

/// `<verb> <quoted> [<quoted>]`, or `None` when a path cannot be written on sftp's command line.
fn command(verb: &str, a: &str, b: Option<&str>) -> Option<String> {
    let qa = sftp_quote(a)?;
    match b {
        Some(b) => Some(format!("{verb} {qa} {}", sftp_quote(b)?)),
        None => Some(format!("{verb} {qa}")),
    }
}

/// A local path as sftp reads it: forward slashes (both Git's MSYS sftp and Windows' own take "C:/...").
fn local_arg(local: &str) -> String {
    local.replace('\\', "/")
}

fn relist(s: &mut SftpSession, path: Option<&str>) {
    let Some(path) = path else { return };
    let again = s.node(Some(path)).is_some_and(|n| (n.loaded || n.expanded) && !n.loading);
    if again {
        list_in(s, path);
    }
}

fn list_in(s: &mut SftpSession, path: &str) {
    let closed = s.state == SftpState::Closed;
    let Some(n) = s.node_mut(Some(path)) else { return };
    if n.loading || closed {
        return;
    }
    // The trailing slash lists a link's target folder, and fails for a link to a file.
    let dir = if path == "/" { "/".to_string() } else { format!("{path}/") };
    let Some(line) = command("ls -la", &dir, None) else {
        n.error = Some("This name cannot be given to sftp.".into());
        n.loaded = true;
        return;
    };
    n.loading = true;
    enqueue(s, CmdKind::List, Some(line), Some(path), None, None, None);
}

fn toggle_in(s: &mut SftpSession, path: &str) {
    let Some(n) = s.node_mut(Some(path)) else { return };
    if !(n.dir || n.link) {
        return;
    }
    n.expanded = !n.expanded;
    if n.expanded && !n.loaded {
        list_in(s, path);
    }
}

/// The entry of `n` on the way down to `path`, by index. When the listing does not show it (a folder that can be
/// entered but not listed, as Linux's /home can be, or a mount point such as Git's /c) it is added, so the tree still
/// reaches it.
fn step_toward(n: &mut SftpNode, path: &str) -> Option<usize> {
    if let Some(i) = n.kids.iter().position(|k| sftp_path_within(path, &k.path)) {
        return Some(i);
    }
    let rest = path.get(n.path.len()..).unwrap_or("").trim_start_matches('/');
    if rest.is_empty() {
        return None;
    }
    let name = rest.split('/').next().unwrap_or(rest).to_string();
    let full = sftp_join(&n.path, &name);
    n.kids.push(node_new(&name, &full, true));
    n.kids.sort_by(node_cmp);
    n.kids.iter().position(|k| k.path == full)
}

/// Opens the folders down to `s.reveal` as far as they are listed, listing the next one; done once it is reached.
fn reveal_more(s: &mut SftpSession) {
    let Some(reveal) = s.reveal.clone() else { return };
    let mut to_list = None;
    let mut reached = false;
    if let Some(mut n) = s.root.as_mut() {
        loop {
            n.expanded = true;
            if !n.loaded {
                to_list = Some(n.path.clone());
                break;
            }
            if n.path == reveal {
                reached = true;
                break;
            }
            match step_toward(n, &reveal) {
                Some(i) => n = &mut n.kids[i],
                None => break,
            }
        }
    }
    if reached {
        s.reveal = None;
    }
    if let Some(path) = to_list {
        list_in(s, &path);
    }
}

fn reveal_in(s: &mut SftpSession, path: &str) {
    s.selected = Some(path.to_string());
    s.reveal = Some(path.to_string());
    reveal_more(s);
}

fn set_status(s: &mut SftpSession, text: Option<String>, failed: bool) {
    s.status = text;
    s.status_failed = failed;
}

/// Runs `f` on the session and tells the listeners.
fn change(id: SessionId, f: impl FnOnce(&mut SftpSession)) {
    if with_id(id, f).is_some() {
        notify();
    }
}

/// Lists a folder again (C `sftp_list`).
pub fn list(id: SessionId, path: &str) {
    with_id(id, |s| list_in(s, path));
}

/// Opens a folder (listing it the first time) or closes it (C `sftp_toggle`).
pub fn toggle(id: SessionId, path: &str) {
    let toggled = with_id(id, |s| {
        let found = s.node(Some(path)).is_some_and(|n| n.dir || n.link);
        toggle_in(s, path);
        found
    });
    if toggled == Some(true) {
        notify();
    }
}

/// Opens every folder from "/" down to `path` and selects it (C `sftp_reveal`).
pub fn reveal(id: SessionId, path: &str) {
    change(id, |s| reveal_in(s, path));
}

pub fn select(id: SessionId, path: Option<&str>) {
    change(id, |s| s.selected = path.map(str::to_string));
}

/// Queues a download of a file or a folder (recursively) to a local path (C `sftp_download`).
pub fn download(id: SessionId, remote: &str, local: &str, folder: bool) {
    change(id, |s| {
        let line = command(if folder { "get -r" } else { "get" }, remote, Some(&local_arg(local)));
        let what = format!("Downloading {}\u{2026}", sftp_basename(remote));
        if !enqueue(s, CmdKind::Get, line, Some(remote), None, Some(local), Some(what)) {
            set_status(s, Some("That name cannot be given to sftp.".into()), true);
        }
    });
}

/// Queues an upload of a local file or folder (recursively) into a remote folder, under its own name
/// (C `sftp_upload`).
pub fn upload(id: SessionId, local: &str, remote_dir: &str, folder: bool) {
    change(id, |s| {
        let l = local_arg(local);
        let base = l.rfind('/').map_or(l.as_str(), |i| &l[i + 1..]);
        let target = sftp_join(remote_dir, base);
        let line = command(if folder { "put -r" } else { "put" }, &l, Some(&target));
        let what = format!("Uploading {base}\u{2026}");
        if !enqueue(s, CmdKind::Put, line, Some(&target), Some(remote_dir), Some(local), Some(what)) {
            set_status(s, Some("That name cannot be given to sftp.".into()), true);
        }
    });
}

pub fn mkdir(id: SessionId, path: &str) {
    change(id, |s| {
        let what = format!("Creating {}\u{2026}", sftp_basename(path));
        enqueue(s, CmdKind::Mkdir, command("mkdir", path, None), Some(path), None, None, Some(what));
    });
}

pub fn rename(id: SessionId, from: &str, to: &str) {
    change(id, |s| {
        let what = format!("Renaming {}\u{2026}", sftp_basename(from));
        enqueue(s, CmdKind::Rename, command("rename", from, Some(to)), Some(from), Some(to), None, Some(what));
    });
}

/// Deletes a file, or an empty folder (C `sftp_remove`).
pub fn remove(id: SessionId, path: &str, folder: bool) {
    change(id, |s| {
        let what = format!("Deleting {}\u{2026}", sftp_basename(path));
        let (kind, verb) = if folder { (CmdKind::Rmdir, "rmdir") } else { (CmdKind::Rm, "rm") };
        enqueue(s, kind, command(verb, path, None), Some(path), None, None, Some(what));
    });
}

// MARK: - Answers

/// The lines sftp prints about a transfer or a change going well; anything else it printed is a complaint.
fn chatter(line: &str) -> bool {
    const OK: [&str; 6] = ["Fetching ", "Retrieving ", "Uploading ", "Entering ", "Removing ", "Renaming "];
    line.is_empty() || OK.iter().any(|p| line.starts_with(p))
}

/// The complaints in a command's output, one per line; `None` when there were none.
fn complaints(out: &str) -> Option<String> {
    let e: Vec<&str> = out.split('\n').filter(|l| !chatter(l)).collect();
    (!e.is_empty()).then(|| e.join("\n"))
}

fn list_done(s: &mut SftpSession, c: &Cmd, out: &str) {
    let home = s.home.clone();
    let Some(n) = s.node_mut(c.path.as_deref()) else { return };
    n.loading = false;
    n.loaded = true;
    let mut old: Vec<Option<SftpNode>> = std::mem::take(&mut n.kids).into_iter().map(Some).collect();
    let mut kids = Vec::new();
    let mut errors: Vec<&str> = Vec::new();
    for line in out.split('\n') {
        if let Some(e) = sftp_parse_entry(line) {
            // A folder listed again keeps what was open under it.
            let kept = old.iter_mut().find(|k| k.as_ref().is_some_and(|k| k.name == e.name && k.dir == e.dir)).and_then(Option::take);
            let mut k = kept.unwrap_or_else(|| node_new(&e.name, &sftp_join(&n.path, &e.name), e.dir));
            k.link = e.link;
            k.size = e.size;
            k.when = Some(e.when);
            kids.push(k);
        } else if !line.is_empty() && !line.starts_with("total ") {
            errors.push(line);
        }
    }
    // An entry the listing does not show but the way home passes (see step_toward) stays.
    for k in old.into_iter().flatten() {
        if home.as_deref().is_some_and(|h| sftp_path_within(h, &k.path)) {
            kids.push(k);
        }
    }
    kids.sort_by(node_cmp);
    let none = kids.is_empty();
    n.kids = kids;
    if none && !errors.is_empty() && n.link {
        // A link to a file: it has nothing to open.
        n.expanded = false;
        n.error = None;
    } else {
        n.error = (none && !errors.is_empty()).then(|| errors.join("\n"));
    }
    let path = n.path.clone();
    // Opening the way down to a folder asked for.
    if s.reveal.as_deref().is_some_and(|r| sftp_path_within(r, &path)) {
        reveal_more(s);
    }
}

fn finish(s: &mut SftpSession) {
    let Some(c) = s.cmd.take() else { return };
    let out = std::mem::take(&mut s.out);
    let path = c.path.as_deref().unwrap_or("");
    match c.kind {
        CmdKind::Pwd => {
            const MARK: &str = "Remote working directory: ";
            let home = out.find(MARK).map(|at| {
                let rest = &out[at + MARK.len()..];
                rest.split('\n').next().unwrap_or(rest).to_string()
            });
            let home = home.filter(|h| h.starts_with('/')).unwrap_or_else(|| "/".to_string());
            s.home = Some(home.clone());
            s.root = Some(node_new("/", "/", true));
            reveal_in(s, &home);
        }
        CmdKind::List => list_done(s, &c, &out),
        CmdKind::Get => match complaints(&out) {
            Some(why) => set_status(s, Some(format!("Could not download {}: {why}", sftp_basename(path))), true),
            None => {
                let local = c.local.clone().unwrap_or_default();
                set_status(s, Some(format!("Downloaded {} to {local}", sftp_basename(path))), false);
                s.last_download = Some(local);
            }
        },
        CmdKind::Put => {
            match complaints(&out) {
                Some(why) => set_status(s, Some(format!("Could not upload {}: {why}", sftp_basename(path))), true),
                None => {
                    let into = c.path2.as_deref().unwrap_or("");
                    set_status(s, Some(format!("Uploaded {} to {into}", sftp_basename(path))), false);
                }
            }
            relist(s, c.path2.as_deref());
        }
        CmdKind::Mkdir | CmdKind::Rename | CmdKind::Rm | CmdKind::Rmdir => {
            let why = complaints(&out);
            let (verb, done) = match c.kind {
                CmdKind::Mkdir => ("create", "Created"),
                CmdKind::Rename => ("rename", "Renamed"),
                _ => ("delete", "Deleted"),
            };
            let to = c.path2.as_deref().unwrap_or("");
            if let Some(why) = &why {
                set_status(s, Some(format!("Could not {verb} {}: {why}", sftp_basename(path))), true);
            } else if c.kind == CmdKind::Rename {
                set_status(s, Some(format!("Renamed {} to {}", sftp_basename(path), sftp_basename(to))), false);
            } else {
                set_status(s, Some(format!("{done} {path}")), false);
            }
            if why.is_none() && c.kind != CmdKind::Mkdir && s.selected.as_deref().is_some_and(|sel| sftp_path_within(sel, path)) {
                s.selected = if c.kind == CmdKind::Rename { Some(to.to_string()) } else { sftp_parent(path) };
            }
            let parent = sftp_parent(path);
            relist(s, parent.as_deref());
            if c.kind == CmdKind::Rename {
                let into = sftp_parent(to);
                if into != parent {
                    relist(s, into.as_deref());
                }
            }
        }
    }
    pump(s);
}

fn log_line(s: &mut SftpSession, line: &str) {
    if line.is_empty() {
        return;
    }
    if s.log.len() == LOG_LINES {
        s.log.pop_front();
    }
    s.log.push_back(line.to_string());
}

/// One line sftp printed; true when the listeners should hear of it.
fn on_line(s: &mut SftpSession, line: &str) -> bool {
    if let Some(echo) = line.strip_prefix("sftp> ") {
        if s.cmd.is_some() && s.phase == 0 {
            s.phase = 1;
            if s.state == SftpState::Connecting {
                s.state = SftpState::Ready;
                return true;
            }
            return false;
        }
        if s.cmd.is_some() && s.phase == 1 && echo == "version" {
            s.phase = 2;
            return false;
        }
    }
    if s.cmd.is_some() && s.phase == 2 && line.starts_with("SFTP protocol version") {
        finish(s);
        return true;
    }
    if s.cmd.is_some() && s.phase == 1 {
        if !s.out.is_empty() {
            s.out.push('\n');
        }
        s.out.push_str(line);
        return false;
    }
    log_line(s, line);
    false
}

fn take_line(s: &mut SftpSession) -> String {
    let mut bytes = std::mem::take(&mut s.partial);
    if bytes.last() == Some(&b'\r') {
        bytes.pop();
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

fn on_data(s: &mut SftpSession, data: &[u8]) -> bool {
    let mut changed = false;
    for &b in data {
        if b == b'\n' {
            let line = take_line(s);
            changed |= on_line(s, &line);
        } else {
            s.partial.push(b);
        }
    }
    changed
}

fn stop_loading(n: &mut SftpNode) {
    n.loading = false;
    n.kids.iter_mut().for_each(stop_loading);
}

/// The program ended: what it was doing is dropped, the tree stays to look at until a reconnect.
fn ended(s: &mut SftpSession) {
    if !s.partial.is_empty() {
        let rest = String::from_utf8_lossy(&std::mem::take(&mut s.partial)).into_owned();
        on_line(s, &rest);
    }
    let was_ready = s.state == SftpState::Ready;
    s.state = SftpState::Closed;
    close_handle(&mut s.in_write);
    close_handle(&mut s.job);
    close_handle(&mut s.process);
    if let Some(what) = s.cmd.as_ref().and_then(|c| c.what.clone()) {
        set_status(s, Some(format!("{what} stopped: the connection closed.")), true);
    } else if was_ready {
        set_status(s, Some("The connection closed.".into()), true);
    }
    s.cmd = None;
    s.queue.clear();
    // Folders waiting for a listing stop spinning.
    if let Some(root) = s.root.as_mut() {
        stop_loading(root);
    }
}

// MARK: - The program

/// What a reader thread hands the UI thread.
struct Chunk {
    session: SessionId,
    spawn: i32,
    data: Vec<u8>,
}

unsafe extern "system" fn events_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_SFTP_DATA => {
            // SAFETY: the reader posted a Box<Chunk> it gave up, and this is its only owner.
            let c = unsafe { Box::from_raw(lp.0 as *mut Chunk) };
            let changed = with_reg(|r| {
                r.sessions.iter_mut().find(|s| s.id == c.session && s.spawn == c.spawn).is_some_and(|s| on_data(s, &c.data))
            });
            if changed {
                notify();
            }
            LRESULT(0)
        }
        WM_SFTP_EOF => {
            let (id, spawn) = (wp.0 as SessionId, lp.0 as i32);
            let changed = with_reg(|r| {
                let s = r.sessions.iter_mut().find(|s| s.id == id && s.spawn == spawn && s.state != SftpState::Closed);
                s.map(ended).is_some()
            });
            if changed {
                notify();
            }
            LRESULT(0)
        }
        // SAFETY: the default handling of a message this window does not take.
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

fn ensure_events() -> Option<HWND> {
    let have = EVENTS.load(Ordering::Relaxed);
    if have != 0 {
        return Some(HWND(have as *mut _));
    }
    // SAFETY: registering a class and creating a message-only window of this module.
    let hwnd = unsafe {
        let instance = GetModuleHandleW(None).ok()?;
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(events_proc),
            hInstance: instance.into(),
            lpszClassName: w!("BriareusSftpEvents"),
            ..Default::default()
        };
        RegisterClassExW(&wc);
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("BriareusSftpEvents"),
            w!(""),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            Some(instance.into()),
            None,
        )
        .ok()?
    };
    EVENTS.store(hwnd.0 as usize, Ordering::Relaxed);
    Some(hwnd)
}

fn reader_main(session: SessionId, spawn: i32, out_read: usize) {
    let pipe = HANDLE(out_read as *mut _);
    let events = HWND(EVENTS.load(Ordering::Relaxed) as *mut _);
    let mut buf = vec![0u8; READ_CHUNK];
    loop {
        let mut got = 0u32;
        // SAFETY: the pipe's read end is this thread's own, and the buffer lives for the call.
        let ok = unsafe { ReadFile(pipe, Some(&mut buf), Some(&mut got), None) }.is_ok();
        if !ok || got == 0 {
            break;
        }
        let chunk = Box::into_raw(Box::new(Chunk { session, spawn, data: buf[..got as usize].to_vec() }));
        // SAFETY: posting to the events window; on failure the chunk comes back to be freed here.
        if unsafe { PostMessageW(Some(events), WM_SFTP_DATA, WPARAM(0), LPARAM(chunk as isize)) }.is_err() {
            // SAFETY: the message was not posted, so this thread still owns the chunk.
            drop(unsafe { Box::from_raw(chunk) });
        }
    }
    // SAFETY: plain posting and closing of this thread's own handle.
    unsafe {
        let _ = PostMessageW(Some(events), WM_SFTP_EOF, WPARAM(session as usize), LPARAM(spawn as isize));
        let _ = CloseHandle(pipe);
    }
}

/// This process's environment with ssh pointed at Briareus.exe for its prompts, and sftp's output in UTF-8, as a
/// CreateProcessW environment block (UTF-16, double-NUL-terminated) (C `sftp_child_environment`); `None` to inherit
/// the parent's.
pub fn child_environment() -> Option<Vec<u16>> {
    const DROP: [&str; 4] = ["SSH_ASKPASS=", "SSH_ASKPASS_REQUIRE=", "BRIAREUS_ASKPASS=", "LC_ALL="];
    let mut exe = [0u16; 260];
    // SAFETY: the buffer is valid for its length.
    let n = unsafe { GetModuleFileNameW(None, &mut exe) } as usize;
    let exe = String::from_utf16_lossy(&exe[..n]);
    let mut out: Vec<u16> = Vec::new();
    // SAFETY: the block is read up to its double NUL and freed once.
    unsafe {
        let env = GetEnvironmentStringsW();
        if !env.is_null() {
            let mut p = env.0;
            loop {
                let mut len = 0usize;
                while *p.add(len) != 0 {
                    len += 1;
                }
                if len == 0 {
                    break;
                }
                let entry = std::slice::from_raw_parts(p, len);
                let text = String::from_utf16_lossy(entry);
                let skip = DROP.iter().any(|d| text.len() >= d.len() && text.is_char_boundary(d.len()) && text[..d.len()].eq_ignore_ascii_case(d));
                if !skip {
                    out.extend_from_slice(entry);
                    out.push(0);
                }
                p = p.add(len + 1);
            }
            let _ = FreeEnvironmentStringsW(PCWSTR(env.0));
        }
    }
    for extra in [format!("SSH_ASKPASS={exe}"), "SSH_ASKPASS_REQUIRE=force".into(), "BRIAREUS_ASKPASS=1".into(), "LC_ALL=C.UTF-8".into()] {
        out.extend(extra.encode_utf16());
        out.push(0);
    }
    out.push(0);
    Some(out)
}

fn profile_folder() -> Option<Vec<u16>> {
    // SAFETY: the returned string is copied, then freed with CoTaskMemFree.
    unsafe {
        let p = SHGetKnownFolderPath(&FOLDERID_Profile, KF_FLAG_DEFAULT, None).ok()?;
        let dir = utf8_to_wide(&wide_to_utf8(p.as_wide()));
        CoTaskMemFree(Some(p.0 as *const _));
        Some(dir)
    }
}

/// Starts sftp.exe for the session; the error to show when it cannot.
fn spawn(s: &mut SftpSession, spawn_id: i32) -> Result<(), String> {
    // Tests never reach a server: this machine may hold a real saved connection.
    if cfg!(test) {
        return Err("Tests do not start sftp.exe.".into());
    }
    if ensure_events().is_none() {
        return Err("Could not create the SFTP session's message window.".into());
    }
    let Some(client) = find_program("sftp.exe") else {
        return Err("sftp.exe was not found. Install Git for Windows, or the OpenSSH Client under Settings \u{2192} System \u{2192} Optional features.".into());
    };
    let target = TermTarget {
        key: s.key.clone(),
        group: s.group.clone(),
        label: s.label.clone(),
        user: s.user.clone(),
        host: s.host.clone(),
        port: s.port,
    };
    if let Some(problem) = target_problem(&target) {
        return Err(problem);
    }
    let sa = SECURITY_ATTRIBUTES { nLength: size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: std::ptr::null_mut(), bInheritHandle: TRUE };
    let (mut in_read, mut in_write, mut out_read, mut out_write) = (HANDLE::default(), HANDLE::default(), HANDLE::default(), HANDLE::default());
    // SAFETY: out pointers to locals; the handles are closed on every path below.
    unsafe {
        if CreatePipe(&mut in_read, &mut in_write, Some(&sa), 65536).is_err() {
            return Err("Could not create the pipes for sftp.".into());
        }
        if CreatePipe(&mut out_read, &mut out_write, Some(&sa), 65536).is_err() {
            let _ = CloseHandle(in_read);
            let _ = CloseHandle(in_write);
            return Err("Could not create the pipes for sftp.".into());
        }
        let _ = windows::Win32::Foundation::SetHandleInformation(in_write, HANDLE_FLAG_INHERIT.0, HANDLE_FLAGS(0));
        let _ = windows::Win32::Foundation::SetHandleInformation(out_read, HANDLE_FLAG_INHERIT.0, HANDLE_FLAGS(0));
    }

    // Only the two pipe ends go to sftp, whatever else this process holds open.
    let inherit = [in_read, out_write];
    let mut attr_size = 0usize;
    // SAFETY: a size query with no list.
    unsafe {
        let _ = InitializeProcThreadAttributeList(None, 1, None, &mut attr_size);
    }
    let mut attr_buf = vec![0u64; attr_size.div_ceil(8).max(1)];
    let list = LPPROC_THREAD_ATTRIBUTE_LIST(attr_buf.as_mut_ptr().cast());
    let mut si = STARTUPINFOEXW::default();
    si.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
    si.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    si.StartupInfo.hStdInput = in_read;
    si.StartupInfo.hStdOutput = out_write;
    si.StartupInfo.hStdError = out_write;
    si.lpAttributeList = list;
    // SAFETY: the list lives in attr_buf, of the size asked for; `inherit` outlives the CreateProcessW call.
    let mut ok = unsafe {
        InitializeProcThreadAttributeList(Some(list), 1, None, &mut attr_size).is_ok()
            && UpdateProcThreadAttribute(
                list,
                0,
                PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
                Some(inherit.as_ptr().cast()),
                size_of_val(&inherit),
                None,
                None,
            )
            .is_ok()
    };
    let line = format!("\"{client}\" {}", openssh_sftp_args(&s.user, &s.host, s.port));
    let mut cmd = utf8_to_wide(&line);
    let wclient = utf8_to_wide(&client);
    let env = child_environment();
    let dir = profile_folder();
    let mut pi = PROCESS_INFORMATION::default();
    let mut create_error = 0u32;
    // SAFETY: every buffer passed lives for the call; the handles are closed below.
    unsafe {
        // ssh's prompts are a process of their own, started from the background: let them come to the front.
        let _ = AllowSetForegroundWindow(ASFW_ANY);
        if ok {
            let created = CreateProcessW(
                PCWSTR(wclient.as_ptr()),
                Some(PWSTR(cmd.as_mut_ptr())),
                None,
                None,
                true,
                EXTENDED_STARTUPINFO_PRESENT | CREATE_NO_WINDOW | CREATE_UNICODE_ENVIRONMENT | CREATE_SUSPENDED,
                env.as_ref().map(|e| e.as_ptr().cast()),
                dir.as_ref().map_or(PCWSTR::null(), |d| PCWSTR(d.as_ptr())),
                &si.StartupInfo,
                &mut pi,
            );
            if let Err(e) = created {
                ok = false;
                create_error = (e.code().0 as u32) & 0xFFFF;
            }
        }
        DeleteProcThreadAttributeList(list);
        let _ = CloseHandle(in_read);
        let _ = CloseHandle(out_write);
        if !ok {
            let _ = CloseHandle(in_write);
            let _ = CloseHandle(out_read);
            return Err(format!("Could not start sftp.exe (error {create_error})."));
        }
    }
    // Everything sftp starts (ssh, the prompts) ends with the job.
    // SAFETY: a job of this process's own, given the new process before it runs.
    let job = unsafe {
        CreateJobObjectW(None, PCWSTR::null()).ok().and_then(|job| {
            let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let set = SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
            .is_ok();
            if set && AssignProcessToJobObject(job, pi.hProcess).is_ok() {
                Some(job)
            } else {
                let _ = CloseHandle(job);
                None
            }
        })
    };
    // SAFETY: the suspended thread of the process just created.
    unsafe {
        ResumeThread(pi.hThread);
        let _ = CloseHandle(pi.hThread);
    }

    s.spawn = spawn_id;
    s.process = Some(pi.hProcess);
    s.job = job;
    s.in_write = Some(in_write);
    s.state = SftpState::Connecting;
    s.log.clear();
    s.partial.clear();
    let (session, out) = (s.id, out_read.0 as usize);
    let started = std::thread::Builder::new().name("sftp reader".into()).spawn(move || reader_main(session, spawn_id, out));
    if started.is_err() {
        // SAFETY: the thread did not start, so the read end is still this one's.
        unsafe {
            let _ = CloseHandle(out_read);
        }
    }
    // The first command waits in the pipe until the connection is up; its echo says it is.
    enqueue(s, CmdKind::Pwd, Some("pwd".into()), None, None, None, None);
    Ok(())
}

fn stop(s: &mut SftpSession) {
    close_handle(&mut s.in_write);
    if s.job.is_some() {
        close_handle(&mut s.job);
    } else if let Some(process) = s.process {
        // SAFETY: the session's own process handle.
        unsafe {
            let _ = TerminateProcess(process, 1);
        }
    }
    close_handle(&mut s.process);
    s.spawn = 0;
}

fn new_session(r: &mut Registry, target: &TermTarget) -> SftpSession {
    let id = r.next_id;
    r.next_id += 1;
    let label = if !target.label.is_empty() {
        target.label.clone()
    } else if !target.host.is_empty() {
        target.host.clone()
    } else {
        "SFTP".to_string()
    };
    SftpSession {
        id,
        key: target.key.clone(),
        group: target.group.clone(),
        label,
        user: target.user.clone(),
        host: target.host.clone(),
        port: target.port,
        target: format!("{}@{}:{}", target.user, target.host, target.port),
        ..Default::default()
    }
}

fn register(s: SftpSession) -> SessionId {
    let id = s.id;
    with_reg(|r| {
        r.sessions.push(s);
        r.active = Some(id);
    });
    notify();
    id
}

/// Starts a session and makes it the active one; the error when sftp.exe could not start (C `sftp_open`).
pub fn open(target: &TermTarget) -> Result<SessionId, String> {
    let (mut s, spawn_id) = with_reg(|r| {
        let s = new_session(r, target);
        let spawn_id = r.next_spawn;
        r.next_spawn += 1;
        (s, spawn_id)
    });
    spawn(&mut s, spawn_id)?;
    Ok(register(s))
}

/// A session with no program behind it, connecting, its `pwd` queued: what the tests feed sftp's answers to.
#[cfg(test)]
pub(crate) fn open_detached(target: &TermTarget) -> SessionId {
    let mut s = with_reg(|r| new_session(r, target));
    s.spawn = with_reg(|r| {
        r.next_spawn += 1;
        r.next_spawn - 1
    });
    s.state = SftpState::Connecting;
    enqueue(&mut s, CmdKind::Pwd, Some("pwd".into()), None, None, None, None);
    register(s)
}

/// What sftp printed, as the reader hands it over (tests).
#[cfg(test)]
pub(crate) fn feed(id: SessionId, data: &str) {
    if with_id(id, |s| on_data(s, data.as_bytes())) == Some(true) {
        notify();
    }
}

/// sftp ended (tests).
#[cfg(test)]
pub(crate) fn feed_eof(id: SessionId) {
    change(id, ended);
}

/// Connects a closed session again; its tree is read afresh (C `sftp_reconnect`).
pub fn reconnect(id: SessionId) -> Result<(), String> {
    let spawn_id = with_reg(|r| {
        r.next_spawn += 1;
        r.next_spawn - 1
    });
    let result = with_id(id, |s| {
        if s.state != SftpState::Closed {
            return Ok(false);
        }
        stop(s);
        s.root = None;
        set_status(s, None, false);
        spawn(s, spawn_id).map(|_| true)
    });
    match result {
        Some(Ok(true)) => {
            notify();
            Ok(())
        }
        Some(Err(e)) => Err(e),
        _ => Ok(()),
    }
}

/// Ends the session's program and forgets it (C `sftp_close`).
pub fn close(id: SessionId) {
    let gone = with_reg(|r| {
        let at = r.sessions.iter().position(|s| s.id == id)?;
        let mut s = r.sessions.remove(at);
        if r.active == Some(id) {
            // The next session of the same project, else the one before it.
            r.active = r.sessions[at..]
                .iter()
                .find(|o| o.group == s.group)
                .or_else(|| r.sessions[..at].iter().rev().find(|o| o.group == s.group))
                .map(|o| o.id);
        }
        stop(&mut s);
        Some(())
    });
    if gone.is_some() {
        notify();
    }
}

/// Ends every session, as the app quits (C `sftp_shutdown`).
pub fn shutdown() {
    let sessions = with_reg(|r| {
        r.active = None;
        std::mem::take(&mut r.sessions)
    });
    for mut s in sessions {
        stop(&mut s);
    }
}

// MARK: - Accessors

/// Runs `f` on the session; `None` when there is none with that id. `f` must not call the functions here that change
/// sessions.
pub fn with_session<R>(id: SessionId, f: impl FnOnce(&SftpSession) -> R) -> Option<R> {
    REG.with(|r| r.borrow().sessions.iter().find(|s| s.id == id).map(f))
}

pub fn count() -> usize {
    with_reg(|r| r.sessions.len())
}
pub fn at(index: usize) -> Option<SessionId> {
    with_reg(|r| r.sessions.get(index).map(|s| s.id))
}
pub fn find(key: &str) -> Option<SessionId> {
    with_reg(|r| r.sessions.iter().find(|s| s.key == key).map(|s| s.id))
}
pub fn count_for(key: &str) -> usize {
    with_reg(|r| r.sessions.iter().filter(|s| s.key == key).count())
}
/// Sessions connecting or connected, which closing the app ends (C `sftp_live_count`).
pub fn live_count() -> usize {
    with_reg(|r| r.sessions.iter().filter(|s| s.state != SftpState::Closed).count())
}
pub fn active() -> Option<SessionId> {
    with_reg(|r| r.active)
}
pub fn set_active(id: Option<SessionId>) {
    let Some(id) = id else { return };
    let changed = with_reg(|r| {
        let known = r.sessions.iter().any(|s| s.id == id);
        let changed = known && r.active != Some(id);
        if changed {
            r.active = Some(id);
        }
        changed
    });
    if changed {
        notify();
    }
}
pub fn group(id: SessionId) -> String {
    with_session(id, |s| s.group.clone()).unwrap_or_default()
}
pub fn key(id: SessionId) -> String {
    with_session(id, |s| s.key.clone()).unwrap_or_default()
}
pub fn label(id: SessionId) -> String {
    with_session(id, |s| s.label.clone()).unwrap_or_default()
}
pub fn target(id: SessionId) -> String {
    with_session(id, |s| s.target.clone()).unwrap_or_default()
}
pub fn state(id: SessionId) -> SftpState {
    with_session(id, |s| s.state).unwrap_or(SftpState::Closed)
}
pub fn home(id: SessionId) -> Option<String> {
    with_session(id, |s| s.home.clone()).flatten()
}
pub fn selected(id: SessionId) -> Option<String> {
    with_session(id, |s| s.selected.clone()).flatten()
}
pub fn busy(id: SessionId) -> Option<(String, usize)> {
    with_session(id, |s| s.busy().map(|(w, n)| (w.to_string(), n))).flatten()
}
pub fn status(id: SessionId) -> Option<(String, bool)> {
    with_session(id, |s| s.status().map(|(t, f)| (t.to_string(), f))).flatten()
}
pub fn last_download(id: SessionId) -> Option<String> {
    with_session(id, |s| s.last_download.clone()).flatten()
}
/// A copy of the node at `path` (without the folders under it), when there is one.
pub fn node(id: SessionId, path: Option<&str>) -> Option<SftpNode> {
    with_session(id, |s| s.node(path).map(|n| SftpNode { kids: Vec::new(), ..n.clone() })).flatten()
}
/// The names of the entries in the folder at `path`.
pub fn kid_names(id: SessionId, path: &str) -> Vec<String> {
    with_session(id, |s| s.node(Some(path)).map(|n| n.kids.iter().map(|k| k.name.clone()).collect())).flatten().unwrap_or_default()
}
/// How many entries the folder at `path` holds.
pub fn kid_count(id: SessionId, path: &str) -> usize {
    with_session(id, |s| s.node(Some(path)).map_or(0, |n| n.kids.len())).unwrap_or(0)
}

// MARK: - ssh's prompts

fn write_stdout(text: &str) {
    // SAFETY: writing to this process's standard output, which ssh reads.
    unsafe {
        if let Ok(out) = GetStdHandle(STD_OUTPUT_HANDLE) {
            let mut wrote = 0u32;
            let _ = WriteFile(out, Some(text.as_bytes()), Some(&mut wrote), None);
        }
    }
}

fn message_box(text: &str, title: &str, style: windows::Win32::UI::WindowsAndMessaging::MESSAGEBOX_STYLE) -> bool {
    let (wt, wm) = (utf8_to_wide(title), utf8_to_wide(text));
    // SAFETY: the strings live for the call.
    unsafe { MessageBoxW(None, PCWSTR(wm.as_ptr()), PCWSTR(wt.as_ptr()), crate::app::quiet_style(style)) == IDYES }
}

/// Briareus.exe as ssh's SSH_ASKPASS: when the environment says so, asks the prompt on the command line in a dialog,
/// prints the answer for ssh and returns the exit code; `None` when the app should start as usual
/// (C `sftp_askpass_main`).
pub fn askpass_main() -> Option<i32> {
    if std::env::var_os("BRIAREUS_ASKPASS").is_none_or(|v| v != "1") {
        return None;
    }
    let prompt = std::env::args_os().nth(1).map_or_else(|| "Password:".to_string(), |a| a.to_string_lossy().into_owned());
    let kind = std::env::var("SSH_ASKPASS_PROMPT").unwrap_or_default();
    let trimmed = trim(&prompt).to_string();
    let mut exit_code = 1;
    // Asked from the background (ssh started this process), so the boxes come forward and stay on top.
    if kind.eq_ignore_ascii_case("none") {
        // A notice, such as "touch your security key": shown, nothing read back.
        message_box(&trimmed, "SSH", MB_OK | MB_ICONINFORMATION | MB_TOPMOST | MB_SETFOREGROUND);
        exit_code = 0;
    } else if kind.eq_ignore_ascii_case("confirm") || trimmed.contains("(yes/no") {
        // A host key never seen before (or a key that asks to be confirmed): ssh wants "yes" to go on.
        let host_key = trimmed.contains("(yes/no");
        let title = if host_key { "Trust this server?" } else { "SSH" };
        let yes = message_box(&trimmed, title, MB_YESNO | MB_DEFBUTTON2 | MB_ICONQUESTION | MB_TOPMOST | MB_SETFOREGROUND);
        if host_key {
            write_stdout(if yes { "yes\n" } else { "no\n" });
        }
        exit_code = if yes || host_key { 0 } else { 1 };
    } else if let Some(secret) = crate::dialogs::dialog_password(HWND::default(), "SSH", &trimmed) {
        let mut line = format!("{secret}\n").into_bytes();
        write_stdout(std::str::from_utf8(&line).unwrap_or(""));
        let mut secret = secret.into_bytes();
        line.fill(0);
        secret.fill(0);
        std::hint::black_box((&line, &secret));
        exit_code = 0;
    }
    Some(exit_code)
}
