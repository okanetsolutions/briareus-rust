//! Terminal sessions (port of app/terminal.c): ssh.exe in a pseudoconsole (ConPTY), a reader thread per session that
//! hands what it prints to the UI thread through a message-only window, and a child window per session that paints the
//! emulator's grid (`briareus_core::vt`) in a monospace font and turns keys, the mouse and the clipboard into what the
//! program reads. Sessions outlive the screens that show them, as SecureCRT's tabs do, until they are closed or the
//! app quits.
//!
//! The registry is the UI thread's own. A session is named by its [`TermId`]; every function given a closed or unknown
//! id does nothing (or answers as for no session). Listeners run once no session is being worked on, so they may read
//! the sessions again.

use crate::theme::{blend, copy_to_clipboard, px, theme, theme_apply_control, theme_dpi};
use briareus_core::sftp::openssh_terminal_args;
use briareus_core::strutil::{utf8_to_wide, wide_to_utf8};
use briareus_core::vt::{
    VT_BOLD, VT_COLOR_INDEX, VT_COLOR_RGB, VT_DIM, VT_HIDDEN, VT_INVERSE, VT_ITALIC, VT_STRIKE, VT_UNDERLINE, VT_WIDE,
    VT_WIDE_TAIL, Vt, VtCell, vt_color_kind, vt_index_rgb,
};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use windows::Win32::Foundation::{
    CloseHandle, COLORREF, HANDLE, HWND, INVALID_HANDLE_VALUE, LPARAM, LRESULT, POINT, RECT, WPARAM,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CLEARTYPE_QUALITY, CreateCompatibleBitmap, CreateCompatibleDC, CreateFontIndirectW, CreatePen,
    CreateSolidBrush, DEFAULT_CHARSET, DeleteDC, DeleteObject, ETO_CLIPPED, ETO_OPAQUE, EndPaint, ExtTextOutW,
    FillRect, FrameRect, GetDC, GetTextExtentPoint32W, GetTextFaceW, GetTextMetricsW, HDC, HFONT, HGDIOBJ,
    InvalidateRect, LOGFONTW, LineTo, MapWindowPoints, MoveToEx, OPAQUE, OUT_TT_PRECIS, PAINTSTRUCT, PS_SOLID,
    ReleaseDC, SRCCOPY, SelectObject, SetBkColor, SetBkMode, SetTextColor, TEXTMETRICW,
};
use windows::Win32::Storage::FileSystem::{ReadFile, WriteFile};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Console::{COORD, ClosePseudoConsole, CreatePseudoConsole, HPCON, ResizePseudoConsole};
use windows::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard};
use windows::Win32::System::Environment::SetEnvironmentVariableW;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{GlobalLock, GlobalUnlock};
use windows::Win32::System::Pipes::CreatePipe;
use windows::Win32::System::Registry::{HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
use windows::Win32::System::SystemInformation::GetSystemDirectoryW;
use windows::Win32::System::Threading::{
    CreateProcessW, DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT, GetExitCodeProcess, INFINITE,
    InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST, PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE,
    PROCESS_INFORMATION, RegisterWaitForSingleObject, STARTUPINFOEXW, TerminateProcess, UnregisterWait,
    UnregisterWaitEx, WT_EXECUTEONLYONCE,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetFocus, GetKeyState, ReleaseCapture, SetCapture, SetFocus, VK_BACK, VK_CONTROL, VK_DELETE, VK_DOWN, VK_END,
    VK_F1, VK_F4, VK_F12, VK_HOME, VK_INSERT, VK_LEFT, VK_NEXT, VK_PRIOR, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_SPACE,
    VK_TAB, VK_UP,
};
use windows::Win32::UI::Shell::{FOLDERID_Profile, KF_FLAG_DEFAULT, SHGetKnownFolderPath};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CREATESTRUCTW, CS_DBLCLKS, CreatePopupMenu, CreateWindowExW, DLGC_WANTALLKEYS, DLGC_WANTARROWS,
    DLGC_WANTCHARS, DLGC_WANTTAB, DefWindowProcW, DestroyMenu, DestroyWindow, GWLP_USERDATA, GetClassNameW,
    GetClientRect, GetParent, GetScrollInfo, GetSystemMetrics, GetWindowLongPtrW, GetWindowRect, HTCLIENT, HWND_MESSAGE,
    HWND_TOP, IDC_IBEAM, IsWindowVisible, KillTimer, LoadCursorW, MF_GRAYED, MF_SEPARATOR, MF_STRING, MSG,
    PM_REMOVE, PeekMessageW, PostMessageW, RegisterClassW, SB_BOTTOM, SB_LINEDOWN, SB_LINEUP, SB_PAGEDOWN, SB_PAGEUP,
    SB_THUMBPOSITION, SB_THUMBTRACK, SB_TOP, SB_VERT, SCROLLINFO, SIF_ALL, SIF_DISABLENOSCROLL, SM_CXVSCROLL, SW_HIDE,
    SW_SHOWNA, SWP_NOACTIVATE, SWP_NOZORDER, SetCursor, SetTimer, SetWindowLongPtrW, SetWindowPos,
    ShowWindow, TPM_LEFTALIGN, TPM_RETURNCMD, TPM_TOPALIGN, TrackPopupMenu, WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP,
    WM_CAPTURECHANGED, WM_CHAR, WM_DEADCHAR, WM_ERASEBKGND, WM_GETDLGCODE, WM_KEYDOWN, WM_KILLFOCUS, WM_LBUTTONDBLCLK,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCCREATE, WM_PAINT, WM_RBUTTONUP, WM_SETCURSOR,
    WM_SETFOCUS, WM_SIZE, WM_SYSCHAR, WM_SYSDEADCHAR, WM_SYSKEYDOWN, WM_TIMER, WM_VSCROLL, WNDCLASSW, WS_CHILD,
    WS_CLIPSIBLINGS, WS_VSCROLL,
};
use windows::Win32::Graphics::Gdi::ClientToScreen as client_to_screen;
use windows::Win32::UI::Controls::SetScrollInfo;
use windows::core::{HSTRING, PCWSTR, PWSTR, w};

const SCROLLBACK: usize = 5000;
const READ_CHUNK: usize = 65536;
const PAD: i32 = 6;
const RUN_MAX: usize = 512;
const WM_TERM_DATA: u32 = WM_APP + 41;
const WM_TERM_EXIT: u32 = WM_APP + 42;
const WM_TERM_EOF: u32 = WM_APP + 43;
/// A size or focus change that arrived while the session was being worked on, handled once it is not.
const WM_TERM_LATER: u32 = WM_APP + 44;
const TIMER_NUDGE: usize = 1;
const NUDGE_MS: u32 = 250;
const MENU_COPY: usize = 1;
const MENU_PASTE: usize = 2;
const MENU_SELECT_ALL: usize = 3;
const MENU_CLEAR: usize = 4;
const CF_UNICODETEXT: u32 = 13;
const TERM_CLASS: PCWSTR = w!("BriareusTerminal");
const TERM_CLASS_NAME: &str = "BriareusTerminal";

/// What a session connects to (C `TermTarget`). `key` names the registered server, so a second click finds its open
/// session; `group` is the project it belongs to, whose tab lists it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TermTarget {
    pub key: String,
    pub group: String,
    pub label: String,
    pub user: String,
    pub host: String,
    pub port: i32,
}

/// A session's identity in the registry (C `Term *`).
pub type TermId = i32;
/// A listener's registration, for [`remove_listener`].
pub type ListenerId = usize;
/// A fake program launcher for tests (C `term_set_launcher`'s function and context).
pub type Launcher = Rc<dyn Fn(&TermTarget) -> Result<(), String>>;

// MARK: - Targets and the client

fn safe_word(z: &str, extra: &str) -> bool {
    if z.is_empty() || z.starts_with('-') {
        return false;
    }
    z.bytes().all(|c| c.is_ascii_alphanumeric() || c >= 0x80 || extra.as_bytes().contains(&c))
}

/// Why a target cannot be handed to ssh as it is (an empty or option-like host or user, a port out of range); `None`
/// when it can (C `term_target_problem`).
pub fn target_problem(target: &TermTarget) -> Option<String> {
    if target.host.is_empty() {
        return Some("This server has no host.".into());
    }
    // The host and user go to ssh as its arguments: nothing that reads as an option or splits into more than one.
    if !safe_word(&target.host, ".-_:[]%") {
        return Some(format!("The host \u{201C}{}\u{201D} is not a hostname or an IP address ssh can be given.", target.host));
    }
    if target.user.is_empty() {
        return Some("This server has no username.".into());
    }
    if !safe_word(&target.user, ".-_$\\") {
        return Some(format!("The username \u{201C}{}\u{201D} cannot be given to ssh.", target.user));
    }
    if target.port < 1 || target.port > 65535 {
        return Some(format!("The port {} is not from 1 to 65535.", target.port));
    }
    None
}

/// The command line a session runs, for `client` (the full path of ssh.exe) (C `term_command_line`).
pub fn command_line(client: &str, target: &TermTarget) -> String {
    format!("\"{client}\" {}", openssh_terminal_args(&target.user, &target.host, target.port))
}

fn file_exists(path: &str) -> bool {
    let p = std::path::Path::new(path);
    p.exists() && !p.is_dir()
}

fn reg_string(root: HKEY, key: &str, value: &str) -> Option<String> {
    let mut buf = [0u16; 260];
    let mut size = (buf.len() * 2) as u32;
    let key = HSTRING::from(key);
    let value = HSTRING::from(value);
    // SAFETY: the buffer and its size in bytes are passed together.
    let status = unsafe {
        RegGetValueW(root, PCWSTR(key.as_ptr()), PCWSTR(value.as_ptr()), RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr().cast()), Some(&mut size))
    };
    if status.is_err() {
        return None;
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(String::from_utf16_lossy(&buf[..len]))
}

/// Git for Windows' own OpenSSH, under its install folder as the registry (or the default path) has it.
fn find_git_client(name: &str) -> Option<String> {
    for root in [HKEY_LOCAL_MACHINE, HKEY_CURRENT_USER] {
        if let Some(dir) = reg_string(root, "SOFTWARE\\GitForWindows", "InstallPath") {
            let path = format!("{dir}\\usr\\bin\\{name}");
            if file_exists(&path) {
                return Some(path);
            }
        }
    }
    let program_files = std::env::var("ProgramFiles").ok().filter(|p| !p.is_empty())?;
    let path = format!("{program_files}\\Git\\usr\\bin\\{name}");
    file_exists(&path).then_some(path)
}

/// The full path of one of OpenSSH's programs (ssh.exe, sftp.exe) (C `term_find_program`). Git for Windows' OpenSSH
/// comes first: Windows' own (9.5) stalls in a pseudoconsole on recent Windows builds, its output and its exit waiting
/// for a key, while Git's streams. Both read ~/.ssh. Then Windows' OpenSSH Client, then whatever PATH finds; `None` when
/// none is installed.
pub fn find_program(name: &str) -> Option<String> {
    if let Some(path) = find_git_client(name) {
        return Some(path);
    }
    let mut dir = [0u16; 260];
    // SAFETY: the buffer is valid for its length.
    let len = unsafe { GetSystemDirectoryW(Some(&mut dir)) } as usize;
    if len > 0 && len < dir.len() - 20 {
        let path = format!("{}\\OpenSSH\\{name}", String::from_utf16_lossy(&dir[..len]));
        if file_exists(&path) {
            return Some(path);
        }
    }
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).map(|dir| dir.join(name)).find(|p| p.is_file()).map(|p| p.to_string_lossy().into_owned())
}

// MARK: - The registry

/// A selection end: a line counted from the first that ever scrolled away, so it stays on its text as output scrolls.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Mark {
    line: i64,
    col: i32,
}

fn mark_cmp(a: Mark, b: Mark) -> std::cmp::Ordering {
    (a.line, a.col).cmp(&(b.line, b.col))
}

/// One session (C `struct Term`).
struct Term {
    id: TermId,
    /// The run of its program the pseudoconsole's events belong to.
    spawn: i32,
    key: String,
    group: String,
    label: String,
    user: String,
    host: String,
    target: String,
    port: i32,
    hwnd: HWND,
    vt: Vt,
    cols: i32,
    rows: i32,
    pc: Option<HPCON>,
    in_write: Option<HANDLE>,
    process: Option<HANDLE>,
    wait: Option<HANDLE>,
    /// The program runs, or its last output is still being read.
    running: bool,
    /// The program ended; its pseudoconsole is closing.
    exited: bool,
    exit_code: u32,
    /// Lines scrolled back from the bottom.
    offset: i32,
    selecting: bool,
    has_sel: bool,
    cycle_all: bool,
    sel_a: Mark,
    sel_b: Mark,
    high_surrogate: u16,
}

type TermRc = Rc<RefCell<Term>>;
type Listener = Rc<dyn Fn()>;

/// A session in the registry, with what never changes outside its cell.
struct Entry {
    id: TermId,
    hwnd: HWND,
    term: TermRc,
}

struct Registry {
    terms: Vec<Entry>,
    active: Option<TermId>,
    next_id: TermId,
    next_spawn: i32,
    listeners: Vec<(ListenerId, Listener)>,
    next_listener: ListenerId,
    launcher: Option<Launcher>,
}

impl Default for Registry {
    fn default() -> Self {
        Registry { terms: Vec::new(), active: None, next_id: 1, next_spawn: 1, listeners: Vec::new(), next_listener: 1, launcher: None }
    }
}

thread_local! {
    static REG: RefCell<Registry> = RefCell::new(Registry::default());
    /// How many sessions are being worked on now; listeners wait until none is.
    static BUSY: Cell<u32> = const { Cell::new(0) };
    static NOTIFY_PENDING: Cell<bool> = const { Cell::new(false) };
    static FONTS: RefCell<Fonts> = RefCell::new(Fonts::default());
}

/// The message-only window the readers and the exit waits post to (an HWND, shared with their threads).
static EVENTS: AtomicUsize = AtomicUsize::new(0);

fn with_reg<R>(f: impl FnOnce(&mut Registry) -> R) -> R {
    REG.with(|r| f(&mut r.borrow_mut()))
}

fn by_id(id: TermId) -> Option<TermRc> {
    with_reg(|r| r.terms.iter().find(|e| e.id == id).map(|e| e.term.clone()))
}

/// Works on a session with nothing else re-entering it: listeners wait until it is done.
fn work<R>(t: &TermRc, f: impl FnOnce(&mut Term) -> R) -> Option<R> {
    let mut term = t.try_borrow_mut().ok()?;
    BUSY.with(|b| b.set(b.get() + 1));
    let result = f(&mut term);
    drop(term);
    BUSY.with(|b| b.set(b.get() - 1));
    flush_notify();
    Some(result)
}

/// Reads a session; `None` while it is being worked on.
fn read<R>(id: TermId, f: impl FnOnce(&Term) -> R) -> Option<R> {
    let t = by_id(id)?;
    let term = t.try_borrow().ok()?;
    Some(f(&term))
}

fn notify() {
    NOTIFY_PENDING.with(|n| n.set(true));
    flush_notify();
}

fn flush_notify() {
    if BUSY.with(Cell::get) > 0 || !NOTIFY_PENDING.with(|n| n.replace(false)) {
        return;
    }
    let listeners: Vec<Listener> = with_reg(|r| r.listeners.iter().map(|(_, f)| f.clone()).collect());
    for f in listeners {
        f();
    }
}

/// Called on the UI thread whenever a session opens, closes, ends, changes its title or the active one changes
/// (C `term_add_listener`).
pub fn add_listener(f: impl Fn() + 'static) -> ListenerId {
    with_reg(|r| {
        let id = r.next_listener;
        r.next_listener += 1;
        r.listeners.push((id, Rc::new(f)));
        id
    })
}

/// C `term_remove_listener`.
pub fn remove_listener(id: ListenerId) {
    let _ = REG.try_with(|r| r.borrow_mut().listeners.retain(|(l, _)| *l != id));
}

/// A fake program launcher for harnesses; `None` restores the native OpenSSH launcher (C `term_set_launcher`).
pub fn set_launcher(launch: Option<Launcher>) {
    with_reg(|r| r.launcher = launch);
}

// MARK: - Fonts and colours

#[derive(Default)]
struct Fonts {
    /// Regular, bold, italic, bold italic.
    fonts: [HFONT; 4],
    dpi: i32,
    cw: i32,
    ch: i32,
}

fn make_font(face: &str, style: usize) -> HFONT {
    let mut lf = LOGFONTW {
        lfHeight: -px(14),
        lfWeight: if style & 1 != 0 { 700 } else { 400 },
        lfItalic: u8::from(style & 2 != 0),
        lfCharSet: DEFAULT_CHARSET,
        lfOutPrecision: OUT_TT_PRECIS,
        lfQuality: CLEARTYPE_QUALITY,
        // FIXED_PITCH | FF_MODERN
        lfPitchAndFamily: 0x31,
        ..Default::default()
    };
    for (dst, src) in lf.lfFaceName.iter_mut().take(31).zip(face.encode_utf16()) {
        *dst = src;
    }
    // SAFETY: a plain font creation from a filled LOGFONTW.
    unsafe { CreateFontIndirectW(&lf) }
}

/// The cell size follows the app's DPI; true when it changed.
fn fonts_update() -> bool {
    FONTS.with(|f| {
        let mut f = f.borrow_mut();
        if !f.fonts[0].is_invalid() && f.dpi == theme_dpi() {
            return false;
        }
        // SAFETY: the fonts are this module's own; the DC is the screen's, released below.
        unsafe {
            for font in &mut f.fonts {
                if !font.is_invalid() {
                    let _ = DeleteObject(HGDIOBJ(font.0));
                    *font = HFONT::default();
                }
            }
            f.dpi = theme_dpi();
            // Cascadia Mono ships with Windows 11 and Windows Terminal; Consolas is on every Windows.
            let mut face = "Cascadia Mono";
            let dc = GetDC(None);
            let probe = make_font(face, 0);
            let old = SelectObject(dc, HGDIOBJ(probe.0));
            let mut got = [0u16; 32];
            let n = GetTextFaceW(dc, Some(&mut got)).max(0) as usize;
            SelectObject(dc, old);
            let _ = DeleteObject(HGDIOBJ(probe.0));
            let got = String::from_utf16_lossy(&got[..n.min(32)]);
            if !got.trim_end_matches('\0').eq_ignore_ascii_case(face) {
                face = "Consolas";
            }
            for (i, font) in f.fonts.iter_mut().enumerate() {
                *font = make_font(face, i);
            }
            let old = SelectObject(dc, HGDIOBJ(f.fonts[0].0));
            let mut sz = windows::Win32::Foundation::SIZE::default();
            let sample = utf8_to_wide("MMMMMMMMMM");
            let _ = GetTextExtentPoint32W(dc, &sample, &mut sz);
            let mut tm = TEXTMETRICW::default();
            let _ = GetTextMetricsW(dc, &mut tm);
            SelectObject(dc, old);
            ReleaseDC(None, dc);
            f.cw = if sz.cx > 0 { (sz.cx + 5) / 10 } else { 8 };
            f.ch = if tm.tmHeight > 0 { tm.tmHeight + px(1) } else { 16 };
        }
        true
    })
}

fn cell_size() -> (i32, i32) {
    FONTS.with(|f| {
        let f = f.borrow();
        (f.cw, f.ch)
    })
}

fn font(i: usize) -> HFONT {
    FONTS.with(|f| f.borrow().fonts[i])
}

fn rgb_of(c: u32) -> u32 {
    // 0xRRGGBB to a COLORREF.
    ((c >> 16) & 0xFF) | (c & 0xFF00) | ((c & 0xFF) << 16)
}

/// One Half, dark or light as the app is: the first 16 colours programs pick by number.
fn palette16(i: i32) -> u32 {
    const DARK: [u32; 16] = [
        0x282C34, 0xE06C75, 0x98C379, 0xE5C07B, 0x61AFEF, 0xC678DD, 0x56B6C2, 0xDCDFE4, 0x5A6374, 0xEF8790, 0xB3DB94,
        0xF0D49E, 0x84C3F5, 0xD99BE8, 0x7DCBD4, 0xFFFFFF,
    ];
    const LIGHT: [u32; 16] = [
        0x383A42, 0xE45649, 0x50A14F, 0xC18401, 0x0184BC, 0xA626A4, 0x0997B3, 0xA0A1A7, 0x4F525D, 0xDF6C75, 0x3E953A,
        0xA87000, 0x2F6FD0, 0xC577DD, 0x0B8A9E, 0x202227,
    ];
    rgb_of((if theme().dark { DARK } else { LIGHT })[(i & 15) as usize])
}
fn term_background() -> u32 {
    if theme().dark { rgb_of(0x16181D) } else { rgb_of(0xFBFAF6) }
}
fn term_foreground() -> u32 {
    if theme().dark { rgb_of(0xDCDFE4) } else { rgb_of(0x2B2D33) }
}
fn resolve(c: u32, fg: bool, bold: bool) -> u32 {
    match vt_color_kind(c) {
        VT_COLOR_INDEX => {
            let i = (c & 0xFF) as i32;
            // Bold brightens the eight basic colours, as most terminals still do.
            if i < 16 {
                return palette16(if bold && i < 8 { i + 8 } else { i });
            }
            rgb_of(vt_index_rgb(i))
        }
        VT_COLOR_RGB => rgb_of(c & 0xFF_FFFF),
        _ => {
            if fg {
                term_foreground()
            } else {
                term_background()
            }
        }
    }
}

// MARK: - The program's output

struct Chunk {
    term: TermId,
    data: Vec<u8>,
}

fn events() -> HWND {
    HWND(EVENTS.load(Ordering::Relaxed) as *mut _)
}

fn reader_main(term: TermId, spawn: i32, out_read: usize) {
    let pipe = HANDLE(out_read as *mut _);
    let events = events();
    let mut buf = vec![0u8; READ_CHUNK];
    loop {
        let mut got = 0u32;
        // SAFETY: the pipe's read end is this thread's own, and the buffer lives for the call.
        let ok = unsafe { ReadFile(pipe, Some(&mut buf), Some(&mut got), None) }.is_ok();
        if !ok || got == 0 {
            break;
        }
        let chunk = Box::into_raw(Box::new(Chunk { term, data: buf[..got as usize].to_vec() }));
        // SAFETY: posting to the events window; on failure the chunk comes back to be freed here.
        if unsafe { PostMessageW(Some(events), WM_TERM_DATA, WPARAM(0), LPARAM(chunk as isize)) }.is_err() {
            // SAFETY: the message was not posted, so this thread still owns the chunk.
            drop(unsafe { Box::from_raw(chunk) });
        }
    }
    // The pseudoconsole closed: everything it printed has been posted before this.
    // SAFETY: plain posting and closing of this thread's own handle.
    unsafe {
        let _ = PostMessageW(Some(events), WM_TERM_EOF, WPARAM(term as usize), LPARAM(spawn as isize));
        let _ = CloseHandle(pipe);
    }
}

unsafe extern "system" fn exited(param: *mut core::ffi::c_void, _timed_out: bool) {
    // SAFETY: posting to the events window from the wait's thread.
    unsafe {
        let _ = PostMessageW(Some(events()), WM_TERM_EXIT, WPARAM(0), LPARAM(param as isize));
    }
}

/// Closing a pseudoconsole waits for its host to finish writing, so it happens off the UI thread.
fn close_pc_async(pc: Option<HPCON>) {
    let Some(pc) = pc else { return };
    let raw = pc.0;
    let started = std::thread::Builder::new().name("pseudoconsole close".into()).spawn(move || {
        // SAFETY: the pseudoconsole is closed once, here.
        unsafe { ClosePseudoConsole(HPCON(raw)) }
    });
    if started.is_err() {
        // SAFETY: as above, on this thread instead.
        unsafe { ClosePseudoConsole(HPCON(raw)) }
    }
}

fn term_write(t: &Term, data: &[u8]) {
    let Some(pipe) = t.in_write else { return };
    if data.is_empty() {
        return;
    }
    let mut put = 0u32;
    // SAFETY: the pipe's write end is the session's own.
    unsafe {
        let _ = WriteFile(pipe, Some(data), Some(&mut put), None);
    }
}

fn invalidate(t: &Term) {
    // SAFETY: the session's own window.
    unsafe {
        let _ = InvalidateRect(Some(t.hwnd), None, false);
    }
}

fn selection_clear(t: &mut Term) {
    if t.has_sel || t.selecting {
        t.has_sel = false;
        t.selecting = false;
        invalidate(t);
    }
}

fn has_focus(t: &Term) -> bool {
    // SAFETY: a plain query.
    unsafe { GetFocus() == t.hwnd }
}

/// Focus in or out, for a program that asked to be told (mode 1004); ConPTY asks, to pass it on as a console event.
fn report_focus(t: &Term) {
    if t.running && t.vt.focus_events() {
        term_write(t, if has_focus(t) { b"\x1b[I" } else { b"\x1b[O" });
    }
}

/// What the program printed; true when the listeners should hear of it (the title changed).
fn feed(t: &mut Term, data: &[u8]) -> bool {
    let before = t.vt.lines_pushed();
    let focus_events = t.vt.focus_events();
    t.vt.write(data);
    if !focus_events && t.vt.focus_events() {
        report_focus(t);
    }
    if let Some(reply) = t.vt.take_response() {
        term_write(t, &reply);
    }
    // A view scrolled back stays on the text it shows while new lines arrive below.
    let pushed = (t.vt.lines_pushed() - before) as i32;
    if t.offset != 0 && pushed != 0 {
        t.offset = (t.offset + pushed).min(t.vt.scrollback());
    }
    let changed = t.vt.take_title_changed();
    t.vt.take_bell();
    scrollbar_update(t);
    invalidate(t);
    changed
}

fn process_ended(t: &mut Term) {
    // SAFETY: the session's own wait, process and pipe, each released once.
    unsafe {
        if let Some(wait) = t.wait.take() {
            let _ = UnregisterWait(wait);
        }
        if let Some(process) = t.process.take() {
            let _ = GetExitCodeProcess(process, &mut t.exit_code);
            let _ = CloseHandle(process);
        }
        if let Some(pipe) = t.in_write.take() {
            let _ = CloseHandle(pipe);
        }
    }
    t.exited = true;
    // The pseudoconsole flushes the program's last screen and closes; its end of file says the session is over.
    close_pc_async(t.pc.take());
}

unsafe extern "system" fn events_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_TERM_DATA => {
            // SAFETY: the reader posted a Box<Chunk> it gave up, and this is its only owner.
            let c = unsafe { Box::from_raw(lp.0 as *mut Chunk) };
            if let Some(t) = by_id(c.term)
                && work(&t, |t| feed(t, &c.data)) == Some(true)
            {
                notify();
            }
            LRESULT(0)
        }
        WM_TERM_EXIT => {
            let spawn = lp.0 as i32;
            let terms: Vec<TermRc> = with_reg(|r| r.terms.iter().map(|e| e.term.clone()).collect());
            for t in terms {
                work(&t, |t| {
                    if t.spawn == spawn && !t.exited {
                        process_ended(t);
                    }
                });
            }
            LRESULT(0)
        }
        WM_TERM_EOF => {
            let (id, spawn) = (wp.0 as TermId, lp.0 as i32);
            let Some(t) = by_id(id) else { return LRESULT(0) };
            let ended = work(&t, |t| {
                if t.spawn != spawn {
                    return false;
                }
                // The pseudoconsole can also end first (its host failed): the program goes with it.
                if !t.exited {
                    if let Some(process) = t.process {
                        // SAFETY: the session's own process.
                        unsafe {
                            let _ = TerminateProcess(process, 1);
                        }
                    }
                    process_ended(t);
                }
                t.running = false;
                // SAFETY: the session's own window and timer.
                unsafe {
                    let _ = KillTimer(Some(t.hwnd), TIMER_NUDGE);
                }
                let note = if t.exit_code == 0 {
                    "\r\n\x1b[0;2m[Session closed. Press Enter to reconnect.]\x1b[0m\r\n".to_string()
                } else {
                    format!("\r\n\x1b[0;2m[Session closed (exit code {}). Press Enter to reconnect.]\x1b[0m\r\n", t.exit_code)
                };
                feed(t, note.as_bytes());
                true
            });
            if ended == Some(true) {
                notify();
            }
            LRESULT(0)
        }
        // SAFETY: the default handling of a message this window does not take.
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

// MARK: - Starting the program

fn client_rect(hwnd: HWND) -> RECT {
    let mut rc = RECT::default();
    // SAFETY: a plain query; a stale handle leaves the rectangle empty.
    unsafe {
        let _ = GetClientRect(hwnd, &mut rc);
    }
    rc
}

fn size_cells(hwnd: HWND) -> (i32, i32) {
    let rc = client_rect(hwnd);
    let (cw, ch) = cell_size();
    // SAFETY: a plain query.
    let bar = unsafe { GetSystemMetrics(SM_CXVSCROLL) };
    let w = rc.right - rc.left - 2 * px(PAD) - bar;
    let h = rc.bottom - rc.top - 2 * px(PAD);
    let cols = if cw > 0 { w / cw } else { 80 };
    let rows = if ch > 0 { h / ch } else { 24 };
    (cols.max(20), rows.max(5))
}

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

fn target_of(t: &Term) -> TermTarget {
    TermTarget {
        key: t.key.clone(),
        group: t.group.clone(),
        label: t.label.clone(),
        user: t.user.clone(),
        host: t.host.clone(),
        port: t.port,
    }
}

fn spawn(t: &mut Term) -> Result<(), String> {
    if let Some(launch) = with_reg(|r| r.launcher.clone()) {
        return launch(&target_of(t));
    }
    // Tests never reach a server: this machine may hold a real saved connection.
    if cfg!(test) {
        return Err("Tests do not start ssh.exe.".into());
    }
    let Some(client) = find_program("ssh.exe") else {
        return Err("ssh.exe was not found. Install Git for Windows, or the OpenSSH Client under Settings \u{2192} System \u{2192} Optional features.".into());
    };
    let target = target_of(t);
    if let Some(problem) = target_problem(&target) {
        return Err(problem);
    }

    let (mut in_read, mut in_write, mut out_read, mut out_write) = (HANDLE::default(), HANDLE::default(), HANDLE::default(), HANDLE::default());
    // SAFETY: out pointers to locals; the handles are closed on every path below.
    unsafe {
        if CreatePipe(&mut in_read, &mut in_write, None, 0).is_err() {
            return Err("Could not create the pipes for the terminal.".into());
        }
        if CreatePipe(&mut out_read, &mut out_write, None, 0).is_err() {
            let _ = CloseHandle(in_read);
            let _ = CloseHandle(in_write);
            return Err("Could not create the pipes for the terminal.".into());
        }
    }
    let size = COORD { X: t.cols as i16, Y: t.rows as i16 };
    // SAFETY: the pipe ends are ours; the pseudoconsole holds its own copies, so ours close at once.
    let created = unsafe { CreatePseudoConsole(size, in_read, out_write, 0) };
    // SAFETY: as above.
    unsafe {
        let _ = CloseHandle(in_read);
        let _ = CloseHandle(out_write);
    }
    let pc = match created {
        Ok(pc) => pc,
        Err(e) => {
            // SAFETY: our pipe ends.
            unsafe {
                let _ = CloseHandle(in_write);
                let _ = CloseHandle(out_read);
            }
            return Err(format!("Could not create a pseudoconsole (0x{:08X}).", e.code().0 as u32));
        }
    };

    let mut attr_size = 0usize;
    // SAFETY: a size query with no list.
    unsafe {
        let _ = InitializeProcThreadAttributeList(None, 1, None, &mut attr_size);
    }
    let mut attr_buf = vec![0u64; attr_size.div_ceil(8).max(1)];
    let list = LPPROC_THREAD_ATTRIBUTE_LIST(attr_buf.as_mut_ptr().cast());
    let mut si = STARTUPINFOEXW::default();
    si.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
    si.lpAttributeList = list;
    // SAFETY: the list lives in attr_buf, of the size asked for; the attribute's value is the HPCON itself.
    let mut ok = unsafe {
        InitializeProcThreadAttributeList(Some(list), 1, None, &mut attr_size).is_ok()
            && UpdateProcThreadAttributePc(list, pc)
    };
    // ssh starts in the profile, where ~/.ssh is.
    let dir = profile_folder();
    let mut cmd = utf8_to_wide(&command_line(&client, &target));
    cmd.push(0);
    let mut wclient = utf8_to_wide(&client);
    wclient.push(0);
    let mut pi = PROCESS_INFORMATION::default();
    let mut create_error = 0u32;
    // SAFETY: every buffer passed lives for the call.
    unsafe {
        if ok {
            let created = CreateProcessW(
                PCWSTR(wclient.as_ptr()),
                Some(PWSTR(cmd.as_mut_ptr())),
                None,
                None,
                false,
                EXTENDED_STARTUPINFO_PRESENT,
                None,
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
    if !ok {
        // SAFETY: the pseudoconsole and pipe ends are ours.
        unsafe {
            ClosePseudoConsole(pc);
            let _ = CloseHandle(in_write);
            let _ = CloseHandle(out_read);
        }
        return Err(format!("Could not start ssh.exe (error {create_error})."));
    }
    // SAFETY: the thread handle is not needed.
    unsafe {
        let _ = CloseHandle(pi.hThread);
    }

    let spawn_id = with_reg(|r| {
        let s = r.next_spawn;
        r.next_spawn += 1;
        s
    });
    t.spawn = spawn_id;
    t.pc = Some(pc);
    t.in_write = Some(in_write);
    t.process = Some(pi.hProcess);
    t.running = true;
    t.exited = false;
    t.exit_code = 0;
    let (term, out) = (t.id, out_read.0 as usize);
    let started = std::thread::Builder::new().name("terminal reader".into()).spawn(move || reader_main(term, spawn_id, out));
    if started.is_err() {
        // SAFETY: the thread did not start, so the read end is still ours.
        unsafe {
            let _ = CloseHandle(out_read);
        }
    }
    let mut wait = HANDLE::default();
    // SAFETY: the callback only posts; its context is the run's number.
    let waiting = unsafe {
        RegisterWaitForSingleObject(&mut wait, pi.hProcess, Some(exited), Some(spawn_id as isize as *const _), INFINITE, WT_EXECUTEONLYONCE)
    };
    t.wait = waiting.is_ok().then_some(wait);
    // SAFETY: the session's own window.
    unsafe {
        SetTimer(Some(t.hwnd), TIMER_NUDGE, NUDGE_MS, None);
    }
    Ok(())
}

/// PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE takes the HPCON value itself, not a pointer to it.
#[allow(non_snake_case)]
unsafe fn UpdateProcThreadAttributePc(list: LPPROC_THREAD_ATTRIBUTE_LIST, pc: HPCON) -> bool {
    use windows::Win32::System::Threading::UpdateProcThreadAttribute;
    // SAFETY: the caller's list is initialized; the value is passed as the pointer-sized HPCON, as the API asks.
    unsafe {
        UpdateProcThreadAttribute(list, 0, PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize, Some(pc.0 as *const _), size_of::<HPCON>(), None, None).is_ok()
    }
}

// MARK: - Selection and the clipboard

fn line_base(t: &Term) -> i64 {
    t.vt.lines_pushed() as i64
}

/// The mark under a point of the window.
fn mark_at(t: &Term, x: i32, y: i32) -> Mark {
    let (cw, ch) = cell_size();
    let col = (x - px(PAD) + cw / 2) / cw.max(1);
    let row = ((y - px(PAD)) / ch.max(1)).clamp(0, t.rows - 1);
    Mark { line: line_base(t) + row as i64 - t.offset as i64, col: col.clamp(0, t.cols) }
}

fn selection_bounds(t: &Term) -> (Mark, Mark) {
    if mark_cmp(t.sel_a, t.sel_b).is_le() { (t.sel_a, t.sel_b) } else { (t.sel_b, t.sel_a) }
}

fn selected(t: &Term, line: i64, col: i32) -> bool {
    if !t.has_sel {
        return false;
    }
    let (from, to) = selection_bounds(t);
    let m = Mark { line, col };
    mark_cmp(m, from).is_ge() && mark_cmp(m, to).is_lt()
}

fn selection_text(t: &Term) -> Option<String> {
    if !t.has_sel {
        return None;
    }
    let (mut from, to) = selection_bounds(t);
    if from == to {
        return None;
    }
    let base = line_base(t);
    let (mut y0, y1, lo) = ((from.line - base) as i32, (to.line - base) as i32, -t.vt.scrollback());
    if y1 < lo {
        return None;
    }
    if y0 < lo {
        y0 = lo;
        from.col = 0;
    }
    Some(t.vt.text(y0, from.col, y1, to.col))
}

fn copy_selection(t: &Term) {
    if let Some(text) = selection_text(t).filter(|s| !s.is_empty()) {
        copy_to_clipboard(t.hwnd, &text);
    }
}

fn clipboard_text(owner: HWND) -> Option<String> {
    // SAFETY: the clipboard is opened, read while its data is locked, and closed.
    unsafe {
        OpenClipboard(Some(owner)).ok()?;
        let mut text = None;
        if let Ok(h) = GetClipboardData(CF_UNICODETEXT) {
            let mem = windows::Win32::Foundation::HGLOBAL(h.0);
            let p = GlobalLock(mem) as *const u16;
            if !p.is_null() {
                let mut len = 0usize;
                while *p.add(len) != 0 {
                    len += 1;
                }
                text = Some(wide_to_utf8(std::slice::from_raw_parts(p, len)));
                let _ = GlobalUnlock(mem);
            }
        }
        let _ = CloseClipboard();
        text
    }
}

fn paste(t: &mut Term) {
    if !t.running {
        return;
    }
    let Some(text) = clipboard_text(t.hwnd) else { return };
    // Lines end in a carriage return, as the Enter key sends them.
    let bracketed = t.vt.bracketed_paste();
    let mut s: Vec<u8> = Vec::with_capacity(text.len() + 12);
    if bracketed {
        s.extend_from_slice(b"\x1b[200~");
    }
    let b = text.as_bytes();
    for (i, &c) in b.iter().enumerate() {
        if c == b'\r' && b.get(i + 1) == Some(&b'\n') {
            continue;
        }
        // A pasted escape could end bracketed paste early.
        if c == 0x1B {
            continue;
        }
        s.push(if c == b'\n' { b'\r' } else { c });
    }
    if bracketed {
        s.extend_from_slice(b"\x1b[201~");
    }
    t.offset = 0;
    term_write(t, &s);
}

fn select_all(t: &mut Term) {
    t.has_sel = true;
    t.sel_a = Mark { line: line_base(t) - t.vt.scrollback() as i64, col: 0 };
    t.sel_b = Mark { line: line_base(t) + t.rows as i64 - 1, col: t.cols };
    invalidate(t);
}

/// Double-click: the run of non-blank characters under the mouse.
fn select_word(t: &mut Term, m: Mark) {
    let y = (m.line - line_base(t)) as i32;
    let Some(row) = t.vt.line(y) else { return };
    let width = row.len() as i32;
    if m.col >= width {
        return;
    }
    let col = m.col as usize;
    if row[col].ch == u32::from(b' ') {
        return;
    }
    let (mut a, mut b) = (col, col);
    while a > 0 && row[a - 1].ch != u32::from(b' ') {
        a -= 1;
    }
    while b < row.len() && row[b].ch != u32::from(b' ') {
        b += 1;
    }
    t.has_sel = true;
    t.sel_a = Mark { line: m.line, col: a as i32 };
    t.sel_b = Mark { line: m.line, col: b as i32 };
    invalidate(t);
}

// MARK: - Painting

struct Run {
    dc: HDC,
    x: i32,
    y: i32,
    fg: u32,
    bg: u32,
    attr: u16,
    text: Vec<u16>,
    dx: Vec<i32>,
    cells: i32,
}

fn run_flush(r: &mut Run) {
    if r.cells == 0 {
        return;
    }
    let (cw, ch) = cell_size();
    let bx = RECT { left: r.x, top: r.y, right: r.x + r.cells * cw, bottom: r.y + ch };
    let style = usize::from(r.attr & VT_BOLD != 0) | if r.attr & VT_ITALIC != 0 { 2 } else { 0 };
    // SAFETY: drawing on the paint's memory DC with this module's fonts; the pen is deleted after use.
    unsafe {
        SetBkColor(r.dc, COLORREF(r.bg));
        SetTextColor(r.dc, COLORREF(r.fg));
        SelectObject(r.dc, HGDIOBJ(font(style).0));
        let _ = ExtTextOutW(r.dc, r.x, r.y, ETO_OPAQUE | ETO_CLIPPED, Some(&bx), PCWSTR(r.text.as_ptr()), r.text.len() as u32, Some(r.dx.as_ptr()));
        if r.attr & (VT_UNDERLINE | VT_STRIKE) != 0 {
            let pen = CreatePen(PS_SOLID, px(1).max(1), COLORREF(r.fg));
            let old = SelectObject(r.dc, HGDIOBJ(pen.0));
            if r.attr & VT_UNDERLINE != 0 {
                let _ = MoveToEx(r.dc, bx.left, bx.bottom - px(2), None);
                let _ = LineTo(r.dc, bx.right, bx.bottom - px(2));
            }
            if r.attr & VT_STRIKE != 0 {
                let mid = (bx.top + bx.bottom) / 2;
                let _ = MoveToEx(r.dc, bx.left, mid, None);
                let _ = LineTo(r.dc, bx.right, mid);
            }
            SelectObject(r.dc, old);
            let _ = DeleteObject(HGDIOBJ(pen.0));
        }
    }
    r.x = bx.right;
    r.text.clear();
    r.dx.clear();
    r.cells = 0;
}

fn paint(t: &Term, target: HDC) {
    let rc = client_rect(t.hwnd);
    let (cw, ch) = cell_size();
    let t_theme = theme();
    // SAFETY: a memory DC and bitmap of this paint, selected out and deleted at the end.
    unsafe {
        let dc = CreateCompatibleDC(Some(target));
        let bmp = CreateCompatibleBitmap(target, rc.right.max(1), rc.bottom.max(1));
        let old_bmp = SelectObject(dc, HGDIOBJ(bmp.0));
        let old_font = SelectObject(dc, HGDIOBJ(font(0).0));
        let background = term_background();
        let bg = CreateSolidBrush(COLORREF(background));
        FillRect(dc, &rc, bg);
        let _ = DeleteObject(HGDIOBJ(bg.0));
        SetBkMode(dc, OPAQUE);

        let focused = has_focus(t);
        let (cx, cy, cursor_visible) = t.vt.cursor();
        let base = line_base(t);
        let sel_bg = blend(t_theme.accent, background, 0.35);
        let sel_fg = term_foreground();
        for r in 0..t.rows {
            let y = r - t.offset;
            let line = t.vt.line(y);
            let width = line.map_or(0, |l| l.len() as i32);
            let mut run = Run { dc, x: px(PAD), y: px(PAD) + r * ch, fg: 0, bg: 0, attr: 0, text: Vec::new(), dx: Vec::new(), cells: 0 };
            for x in 0..t.cols {
                let c = match line {
                    Some(l) if x < width => l[x as usize],
                    _ => VtCell { ch: u32::from(b' '), ..Default::default() },
                };
                if c.attr & VT_WIDE_TAIL != 0 {
                    continue;
                }
                let span = if c.attr & VT_WIDE != 0 && x + 1 < t.cols { 2 } else { 1 };
                let mut fg = resolve(c.fg, true, c.attr & VT_BOLD != 0);
                let mut bgc = resolve(c.bg, false, false);
                if c.attr & VT_INVERSE != 0 {
                    std::mem::swap(&mut fg, &mut bgc);
                }
                if c.attr & VT_DIM != 0 {
                    fg = blend(fg, bgc, 0.6);
                }
                if c.attr & VT_HIDDEN != 0 {
                    fg = bgc;
                }
                if selected(t, base + y as i64, x) {
                    bgc = sel_bg;
                    fg = sel_fg;
                }
                let at_cursor = cursor_visible && t.offset == 0 && y == cy && x == cx && t.running;
                if at_cursor && focused {
                    bgc = t_theme.accent;
                    fg = background;
                }
                let attr = c.attr & (VT_BOLD | VT_ITALIC | VT_UNDERLINE | VT_STRIKE);
                if run.cells > 0 && (fg != run.fg || bgc != run.bg || attr != run.attr || run.text.len() + 2 >= RUN_MAX) {
                    run_flush(&mut run);
                }
                run.fg = fg;
                run.bg = bgc;
                run.attr = attr;
                let chr = if c.ch != 0 { c.ch } else { u32::from(b' ') };
                if chr >= 0x10000 {
                    run.text.push((0xD800 + ((chr - 0x10000) >> 10)) as u16);
                    run.dx.push(span * cw);
                    run.text.push((0xDC00 + ((chr - 0x10000) & 0x3FF)) as u16);
                    run.dx.push(0);
                } else {
                    run.text.push(chr as u16);
                    run.dx.push(span * cw);
                }
                run.cells += span;
            }
            run_flush(&mut run);
        }
        // Unfocused, the cursor is an outline.
        if cursor_visible && t.offset == 0 && t.running && !focused && cy < t.rows {
            let c = RECT { left: px(PAD) + cx * cw, top: px(PAD) + cy * ch, right: px(PAD) + (cx + 1) * cw, bottom: px(PAD) + (cy + 1) * ch };
            let b = CreateSolidBrush(COLORREF(t_theme.accent));
            FrameRect(dc, &c, b);
            let _ = DeleteObject(HGDIOBJ(b.0));
        }
        let _ = BitBlt(target, 0, 0, rc.right, rc.bottom, Some(dc), 0, 0, SRCCOPY);
        SelectObject(dc, old_font);
        SelectObject(dc, old_bmp);
        let _ = DeleteObject(HGDIOBJ(bmp.0));
        let _ = DeleteDC(dc);
    }
}

fn scrollbar_update(t: &Term) {
    let sb = t.vt.scrollback();
    let si = SCROLLINFO {
        cbSize: size_of::<SCROLLINFO>() as u32,
        fMask: SIF_ALL | SIF_DISABLENOSCROLL,
        nMin: 0,
        nMax: sb + t.rows - 1,
        nPage: t.rows as u32,
        nPos: sb - t.offset,
        nTrackPos: 0,
    };
    // SAFETY: the session's own window.
    unsafe {
        SetScrollInfo(t.hwnd, SB_VERT, &si, true);
    }
}

fn scroll_view(t: &mut Term, offset: i32) {
    let offset = offset.clamp(0, t.vt.scrollback());
    if offset == t.offset {
        return;
    }
    t.offset = offset;
    scrollbar_update(t);
    invalidate(t);
}

fn resize_to_window(t: &mut Term) {
    let (cols, rows) = size_cells(t.hwnd);
    if cols == t.cols && rows == t.rows {
        return;
    }
    t.cols = cols;
    t.rows = rows;
    t.vt.resize(cols, rows);
    if let Some(pc) = t.pc
        && t.running
    {
        // SAFETY: the session's own pseudoconsole.
        unsafe {
            let _ = ResizePseudoConsole(pc, COORD { X: cols as i16, Y: rows as i16 });
        }
    }
    if t.offset > t.vt.scrollback() {
        t.offset = t.vt.scrollback();
    }
    scrollbar_update(t);
    invalidate(t);
}

// MARK: - Keys

fn key_pressed(vk: u16) -> bool {
    // SAFETY: a plain query.
    unsafe { GetKeyState(vk as i32) < 0 }
}

/// xterm's modifier parameter: 1 + Shift + 2·Alt + 4·Ctrl.
fn modifiers(shift: bool, alt: bool, ctrl: bool) -> i32 {
    1 + i32::from(shift) + 2 * i32::from(alt) + 4 * i32::from(ctrl)
}

fn send_keys(t: &mut Term, z: &[u8]) {
    t.offset = 0;
    selection_clear(t);
    scrollbar_update(t);
    term_write(t, z);
}

/// Drops the character message a handled key produced, so it is not sent twice.
fn eat_char(hwnd: HWND) {
    let mut m = MSG::default();
    // SAFETY: removing this window's own pending messages.
    unsafe {
        while PeekMessageW(&mut m, Some(hwnd), WM_CHAR, WM_DEADCHAR, PM_REMOVE).as_bool() {}
        while PeekMessageW(&mut m, Some(hwnd), WM_SYSCHAR, WM_SYSDEADCHAR, PM_REMOVE).as_bool() {}
    }
}

/// What a key asks for once the session is no longer being worked on.
enum After {
    Cycle(bool),
    Reconnect,
}

fn key_down(t: &mut Term, vk: u16, alt: bool) -> (bool, Option<After>) {
    let (shift, ctrl) = (key_pressed(VK_SHIFT.0), key_pressed(VK_CONTROL.0));
    let (c, v) = (u16::from(b'C'), u16::from(b'V'));
    // The terminal's own shortcuts.
    if ctrl && shift && vk == c {
        copy_selection(t);
        eat_char(t.hwnd);
        return (true, None);
    }
    if ctrl && shift && vk == v {
        paste(t);
        eat_char(t.hwnd);
        return (true, None);
    }
    if ctrl && !shift && vk == c && t.has_sel {
        copy_selection(t);
        selection_clear(t);
        eat_char(t.hwnd);
        return (true, None);
    }
    if shift && vk == VK_INSERT.0 {
        paste(t);
        return (true, None);
    }
    if ctrl && vk == VK_INSERT.0 {
        copy_selection(t);
        return (true, None);
    }
    if ctrl && vk == VK_TAB.0 {
        eat_char(t.hwnd);
        return (true, Some(After::Cycle(shift)));
    }
    if shift && !ctrl && (vk == VK_PRIOR.0 || vk == VK_NEXT.0) {
        let step = if vk == VK_PRIOR.0 { 1 } else { -1 } * (t.rows - 1);
        scroll_view(t, t.offset + step);
        return (true, None);
    }
    if !t.running {
        if vk == VK_RETURN.0 {
            eat_char(t.hwnd);
            return (true, Some(After::Reconnect));
        }
        return (false, None);
    }
    let m = modifiers(shift, alt, ctrl);
    let app = t.vt.app_cursor();
    let arrows = b"ABCD"; // up, down, right, left
    let arrow = [VK_UP.0, VK_DOWN.0, VK_RIGHT.0, VK_LEFT.0].iter().position(|&k| k == vk);
    let seq: String = if let Some(a) = arrow {
        let ch = arrows[a] as char;
        if m > 1 {
            format!("\x1b[1;{m}{ch}")
        } else if app {
            format!("\x1bO{ch}")
        } else {
            format!("\x1b[{ch}")
        }
    } else if vk == VK_HOME.0 || vk == VK_END.0 {
        let f = if vk == VK_HOME.0 { 'H' } else { 'F' };
        if m > 1 {
            format!("\x1b[1;{m}{f}")
        } else if app {
            format!("\x1bO{f}")
        } else {
            format!("\x1b[{f}")
        }
    } else if [VK_INSERT.0, VK_DELETE.0, VK_PRIOR.0, VK_NEXT.0].contains(&vk) {
        let n = if vk == VK_INSERT.0 {
            2
        } else if vk == VK_DELETE.0 {
            3
        } else if vk == VK_PRIOR.0 {
            5
        } else {
            6
        };
        if m > 1 { format!("\x1b[{n};{m}~") } else { format!("\x1b[{n}~") }
    } else if (VK_F1.0..=VK_F12.0).contains(&vk) {
        const CODES: [i32; 12] = [0, 0, 0, 0, 15, 17, 18, 19, 20, 21, 23, 24];
        let i = (vk - VK_F1.0) as usize;
        if i < 4 {
            let ch = b"PQRS"[i] as char;
            if m > 1 { format!("\x1b[1;{m}{ch}") } else { format!("\x1bO{ch}") }
        } else if m > 1 {
            format!("\x1b[{};{m}~", CODES[i])
        } else {
            format!("\x1b[{}~", CODES[i])
        }
    } else if vk == VK_BACK.0 {
        let mut s: Vec<u8> = Vec::new();
        if alt {
            s.push(0x1B);
        }
        s.push(if ctrl { 0x08 } else { 0x7F });
        send_keys(t, &s);
        eat_char(t.hwnd);
        return (true, None);
    } else if vk == VK_TAB.0 && shift {
        send_keys(t, b"\x1b[Z");
        eat_char(t.hwnd);
        return (true, None);
    } else if ctrl && (vk == VK_SPACE.0 || vk == u16::from(b'2')) {
        t.offset = 0;
        term_write(t, b"\0");
        eat_char(t.hwnd);
        return (true, None);
    } else {
        String::new()
    };
    if seq.is_empty() {
        return (false, None);
    }
    send_keys(t, seq.as_bytes());
    eat_char(t.hwnd);
    (true, None)
}

fn char_typed(t: &mut Term, c: u16, alt: bool) {
    if !t.running {
        return;
    }
    if (0xD800..=0xDBFF).contains(&c) {
        t.high_surrogate = c;
        return;
    }
    let units: Vec<u16> = if (0xDC00..=0xDFFF).contains(&c) {
        if t.high_surrogate == 0 {
            return;
        }
        vec![t.high_surrogate, c]
    } else {
        vec![c]
    };
    t.high_surrogate = 0;
    // Escape and Return go as their keys once ConPTY asks for Win32 input records; with Alt they keep the ESC prefix.
    let out = if alt { None } else { t.vt.key_record(u32::from(c)) };
    let out = out.unwrap_or_else(|| {
        let u = String::from_utf16_lossy(&units);
        if alt { format!("\x1b{u}") } else { u }
    });
    send_keys(t, out.as_bytes());
}

// MARK: - The window

fn context_menu(t: &TermRc, hwnd: HWND, pt: POINT) {
    let Some((has_text, can_paste, has_scrollback)) = work(t, |t| {
        let sel = selection_text(t).is_some_and(|s| !s.is_empty());
        // SAFETY: a plain query.
        let clip = unsafe { IsClipboardFormatAvailable(CF_UNICODETEXT) }.is_ok();
        (sel, t.running && clip, t.vt.scrollback() > 0)
    }) else {
        return;
    };
    let gray = |on: bool| if on { MF_STRING } else { MF_STRING | MF_GRAYED };
    // SAFETY: a popup menu of this call's own, tracked and destroyed here; no session is borrowed while it runs.
    let chosen = unsafe {
        let Ok(menu) = CreatePopupMenu() else { return };
        let _ = AppendMenuW(menu, gray(has_text), MENU_COPY, w!("Copy\tCtrl+Shift+C"));
        let _ = AppendMenuW(menu, gray(can_paste), MENU_PASTE, w!("Paste\tCtrl+Shift+V"));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(menu, MF_STRING, MENU_SELECT_ALL, w!("Select all"));
        let _ = AppendMenuW(menu, gray(has_scrollback), MENU_CLEAR, w!("Clear scrollback"));
        let chosen = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_LEFTALIGN | TPM_TOPALIGN, pt.x, pt.y, None, hwnd, None);
        let _ = DestroyMenu(menu);
        chosen.0 as usize
    };
    work(t, |t| match chosen {
        MENU_COPY => copy_selection(t),
        MENU_PASTE => paste(t),
        MENU_SELECT_ALL => select_all(t),
        MENU_CLEAR => {
            t.vt.clear_scrollback();
            t.offset = 0;
            selection_clear(t);
            scrollbar_update(t);
            invalidate(t);
        }
        _ => {}
    });
}

fn lparam_point(lp: LPARAM) -> (i32, i32) {
    ((lp.0 & 0xFFFF) as u16 as i16 as i32, ((lp.0 >> 16) & 0xFFFF) as u16 as i16 as i32)
}

fn run_after(id: TermId, after: Option<After>) {
    match after {
        Some(After::Cycle(reverse)) => cycle(id, reverse),
        Some(After::Reconnect) => {
            if let Err(error) = reconnect(id)
                && let Some(t) = by_id(id)
            {
                let line = format!("\r\n{error}\r\n");
                if work(&t, |t| feed(t, line.as_bytes())) == Some(true) {
                    notify();
                }
            }
        }
        None => {}
    }
}

unsafe extern "system" fn term_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // SAFETY: the default handling, for every message the session does not take.
    let default = || unsafe { DefWindowProcW(hwnd, msg, wp, lp) };
    if msg == WM_NCCREATE {
        // SAFETY: for WM_NCCREATE, lp points at the CREATESTRUCTW whose parameter is the session's id.
        unsafe {
            let cs = &*(lp.0 as *const CREATESTRUCTW);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
        }
        return default();
    }
    // SAFETY: a plain query of this window's own data.
    let id = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as TermId;
    // The window is sized before the session joins the registry.
    let Some(t) = by_id(id) else { return default() };
    let later = |what: usize| {
        // SAFETY: posting to this window itself.
        unsafe {
            let _ = PostMessageW(Some(hwnd), WM_TERM_LATER, WPARAM(what), LPARAM(0));
        }
    };
    match msg {
        WM_PAINT => {
            let resized = fonts_update();
            let mut ps = PAINTSTRUCT::default();
            // SAFETY: WM_PAINT's own BeginPaint/EndPaint pair.
            let dc = unsafe { BeginPaint(hwnd, &mut ps) };
            let painted = work(&t, |t| {
                if resized {
                    resize_to_window(t);
                }
                paint(t, dc);
            });
            // SAFETY: as above.
            unsafe {
                let _ = EndPaint(hwnd, &ps);
            }
            if painted.is_none() {
                later(WM_PAINT as usize);
            }
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_SIZE => {
            if work(&t, resize_to_window).is_none() {
                later(WM_SIZE as usize);
            }
            LRESULT(0)
        }
        WM_SETFOCUS | WM_KILLFOCUS => {
            if work(&t, |t| {
                report_focus(t);
                invalidate(t);
            })
            .is_none()
            {
                later(WM_SETFOCUS as usize);
            }
            LRESULT(0)
        }
        WM_TERM_LATER => {
            work(&t, |t| match wp.0 as u32 {
                WM_SIZE => resize_to_window(t),
                WM_SETFOCUS => {
                    report_focus(t);
                    invalidate(t);
                }
                _ => invalidate(t),
            });
            LRESULT(0)
        }
        WM_TIMER => {
            // Windows' ssh.exe only gets on with its output and its exit once its console input wakes it, and nothing
            // does while the keyboard is idle: a key-up of no key, as a Win32 input record, wakes it without reaching
            // the server.
            if wp.0 == TIMER_NUDGE {
                work(&t, |t| {
                    if t.running && t.in_write.is_some() && t.vt.win32_input() {
                        term_write(t, b"\x1b[0;0;0;0;0;1_");
                    }
                });
            }
            LRESULT(0)
        }
        WM_GETDLGCODE => LRESULT((DLGC_WANTALLKEYS | DLGC_WANTCHARS | DLGC_WANTARROWS | DLGC_WANTTAB) as isize),
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            let alt = msg == WM_SYSKEYDOWN;
            // Alt+F4 still closes the app; Alt with a key is the key after ESC, as terminals send Meta.
            if alt && wp.0 as u16 == VK_F4.0 {
                return default();
            }
            let (handled, after) = work(&t, |t| key_down(t, wp.0 as u16, alt)).unwrap_or((false, None));
            run_after(id, after);
            if handled { LRESULT(0) } else { default() }
        }
        WM_CHAR => {
            // Backspace was sent as DEL when the key went down.
            if wp.0 != 0x08 {
                work(&t, |t| char_typed(t, wp.0 as u16, false));
            }
            LRESULT(0)
        }
        WM_SYSCHAR => {
            // Alt+Space opens the window menu.
            if wp.0 as u16 == VK_SPACE.0 {
                return default();
            }
            work(&t, |t| char_typed(t, wp.0 as u16, true));
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let notches = ((wp.0 >> 16) as u16 as i16 as i32) / 120;
            if notches != 0 {
                work(&t, |t| {
                    if t.vt.alt_screen() && t.running {
                        // Full-screen programs (less, vim, htop) have no scrollback: the wheel moves them with the
                        // arrow keys.
                        let app = t.vt.app_cursor();
                        let key: &[u8] = match (notches > 0, app) {
                            (true, true) => b"\x1bOA",
                            (true, false) => b"\x1b[A",
                            (false, true) => b"\x1bOB",
                            (false, false) => b"\x1b[B",
                        };
                        for _ in 0..3 * notches.abs() {
                            term_write(t, key);
                        }
                    } else {
                        scroll_view(t, t.offset + notches * 3);
                    }
                });
            }
            LRESULT(0)
        }
        WM_VSCROLL => {
            let mut si = SCROLLINFO { cbSize: size_of::<SCROLLINFO>() as u32, fMask: SIF_ALL, ..Default::default() };
            // SAFETY: this window's own scrollbar.
            unsafe {
                let _ = GetScrollInfo(hwnd, SB_VERT, &mut si);
            }
            work(&t, |t| {
                let sb = t.vt.scrollback();
                let mut pos = si.nPos;
                match windows::Win32::UI::WindowsAndMessaging::SCROLLBAR_COMMAND((wp.0 & 0xFFFF) as i32) {
                    SB_LINEUP => pos -= 1,
                    SB_LINEDOWN => pos += 1,
                    SB_PAGEUP => pos -= t.rows,
                    SB_PAGEDOWN => pos += t.rows,
                    SB_THUMBTRACK | SB_THUMBPOSITION => pos = si.nTrackPos,
                    SB_TOP => pos = 0,
                    SB_BOTTOM => pos = sb,
                    _ => {}
                }
                scroll_view(t, sb - pos);
            });
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            // SAFETY: this window takes the keyboard and the mouse before the session is worked on.
            unsafe {
                let _ = SetFocus(Some(hwnd));
                SetCapture(hwnd);
            }
            let (x, y) = lparam_point(lp);
            work(&t, |t| {
                let m = mark_at(t, x, y);
                t.selecting = true;
                t.has_sel = false;
                t.sel_a = m;
                t.sel_b = m;
                invalidate(t);
            });
            LRESULT(0)
        }
        WM_LBUTTONDBLCLK => {
            // SAFETY: as above.
            unsafe {
                let _ = SetFocus(Some(hwnd));
            }
            let (x, y) = lparam_point(lp);
            work(&t, |t| {
                let m = mark_at(t, x, y);
                select_word(t, m);
            });
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let (x, y) = lparam_point(lp);
            let rc = client_rect(hwnd);
            work(&t, |t| {
                if t.selecting {
                    // Dragging past the top or bottom scrolls the view along.
                    if y < 0 {
                        scroll_view(t, t.offset + 1);
                    } else if y > rc.bottom {
                        scroll_view(t, t.offset - 1);
                    }
                    t.sel_b = mark_at(t, x, y);
                    t.has_sel = t.sel_a != t.sel_b;
                    invalidate(t);
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let was = work(&t, |t| std::mem::replace(&mut t.selecting, false)).unwrap_or(false);
            if was {
                // SAFETY: releasing this window's own capture.
                unsafe {
                    let _ = ReleaseCapture();
                }
            }
            LRESULT(0)
        }
        WM_CAPTURECHANGED => {
            work(&t, |t| t.selecting = false);
            LRESULT(0)
        }
        WM_RBUTTONUP => {
            let (x, y) = lparam_point(lp);
            let mut pt = POINT { x, y };
            // SAFETY: a plain conversion for this window.
            unsafe {
                let _ = client_to_screen(hwnd, &mut pt);
            }
            context_menu(&t, hwnd, pt);
            LRESULT(0)
        }
        WM_SETCURSOR => {
            if (lp.0 & 0xFFFF) as u32 == HTCLIENT {
                // SAFETY: the system's I-beam cursor.
                unsafe {
                    SetCursor(LoadCursorW(None, IDC_IBEAM).ok());
                }
                return LRESULT(1);
            }
            default()
        }
        _ => default(),
    }
}

fn register_classes() {
    if EVENTS.load(Ordering::Relaxed) != 0 {
        return;
    }
    // SAFETY: registering this module's classes and its message-only window, once.
    unsafe {
        let Ok(instance) = GetModuleHandleW(None) else { return };
        let wc = WNDCLASSW {
            style: CS_DBLCLKS,
            lpfnWndProc: Some(term_proc),
            hInstance: instance.into(),
            lpszClassName: TERM_CLASS,
            hCursor: LoadCursorW(None, IDC_IBEAM).unwrap_or_default(),
            ..Default::default()
        };
        RegisterClassW(&wc);
        let ec = WNDCLASSW {
            lpfnWndProc: Some(events_proc),
            hInstance: instance.into(),
            lpszClassName: w!("BriareusTerminalEvents"),
            ..Default::default()
        };
        RegisterClassW(&ec);
        if let Ok(events) = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("BriareusTerminalEvents"),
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
        ) {
            EVENTS.store(events.0 as usize, Ordering::Relaxed);
        }
        // The remote shell is told what this terminal understands.
        let _ = SetEnvironmentVariableW(w!("TERM"), w!("xterm-256color"));
    }
}

/// Whether a window is one of the terminals, so app-wide shortcuts leave its keys alone (C `term_is_window`).
pub fn is_window(hwnd: HWND) -> bool {
    if hwnd.is_invalid() {
        return false;
    }
    let mut name = [0u16; 64];
    // SAFETY: the buffer is valid for its length; a stale handle yields 0.
    let n = unsafe { GetClassNameW(hwnd, &mut name) }.max(0) as usize;
    String::from_utf16_lossy(&name[..n]) == TERM_CLASS_NAME
}

// MARK: - Sessions

fn destroy_window(hwnd: HWND) {
    if hwnd.is_invalid() {
        return;
    }
    // SAFETY: the session's own window, destroyed once.
    unsafe {
        let _ = DestroyWindow(hwnd);
    }
}

/// Starts a session in a terminal window, a hidden child of `parent`, and makes it the active one; the error when the
/// client could not start (C `term_open`).
pub fn open(parent: HWND, target: &TermTarget) -> Result<TermId, String> {
    if let Some(problem) = target_problem(target) {
        return Err(problem);
    }
    register_classes();
    fonts_update();
    let id = with_reg(|r| {
        let id = r.next_id;
        r.next_id += 1;
        id
    });
    let label = if target.label.is_empty() { target.host.clone() } else { target.label.clone() };
    // SAFETY: a child window of this module's class; its id is its creation parameter.
    let hwnd = unsafe {
        let instance = GetModuleHandleW(None).ok();
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            TERM_CLASS,
            w!(""),
            WS_CHILD | WS_VSCROLL | WS_CLIPSIBLINGS,
            0,
            0,
            10,
            10,
            Some(parent),
            None,
            instance.map(Into::into),
            Some(id as isize as *const _),
        )
    }
    .map_err(|e| format!("Could not create the terminal window ({}).", e.message()))?;
    theme_apply_control(hwnd);
    // The first size is the parent's, near enough; the screen places the window exactly once it lays out.
    let pr = client_rect(parent);
    // SAFETY: the window just created.
    unsafe {
        let _ = SetWindowPos(hwnd, None, 0, 0, pr.right - pr.left, pr.bottom - pr.top - px(100), SWP_NOZORDER | SWP_NOACTIVATE);
    }
    let (cols, rows) = size_cells(hwnd);
    let mut term = Term {
        id,
        spawn: 0,
        key: target.key.clone(),
        group: target.group.clone(),
        label,
        user: target.user.clone(),
        host: target.host.clone(),
        target: format!("{}@{}:{}", target.user, target.host, target.port),
        port: target.port,
        hwnd,
        vt: Vt::new(cols, rows, SCROLLBACK),
        cols,
        rows,
        pc: None,
        in_write: None,
        process: None,
        wait: None,
        running: false,
        exited: false,
        exit_code: 0,
        offset: 0,
        selecting: false,
        has_sel: false,
        cycle_all: false,
        sel_a: Mark::default(),
        sel_b: Mark::default(),
        high_surrogate: 0,
    };
    if let Err(error) = spawn(&mut term) {
        destroy_window(hwnd);
        return Err(error);
    }
    scrollbar_update(&term);
    with_reg(|r| {
        r.terms.push(Entry { id, hwnd, term: Rc::new(RefCell::new(term)) });
        r.active = Some(id);
    });
    notify();
    Ok(id)
}

/// Starts the program again in the same window, after it ended (C `term_reconnect`).
pub fn reconnect(id: TermId) -> Result<(), String> {
    let Some(t) = by_id(id) else { return Ok(()) };
    let result = work(&t, |t| {
        if t.running {
            return Ok(false);
        }
        spawn(t)?;
        let note = format!("\x1b[0;2m[Connecting to {}\u{2026}]\x1b[0m\r\n", t.target);
        feed(t, note.as_bytes());
        Ok(true)
    })
    .unwrap_or(Ok(false));
    match result {
        Ok(true) => {
            notify();
            Ok(())
        }
        Ok(false) => Ok(()),
        Err(e) => Err(e),
    }
}

fn stop(t: &mut Term) {
    // SAFETY: the session's own wait, process and pipe, each released once.
    unsafe {
        if let Some(wait) = t.wait.take() {
            let _ = UnregisterWaitEx(wait, Some(INVALID_HANDLE_VALUE));
        }
        if let Some(process) = t.process.take() {
            let _ = TerminateProcess(process, 1);
            let _ = CloseHandle(process);
        }
        if let Some(pipe) = t.in_write.take() {
            let _ = CloseHandle(pipe);
        }
    }
    close_pc_async(t.pc.take());
    t.running = false;
}

/// Ends the session's program and frees it (C `term_close`).
pub fn close(id: TermId) {
    let removed = with_reg(|r| {
        let i = r.terms.iter().position(|e| e.id == id)?;
        let e = r.terms.remove(i);
        if r.active == Some(id) {
            r.active = if r.terms.is_empty() { None } else { Some(r.terms[i.min(r.terms.len() - 1)].id) };
        }
        Some(e)
    });
    let Some(e) = removed else { return };
    if let Ok(mut term) = e.term.try_borrow_mut() {
        stop(&mut term);
    }
    destroy_window(e.hwnd);
    notify();
}

/// Ends every session, as the app quits (C `term_shutdown`).
pub fn shutdown() {
    let terms = with_reg(|r| {
        r.active = None;
        std::mem::take(&mut r.terms)
    });
    for e in terms {
        if let Ok(mut term) = e.term.try_borrow_mut() {
            stop(&mut term);
        }
    }
}

/// C `term_count`.
pub fn count() -> usize {
    with_reg(|r| r.terms.len())
}
/// C `term_at`.
pub fn at(index: usize) -> Option<TermId> {
    with_reg(|r| r.terms.get(index).map(|e| e.id))
}
fn ids() -> Vec<TermId> {
    with_reg(|r| r.terms.iter().map(|e| e.id).collect())
}
/// The first session open to a server (C `term_find`).
pub fn find(key: &str) -> Option<TermId> {
    ids().into_iter().find(|&id| self::key(id) == key)
}
/// How many sessions are open to a server (C `term_count_for`).
pub fn count_for(key: &str) -> usize {
    ids().into_iter().filter(|&id| self::key(id) == key).count()
}
/// C `term_active`.
pub fn active() -> Option<TermId> {
    with_reg(|r| r.active)
}
/// C `term_set_active`.
pub fn set_active(id: Option<TermId>) {
    if with_reg(|r| std::mem::replace(&mut r.active, id)) == id {
        return;
    }
    notify();
}

/// C `term_group`.
pub fn group(id: TermId) -> String {
    read(id, |t| t.group.clone()).unwrap_or_default()
}
/// C `term_key`.
pub fn key(id: TermId) -> String {
    read(id, |t| t.key.clone()).unwrap_or_default()
}
/// C `term_label`.
pub fn label(id: TermId) -> String {
    read(id, |t| t.label.clone()).unwrap_or_default()
}
/// user@host:port (C `term_target`).
pub fn target(id: TermId) -> String {
    read(id, |t| t.target.clone()).unwrap_or_default()
}
/// What the session connects to (C `term_get_target`).
pub fn get_target(id: TermId) -> Option<TermTarget> {
    read(id, target_of)
}
/// The title the remote shell set (C `term_title`).
pub fn title(id: TermId) -> Option<String> {
    // Until the remote shell names the window, ConPTY titles it with the client's path.
    read(id, |t| t.vt.title().filter(|title| !title.ends_with("ssh.exe")).map(str::to_string)).flatten()
}
/// True while the program runs; false once it ended (C `term_running`).
pub fn running(id: TermId) -> bool {
    read(id, |t| t.running).unwrap_or(false)
}
/// C `term_hwnd`.
pub fn hwnd(id: TermId) -> HWND {
    with_reg(|r| r.terms.iter().find(|e| e.id == id).map(|e| e.hwnd)).unwrap_or_default()
}

/// Shows the window over `rc` (the parent's client coordinates) or hides it (C `term_place`).
pub fn place(id: TermId, rc: Option<&RECT>, shown: bool) {
    let hwnd = hwnd(id);
    if hwnd.is_invalid() {
        return;
    }
    // SAFETY: the session's own window; no session is borrowed while these send their messages.
    unsafe {
        if shown && let Some(rc) = rc {
            let mut now = RECT::default();
            let _ = GetWindowRect(hwnd, &mut now);
            let mut pts = [POINT { x: now.left, y: now.top }, POINT { x: now.right, y: now.bottom }];
            MapWindowPoints(None, GetParent(hwnd).ok(), &mut pts);
            let now = RECT { left: pts[0].x, top: pts[0].y, right: pts[1].x, bottom: pts[1].y };
            if now != *rc {
                let _ = SetWindowPos(hwnd, Some(HWND_TOP), rc.left, rc.top, rc.right - rc.left, rc.bottom - rc.top, SWP_NOACTIVATE);
            }
        }
        if shown != IsWindowVisible(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, if shown { SW_SHOWNA } else { SW_HIDE });
        }
    }
}

/// C `term_focus`.
pub fn focus(id: TermId) {
    let hwnd = hwnd(id);
    // SAFETY: the session's own window.
    unsafe {
        if !hwnd.is_invalid() && IsWindowVisible(hwnd).as_bool() {
            let _ = SetFocus(Some(hwnd));
        }
    }
}

/// Ctrl+Tab spans all projects only while hosted by the global page (C `term_cycle_all`).
pub fn cycle_all(id: TermId, all: bool) {
    if let Some(t) = by_id(id) {
        work(&t, |t| t.cycle_all = all);
    }
}

/// C `term_cycle`.
pub fn cycle(id: TermId, reverse: bool) {
    let all = ids();
    let Some(i) = all.iter().position(|&x| x == id) else { return };
    let (cycle_all, group) = (read(id, |t| t.cycle_all).unwrap_or(false), group(id));
    let n = all.len();
    for step in 1..n {
        let next = all[(i + if reverse { n - step } else { step }) % n];
        if cycle_all || self::group(next) == group {
            set_active(Some(next));
            break;
        }
    }
}

/// A session's program ended, as the tests make it (the launcher starts none).
#[cfg(test)]
pub(crate) fn feed_for_tests(id: TermId, data: &[u8]) {
    if let Some(t) = by_id(id) {
        work(&t, |t| feed(t, data));
    }
}
