//! Files going up: the file and folder pickers, the question before replacing, and files dropped from Explorer
//! (port of app/project_sftp_upload.c).
//!
//! The pickers, the modal scope around them and the upload itself go through [`Hooks`], which the tests replace (the C
//! test's `#define`s).

use super::{ProjectSftp, call_instance};
use crate::app;
use crate::screens::Cx;
use crate::sftp_session::{self as sftp, SessionId, SftpState};
use briareus_core::sftp::sftp_parent;
use briareus_core::strutil::{utf8_to_wide, wide_to_utf8};
use std::cell::Cell;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_DIRECTORY, GetFileAttributesW, INVALID_FILE_ATTRIBUTES};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree};
use windows::Win32::UI::Controls::Dialogs::{
    CommDlgExtendedError, FNERR_BUFFERTOOSMALL, GetOpenFileNameW, OFN_ALLOWMULTISELECT, OFN_EXPLORER, OFN_FILEMUSTEXIST,
    OFN_HIDEREADONLY, OFN_NOCHANGEDIR, OFN_PATHMUSTEXIST, OPENFILENAMEW,
};
use windows::Win32::UI::Shell::{
    DefSubclassProc, DragAcceptFiles, DragFinish, DragQueryFileW, DragQueryPoint, FOS_FORCEFILESYSTEM, FOS_PATHMUSTEXIST,
    FOS_PICKFOLDERS, FileOpenDialog, HDROP, IFileOpenDialog, RemoveWindowSubclass, SIGDN_FILESYSPATH, SetWindowSubclass,
};
use windows::Win32::UI::WindowsAndMessaging::{GA_ROOT, GetAncestor, SetForegroundWindow, WM_DROPFILES, WM_NCDESTROY};
use windows::core::{PCWSTR, PWSTR};

/// What the upload code calls out to; the tests put their own in.
#[derive(Clone, Copy)]
pub(crate) struct Hooks {
    pub modal_begin: fn(HWND),
    pub modal_end: fn(),
    /// `GetOpenFileNameW`.
    pub open_files: fn(&mut OPENFILENAMEW) -> bool,
    /// `CommDlgExtendedError`.
    pub extended_error: fn() -> u32,
    /// `sftp_upload`.
    pub upload: fn(SessionId, &str, &str, bool),
}

fn open_files(ofn: &mut OPENFILENAMEW) -> bool {
    // SAFETY: the struct and the buffers it points to outlive the call.
    unsafe { GetOpenFileNameW(ofn) }.as_bool()
}

fn extended_error() -> u32 {
    // SAFETY: a plain query.
    unsafe { CommDlgExtendedError() }.0
}

impl Default for Hooks {
    fn default() -> Self {
        Hooks { modal_begin: app::modal_begin, modal_end: app::modal_end, open_files, extended_error, upload: sftp::upload }
    }
}

thread_local! {
    static HOOKS: Cell<Option<Hooks>> = const { Cell::new(None) };
}

fn hooks() -> Hooks {
    HOOKS.with(Cell::get).unwrap_or_default()
}

/// Puts `h` in place for this thread; the previous ones, to put back.
#[cfg(test)]
pub(crate) fn set_hooks(h: Option<Hooks>) -> Option<Hooks> {
    HOOKS.with(|c| c.replace(h))
}

// MARK: - Files

/// The folder new files go to: the selected folder, the selected file's folder, else the folder the server started
/// in (C `project_sftp_target_folder`).
pub(crate) fn target_folder(s: SessionId) -> String {
    let sel = sftp::selected(s);
    if let Some(n) = sftp::node(s, sel.as_deref())
        && (n.dir || (n.link && sftp::kid_count(s, &n.path) > 0))
    {
        return n.path;
    }
    if let Some(parent) = sel.as_deref().and_then(sftp_parent) {
        return parent;
    }
    sftp::home(s).unwrap_or_else(|| "/".to_string())
}

fn wide_base(path: &str) -> &str {
    path.rfind(['\\', '/']).map_or(path, |i| &path[i + 1..])
}

/// Queues local files and folders for upload into `folder`, after asking before replacing what is there.
pub(crate) fn upload_paths(s: SessionId, folder: &str, paths: &[String]) {
    if paths.is_empty() {
        return;
    }
    let names = sftp::kid_names(s, folder);
    let clashes: Vec<&str> = paths.iter().map(|p| wide_base(p)).filter(|n| names.iter().any(|k| k == n)).collect();
    if let Some(first) = clashes.first() {
        let one = clashes.len() == 1;
        let title = if one { format!("Replace {first}?") } else { format!("Replace {} items?", clashes.len()) };
        let message = format!(
            "{} already {} in {folder}. Uploading replaces {}.",
            if one { first } else { "Some of them" },
            if one { "exists" } else { "exist" },
            if one { "it" } else { "them" }
        );
        if !app::confirm(&title, &message, Some("Replace"), true) {
            return;
        }
    }
    let upload = hooks().upload;
    for path in paths {
        let wide = utf8_to_wide(path);
        // SAFETY: a NUL-terminated path.
        let attrs = unsafe { GetFileAttributesW(PCWSTR(wide.as_ptr())) };
        if attrs == INVALID_FILE_ATTRIBUTES {
            continue;
        }
        upload(s, path, folder, attrs & FILE_ATTRIBUTE_DIRECTORY.0 != 0);
    }
}

/// The file picker, then the upload of what it gave into `folder` (C `project_sftp_upload_files`).
pub(crate) fn upload_files(owner: HWND, s: Option<SessionId>, folder: &str) {
    const CHARS: usize = 32768;
    let h = hooks();
    let mut buf = vec![0u16; CHARS];
    let title = utf8_to_wide(&format!("Upload to {folder}"));
    let filter: Vec<u16> = "All files\0*.*\0\0".encode_utf16().collect();
    let mut ofn = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner,
        lpstrFilter: PCWSTR(filter.as_ptr()),
        lpstrFile: PWSTR(buf.as_mut_ptr()),
        nMaxFile: CHARS as u32,
        lpstrTitle: PCWSTR(title.as_ptr()),
        Flags: OFN_ALLOWMULTISELECT | OFN_EXPLORER | OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_HIDEREADONLY | OFN_NOCHANGEDIR,
        ..Default::default()
    };
    (h.modal_begin)(owner);
    let ok = (h.open_files)(&mut ofn);
    (h.modal_end)();
    if !ok {
        if (h.extended_error)() == FNERR_BUFFERTOOSMALL.0 {
            app::alert("Upload", "Too many files at once. Pick fewer.");
        }
        return;
    }
    // Several files come back as the folder, then each name, NUL-separated, ending in two NULs; one as its full path.
    let mut parts = buf.split(|&c| c == 0).take_while(|p| !p.is_empty()).map(wide_to_utf8);
    let Some(dir) = parts.next() else { return };
    let names: Vec<String> = parts.collect();
    let paths = if names.is_empty() { vec![dir] } else { names.iter().map(|n| format!("{dir}\\{n}")).collect() };
    if let Some(s) = s {
        upload_paths(s, folder, &paths);
    }
}

/// A local folder from the folder picker (C `project_sftp_pick_folder`).
pub(crate) fn pick_folder(parent: HWND, title: &str) -> Option<String> {
    let h = hooks();
    // SAFETY: COM calls on this thread's apartment; every string passed lives for its call.
    unsafe {
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let options = dialog.GetOptions().unwrap_or_default();
        let _ = dialog.SetOptions(options | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST);
        let wtitle = utf8_to_wide(title);
        let _ = dialog.SetTitle(PCWSTR(wtitle.as_ptr()));
        (h.modal_begin)(parent);
        let shown = dialog.Show(Some(parent));
        (h.modal_end)();
        shown.ok()?;
        let item = dialog.GetResult().ok()?;
        let path = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let out = wide_to_utf8(path.as_wide());
        CoTaskMemFree(Some(path.0 as *const _));
        Some(out)
    }
}

/// The folder picker, then the upload of the folder into `folder` (C `project_sftp_upload_folder`).
pub(crate) fn upload_folder(owner: HWND, s: SessionId, folder: &str) {
    let Some(local) = pick_folder(owner, &format!("Upload a folder to {folder}")) else { return };
    upload_paths(s, folder, &[local]);
}

// MARK: - Dropping files from Explorer

unsafe extern "system" fn drop_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM, id: usize, refdata: usize) -> LRESULT {
    if msg == WM_DROPFILES {
        let drop = HDROP(wp.0 as *mut _);
        let mut pt = POINT::default();
        let mut paths = Vec::new();
        // SAFETY: the drop handle Explorer gave this window, read then finished once.
        unsafe {
            let _ = DragQueryPoint(drop, &mut pt);
            let count = DragQueryFileW(drop, 0xFFFF_FFFF, None);
            for i in 0..count {
                let len = DragQueryFileW(drop, i, None) as usize;
                let mut path = vec![0u16; len + 1];
                DragQueryFileW(drop, i, Some(&mut path));
                paths.push(wide_to_utf8(&path));
            }
            DragFinish(drop);
        }
        call_instance(refdata, move |p, cx| p.dropped(cx, pt, &paths));
        return LRESULT(0);
    }
    if msg == WM_NCDESTROY {
        // SAFETY: removing this procedure's own subclass from the window going away.
        unsafe {
            let _ = RemoveWindowSubclass(hwnd, Some(drop_proc), id);
        }
    }
    // SAFETY: the next procedure in the chain.
    unsafe { DefSubclassProc(hwnd, msg, wp, lp) }
}

impl ProjectSftp {
    /// Files dropped at `pt` (pane client coordinates): onto a folder's row into it, onto a file's beside it,
    /// elsewhere into the selected folder.
    pub(crate) fn dropped(&mut self, cx: &Cx, pt: POINT, paths: &[String]) {
        let Some(s) = self.shown() else { return };
        if sftp::state(s) != SftpState::Ready {
            return;
        }
        let Some(pane) = cx.pane() else { return };
        let content = pane.content_rect();
        let y = pt.y - content.top + pane.scroll_y();
        let folder = self.laid.iter().find(|r| y >= r.top && y < r.bottom).and_then(|r| match sftp::node(s, Some(&r.path)) {
            Some(n) if n.dir || (n.link && sftp::kid_count(s, &n.path) > 0) => Some(n.path),
            _ => sftp_parent(&r.path),
        });
        let folder = folder.unwrap_or_else(|| target_folder(s));
        // SAFETY: plain window calls on the pane's own window.
        unsafe {
            let _ = SetForegroundWindow(GetAncestor(pane.hwnd(), GA_ROOT));
        }
        upload_paths(s, &folder, paths);
    }

    /// Takes files dropped from Explorer onto the host's pane, or stops (C `project_sftp_set_dropping`). `hwnd` is the
    /// pane's window; `None` stops on the window taken before.
    pub(crate) fn set_dropping(&mut self, hwnd: Option<HWND>, on: bool) {
        if on == self.dropping.is_some() {
            return;
        }
        // SAFETY: subclassing the pane's window with this module's procedure, keyed by the tab's instance.
        unsafe {
            if on {
                let Some(hwnd) = hwnd else { return };
                self.dropping = Some(hwnd);
                let _ = SetWindowSubclass(hwnd, Some(drop_proc), self.instance, self.instance);
                DragAcceptFiles(hwnd, true);
            } else if let Some(hwnd) = self.dropping.take() {
                DragAcceptFiles(hwnd, false);
                let _ = RemoveWindowSubclass(hwnd, Some(drop_proc), self.instance);
            }
        }
    }
}
