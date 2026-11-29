//! SQL run on a server's MySQL over SSH (port of app/ssh_query.c): this PC's OpenSSH client starts the server's own
//! `mysql` client, which reads the password and then the statements from its standard input, so neither shows on a
//! command line. New host keys are saved automatically; prompts for an SSH password come up as the SFTP sessions' do.
//! Each query is a process of its own (one ssh.exe without a console, a worker thread reading what it prints until it
//! ends); its answer is handed back on the UI thread through a message-only window.

use crate::sftp_session::child_environment;
use crate::terminal::{TermTarget, find_program, target_problem};
use briareus_core::sftp::openssh_query_args;
use briareus_core::strutil::{trim, utf8_to_wide, wide_to_utf8};
use std::cell::RefCell;
use std::sync::atomic::{AtomicUsize, Ordering};
use windows::Win32::Foundation::{
    CloseHandle, HANDLE, HANDLE_FLAG_INHERIT, HANDLE_FLAGS, HWND, LPARAM, LRESULT, SetHandleInformation, TRUE, WPARAM,
};
use windows::Win32::Security::SECURITY_ATTRIBUTES;
use windows::Win32::Storage::FileSystem::{ReadFile, WriteFile};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectExtendedLimitInformation, SetInformationJobObject,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Pipes::CreatePipe;
use windows::Win32::System::Threading::{
    CREATE_NO_WINDOW, CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, CreateProcessW, DeleteProcThreadAttributeList,
    EXTENDED_STARTUPINFO_PRESENT, GetExitCodeProcess, INFINITE, InitializeProcThreadAttributeList,
    LPPROC_THREAD_ATTRIBUTE_LIST, PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROCESS_INFORMATION, ResumeThread,
    STARTF_USESTDHANDLES, STARTUPINFOEXW, TerminateProcess, UpdateProcThreadAttribute, WaitForSingleObject,
};
use windows::Win32::UI::Shell::{FOLDERID_Profile, KF_FLAG_DEFAULT, SHGetKnownFolderPath};
use windows::Win32::UI::WindowsAndMessaging::{
    ASFW_ANY, AllowSetForegroundWindow, CreateWindowExW, DefWindowProcW, HWND_MESSAGE, PostMessageW, RegisterClassExW,
    WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WNDCLASSEXW,
};
use windows::core::{PCWSTR, PWSTR, w};

const WM_SQL_DONE: u32 = WM_APP + 61;

/// Where the database listens as seen from the SSH server, and the login it takes (C `SqlLogin`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SqlLogin {
    pub host: String,
    pub port: i32,
    pub user: String,
    pub password: String,
}

/// Who started a query, so [`cancel`] can stop them all (C passed its `ctx` pointer). See [`new_owner`].
pub type QueryOwner = usize;

/// A query's answer (C `SshQueryDone`): `(tag, ok, out)`, `out` being `mysql --batch` output when `ok`, else what ssh
/// or mysql said went wrong.
pub type QueryDone = Box<dyn FnOnce(isize, bool, String)>;

/// A query on its way: who asked, and the job its ssh runs in, so a cancel can end it.
struct Pending {
    id: usize,
    owner: QueryOwner,
    done: Option<QueryDone>,
    tag: isize,
    job: Option<HANDLE>,
}

impl Drop for Pending {
    fn drop(&mut self) {
        if let Some(job) = self.job.take() {
            // SAFETY: the job is this entry's own; closing it ends its ssh.
            unsafe {
                let _ = CloseHandle(job);
            }
        }
    }
}

struct Answer {
    id: usize,
    ok: bool,
    out: String,
}

thread_local! {
    static PENDING: RefCell<Vec<Pending>> = const { RefCell::new(Vec::new()) };
}
static NEXT_ID: AtomicUsize = AtomicUsize::new(1);
static NEXT_OWNER: AtomicUsize = AtomicUsize::new(1);
static EVENTS: AtomicUsize = AtomicUsize::new(0);

/// A fresh owner for [`run`] and [`cancel`].
pub fn new_owner() -> QueryOwner {
    NEXT_OWNER.fetch_add(1, Ordering::Relaxed)
}

unsafe extern "system" fn events_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg != WM_SQL_DONE {
        // SAFETY: the default handling of a message this window does not take.
        return unsafe { DefWindowProcW(hwnd, msg, wp, lp) };
    }
    // SAFETY: the worker posted a Box<Answer> it gave up, and this is its only owner.
    let a = unsafe { Box::from_raw(lp.0 as *mut Answer) };
    let found = PENDING.with(|p| {
        let mut p = p.borrow_mut();
        let i = p.iter().position(|x| x.id == a.id)?;
        let mut entry = p.swap_remove(i);
        Some((entry.done.take(), entry.tag))
    });
    // The callback runs outside the registry: it may start or cancel queries.
    if let Some((Some(done), tag)) = found {
        done(tag, a.ok, a.out);
    }
    LRESULT(0)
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
            lpszClassName: w!("BriareusSshQueryEvents"),
            ..Default::default()
        };
        RegisterClassExW(&wc);
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("BriareusSshQueryEvents"),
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

fn read_all(h: HANDLE) -> Vec<u8> {
    let mut out = Vec::new();
    let mut buf = vec![0u8; 16384];
    loop {
        let mut got = 0u32;
        // SAFETY: the pipe's read end is this thread's own, and the buffer lives for the call.
        let ok = unsafe { ReadFile(h, Some(&mut buf), Some(&mut got), None) }.is_ok();
        if !ok || got == 0 {
            break;
        }
        out.extend_from_slice(&buf[..got as usize]);
    }
    out
}

fn worker_main(id: usize, process: usize, out: usize, err: usize) {
    let (process, out_h, err_h) = (HANDLE(process as *mut _), HANDLE(out as *mut _), HANDLE(err as *mut _));
    // stdout to its end, then stderr: errors are short and fit the pipe while the answer is read.
    let out = String::from_utf8_lossy(&read_all(out_h)).into_owned();
    let err = String::from_utf8_lossy(&read_all(err_h)).into_owned();
    let mut code = 1u32;
    // SAFETY: the process and pipe handles are this thread's own, closed once.
    unsafe {
        WaitForSingleObject(process, INFINITE);
        let _ = GetExitCodeProcess(process, &mut code);
        let _ = CloseHandle(process);
        let _ = CloseHandle(out_h);
        let _ = CloseHandle(err_h);
    }
    let ok = code == 0;
    let text = if ok {
        out
    } else {
        let why = trim(if err.is_empty() { &out } else { &err });
        if why.is_empty() { format!("ssh ended with code {code}.") } else { why.to_string() }
    };
    let events = HWND(EVENTS.load(Ordering::Relaxed) as *mut _);
    let answer = Box::into_raw(Box::new(Answer { id, ok, out: text }));
    // SAFETY: posting to the events window; on failure the answer comes back to be freed here.
    if unsafe { PostMessageW(Some(events), WM_SQL_DONE, WPARAM(0), LPARAM(answer as isize)) }.is_err() {
        // SAFETY: the message was not posted, so this thread still owns the answer.
        drop(unsafe { Box::from_raw(answer) });
    }
}

// MARK: - Quoting

/// A string quoted for a POSIX shell: in single quotes, any single quote closed, escaped and reopened (C `sh_quote`).
pub fn sh_quote(s: &str) -> String {
    let mut q = String::from("'");
    for c in s.chars() {
        // '"'"' rather than '\'': Git's ssh.exe (msys) reads backslashes on its command line its own way.
        if c == '\'' {
            q.push_str("'\"'\"'");
        } else {
            q.push(c);
        }
    }
    q.push('\'');
    q
}

/// A name as a MySQL identifier: in backticks, any backtick doubled (C `sql_ident`).
pub fn sql_ident(name: &str) -> String {
    let mut q = String::from("`");
    for c in name.chars() {
        if c == '`' {
            q.push('`');
        }
        q.push(c);
    }
    q.push('`');
    q
}

/// One argument as the C runtime splits a command line: in double quotes, backslashes before a quote doubled.
fn append_win_arg(line: &mut String, arg: &str) {
    line.push('"');
    let mut slashes = 0usize;
    for c in arg.chars() {
        if c == '\\' {
            slashes += 1;
            continue;
        }
        let n = if c == '"' { slashes * 2 + 1 } else { slashes };
        line.extend(std::iter::repeat_n('\\', n));
        slashes = 0;
        line.push(c);
    }
    line.extend(std::iter::repeat_n('\\', slashes * 2));
    line.push('"');
}

/// The remote command ssh is given for `login` (C `ssh_query_remote_command`).
pub fn remote_command(login: &SqlLogin) -> String {
    // The first line in is the password; mysql reads it from MYSQL_PWD and the statements from the rest.
    let host = sh_quote(if login.host.is_empty() { "127.0.0.1" } else { &login.host });
    let user = sh_quote(&login.user);
    let port = if login.port > 0 { login.port } else { 3306 };
    format!(
        "IFS= read -r MYSQL_PWD; export MYSQL_PWD; exec mysql --batch --default-character-set=utf8mb4 -h {host} -P {port} -u {user}"
    )
}

// MARK: - Running

fn profile_folder() -> Option<Vec<u16>> {
    // SAFETY: the returned string is copied, then freed with CoTaskMemFree.
    unsafe {
        let p = SHGetKnownFolderPath(&FOLDERID_Profile, KF_FLAG_DEFAULT, None).ok()?;
        let mut dir = utf8_to_wide(&wide_to_utf8(p.as_wide()));
        CoTaskMemFree(Some(p.0 as *const _));
        dir.push(0);
        Some(dir)
    }
}

fn close_all(handles: &[HANDLE]) {
    for h in handles {
        if !h.is_invalid() && !h.0.is_null() {
            // SAFETY: handles this module created, each closed once.
            unsafe {
                let _ = CloseHandle(*h);
            }
        }
    }
}

/// Starts `sql` on the server (C `ssh_query_run`); `done(tag, ok, out)` follows on the UI thread unless the query is
/// cancelled first. The error when ssh could not start.
pub fn run(
    target: &TermTarget,
    login: &SqlLogin,
    sql: &str,
    owner: QueryOwner,
    tag: isize,
    done: impl FnOnce(isize, bool, String) + 'static,
) -> Result<(), String> {
    // Tests never reach a server: this machine may hold a real saved connection.
    if cfg!(test) {
        return Err("Tests do not start ssh.exe.".into());
    }
    if ensure_events().is_none() {
        return Err("Could not create the query's message window.".into());
    }
    let Some(client) = find_program("ssh.exe") else {
        return Err("ssh.exe was not found. Install Git for Windows, or the OpenSSH Client under Settings \u{2192} System \u{2192} Optional features.".into());
    };
    if let Some(problem) = target_problem(target) {
        return Err(problem);
    }
    if login.host.contains('\\') || login.user.contains('\\') {
        return Err("The database host or username has a backslash in it, which cannot be passed to the server's mysql over SSH.".into());
    }

    let sa = SECURITY_ATTRIBUTES { nLength: size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: std::ptr::null_mut(), bInheritHandle: TRUE };
    let mut h = [HANDLE::default(); 6];
    let [in_read, in_write, out_read, out_write, err_read, err_write] = {
        let [a, b, c, d, e, f] = &mut h;
        // SAFETY: out pointers to locals; every handle is closed on every path below.
        let ok = unsafe {
            CreatePipe(a, b, Some(&sa), 65536).is_ok() && CreatePipe(c, d, Some(&sa), 65536).is_ok() && CreatePipe(e, f, Some(&sa), 65536).is_ok()
        };
        if !ok {
            close_all(&h);
            return Err("Could not create the pipes for ssh.".into());
        }
        h
    };
    // SAFETY: handles just created.
    unsafe {
        let _ = SetHandleInformation(in_write, HANDLE_FLAG_INHERIT.0, HANDLE_FLAGS(0));
        let _ = SetHandleInformation(out_read, HANDLE_FLAG_INHERIT.0, HANDLE_FLAGS(0));
        let _ = SetHandleInformation(err_read, HANDLE_FLAG_INHERIT.0, HANDLE_FLAGS(0));
    }

    let inherit = [in_read, out_write, err_write];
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
    si.StartupInfo.hStdError = err_write;
    si.lpAttributeList = list;
    // SAFETY: the list lives in attr_buf, of the size asked for; `inherit` outlives the CreateProcessW call.
    let mut ok = unsafe {
        InitializeProcThreadAttributeList(Some(list), 1, None, &mut attr_size).is_ok()
            && UpdateProcThreadAttribute(list, 0, PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize, Some(inherit.as_ptr().cast()), size_of_val(&inherit), None, None).is_ok()
    };
    let mut line = format!("\"{client}\" {} ", openssh_query_args(&target.user, &target.host, target.port));
    append_win_arg(&mut line, &remote_command(login));
    let mut cmd = utf8_to_wide(&line);
    cmd.push(0);
    let mut wclient = utf8_to_wide(&client);
    wclient.push(0);
    let env = child_environment();
    let dir = profile_folder();
    let mut pi = PROCESS_INFORMATION::default();
    let mut create_error = 0u32;
    // SAFETY: every buffer passed lives for the call; the handles are closed below.
    unsafe {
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
    }
    close_all(&[in_read, out_write, err_write]);
    if !ok {
        close_all(&[in_write, out_read, err_read]);
        return Err(format!("Could not start ssh.exe (error {create_error})."));
    }
    // Everything ssh starts (its prompts) ends with the job, which a cancel closes.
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

    // The input is a few lines, well inside the pipe's buffer, so it is written whole and closed at once.
    let input = format!("{}\n{sql}\n", login.password);
    let mut wrote = 0u32;
    // SAFETY: the pipe's write end is ours, closed right after.
    unsafe {
        let _ = WriteFile(in_write, Some(input.as_bytes()), Some(&mut wrote), None);
    }
    close_all(&[in_write]);

    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    PENDING.with(|p| p.borrow_mut().push(Pending { id, owner, done: Some(Box::new(done)), tag, job }));
    let (process, out, err) = (pi.hProcess.0 as usize, out_read.0 as usize, err_read.0 as usize);
    let started = std::thread::Builder::new().name("ssh query".into()).spawn(move || worker_main(id, process, out, err));
    if started.is_err() {
        // SAFETY: the thread did not start, so the handles are still ours.
        unsafe {
            let _ = TerminateProcess(pi.hProcess, 1);
        }
        close_all(&[pi.hProcess, out_read, err_read]);
        PENDING.with(|p| p.borrow_mut().retain(|x| x.id != id));
        return Err("Could not start the query's reader.".into());
    }
    Ok(())
}

/// Stops every query `owner` started; their answers are dropped (C `ssh_query_cancel`). Closing a job ends its ssh.
pub fn cancel(owner: QueryOwner) {
    let gone: Vec<Pending> = PENDING.with(|p| {
        let mut p = p.borrow_mut();
        let (gone, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut *p).into_iter().partition(|x| x.owner == owner);
        *p = kept;
        gone
    });
    drop(gone);
}

// MARK: - Parsing

/// `mysql --batch` output split into rows of fields, the first row the column names, with \t \n \\ \0 unescaped
/// (C `SqlTable`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SqlTable {
    pub cells: Vec<String>,
    pub cols: usize,
    pub rows: usize,
}

impl SqlTable {
    /// C `sql_cell`.
    pub fn cell(&self, row: usize, col: usize) -> &str {
        &self.cells[row * self.cols + col]
    }
}

fn unescape(s: &[u8]) -> String {
    let mut o = Vec::with_capacity(s.len());
    let mut i = 0;
    while i < s.len() {
        if s[i] != b'\\' || i + 1 == s.len() {
            o.push(s[i]);
            i += 1;
            continue;
        }
        i += 1;
        o.push(match s[i] {
            b'n' => b'\n',
            b't' => b'\t',
            b'0' => b' ',
            c => c,
        });
        i += 1;
    }
    String::from_utf8_lossy(&o).into_owned()
}

/// C `sql_table_parse`.
pub fn sql_table_parse(out: &str) -> SqlTable {
    let mut t = SqlTable::default();
    let bytes = out.as_bytes();
    let mut start = 0usize;
    while start < bytes.len() {
        let end = bytes[start..].iter().position(|&b| b == b'\n').map(|p| start + p);
        let mut line = &bytes[start..end.unwrap_or(bytes.len())];
        if line.last() == Some(&b'\r') {
            line = &line[..line.len() - 1];
        }
        let fields = 1 + line.iter().filter(|&&b| b == b'\t').count();
        if t.rows == 0 {
            t.cols = fields;
        }
        if !line.is_empty() || t.cols == 1 {
            // A row shorter than the header has its missing fields empty; a longer one keeps the rest in its last.
            let mut rest = Some(line);
            for c in 0..t.cols {
                let Some(f) = rest else {
                    t.cells.push(String::new());
                    continue;
                };
                let tab = if c + 1 < t.cols { f.iter().position(|&b| b == b'\t') } else { None };
                match tab {
                    Some(p) => {
                        t.cells.push(unescape(&f[..p]));
                        rest = Some(&f[p + 1..]);
                    }
                    None => {
                        t.cells.push(unescape(f));
                        rest = None;
                    }
                }
            }
            t.rows += 1;
        }
        match end {
            Some(e) => start = e + 1,
            None => break,
        }
    }
    t
}
