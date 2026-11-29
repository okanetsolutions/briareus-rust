//! Files going down and changes on the server, and the tab's actions and context menu (port of
//! app/project_sftp_files.c).

use super::internal::*;
use super::upload::{pick_folder, target_folder, upload_files, upload_folder};
use super::{PROJECT_SFTP_ACTIONS, ProjectSftp, relayout};
use crate::app;
use crate::dialogs::dialog_text;
use crate::screens::Cx;
use crate::sftp_session::{self as sftp, SessionId, SftpState};
use crate::theme::copy_to_clipboard;
use briareus_core::sftp::{sftp_basename, sftp_join, sftp_parent};
use briareus_core::strutil::{trim, utf8_to_wide, wide_to_utf8};
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::Storage::FileSystem::{GetFileAttributesW, INVALID_FILE_ATTRIBUTES};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::SystemInformation::GetTickCount;
use windows::Win32::UI::Controls::Dialogs::{
    GetSaveFileNameW, OFN_EXPLORER, OFN_HIDEREADONLY, OFN_NOCHANGEDIR, OFN_OVERWRITEPROMPT, OFN_PATHMUSTEXIST,
    OPENFILENAMEW,
};
use windows::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime;
use windows::Win32::UI::Shell::{FOLDERID_Downloads, KF_FLAG_DEFAULT, SHGetKnownFolderPath, ShellExecuteW};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, MENU_ITEM_FLAGS, MF_GRAYED, MF_SEPARATOR, MF_STRING, SW_SHOWNORMAL,
    TPM_LEFTALIGN, TPM_RETURNCMD, TPM_TOPALIGN, TrackPopupMenu,
};
use windows::core::{PCWSTR, PWSTR, w};

const MAX_PATH: usize = 260;

/// Whether the node at `path` opens as a folder (a folder, or a link to one).
fn opens_as_folder(s: SessionId, path: &str) -> bool {
    sftp::node(s, Some(path)).is_some_and(|n| n.dir || (n.link && sftp::kid_count(s, path) > 0))
}

fn exists(local: &str) -> bool {
    let wide = utf8_to_wide(local);
    // SAFETY: a NUL-terminated path.
    unsafe { GetFileAttributesW(PCWSTR(wide.as_ptr())) != INVALID_FILE_ATTRIBUTES }
}

fn downloads_folder() -> Option<Vec<u16>> {
    // SAFETY: the returned string is copied, then freed with CoTaskMemFree.
    unsafe {
        let p = SHGetKnownFolderPath(&FOLDERID_Downloads, KF_FLAG_DEFAULT, None).ok()?;
        let dir = utf8_to_wide(&wide_to_utf8(p.as_wide()));
        CoTaskMemFree(Some(p.0 as *const _));
        Some(dir)
    }
}

/// Windows does not allow every name a server does: the default name drops what it refuses.
fn local_name(name: &str) -> String {
    name.chars().map(|c| if "<>:\"/\\|?*".contains(c) || (c as u32) < 32 { '_' } else { c }).collect()
}

fn download(owner: HWND, s: SessionId, path: &str) {
    let Some(n) = sftp::node(s, Some(path)) else { return };
    if path == "/" {
        return;
    }
    if n.dir || (n.link && sftp::kid_count(s, path) > 0) {
        let Some(into) = pick_folder(owner, &format!("Download {} into", n.name)) else { return };
        let local = format!("{into}\\{}", n.name);
        let merge = "A folder with this name is already there; the download adds to it and replaces files with the same names.";
        if !exists(&local) || app::confirm("Merge folders?", merge, Some("Download"), true) {
            sftp::download(s, path, &local, true);
        }
    } else {
        let mut file = vec![0u16; MAX_PATH * 2];
        let name: Vec<u16> = local_name(&n.name).encode_utf16().take(MAX_PATH * 2 - 1).collect();
        file[..name.len()].copy_from_slice(&name);
        let downloads = downloads_folder();
        let filter: Vec<u16> = "All files\0*.*\0\0".encode_utf16().collect();
        let mut ofn = OPENFILENAMEW {
            lStructSize: size_of::<OPENFILENAMEW>() as u32,
            hwndOwner: owner,
            lpstrFilter: PCWSTR(filter.as_ptr()),
            lpstrFile: PWSTR(file.as_mut_ptr()),
            nMaxFile: (MAX_PATH * 2) as u32,
            lpstrInitialDir: downloads.as_ref().map_or(PCWSTR::null(), |d| PCWSTR(d.as_ptr())),
            lpstrTitle: w!("Download"),
            Flags: OFN_EXPLORER | OFN_OVERWRITEPROMPT | OFN_PATHMUSTEXIST | OFN_HIDEREADONLY | OFN_NOCHANGEDIR,
            ..Default::default()
        };
        // SAFETY: the struct and the buffers it points to outlive the call.
        if unsafe { GetSaveFileNameW(&mut ofn) }.as_bool() {
            sftp::download(s, path, &wide_to_utf8(&file), false);
        }
    }
}

fn make_folder(owner: HWND, s: SessionId, folder: &str) {
    let label = format!("Name of the new folder in {folder}");
    let Some(name) = dialog_text(owner, "New folder", &label, "Create", Some("")) else { return };
    let trimmed = trim(&name);
    if trimmed.is_empty() {
        return;
    }
    if trimmed.contains('/') {
        app::alert("New folder", "A folder name cannot hold a slash.");
    } else {
        sftp::mkdir(s, &sftp_join(folder, trimmed));
    }
}

fn rename_node(owner: HWND, s: SessionId, path: &str) {
    if path == "/" {
        return;
    }
    let Some(name) = dialog_text(owner, "Rename", "New name", "Rename", Some(sftp_basename(path))) else { return };
    let trimmed = trim(&name);
    if trimmed.is_empty() || trimmed == sftp_basename(path) {
        return;
    }
    if trimmed.contains('/') {
        app::alert("Rename", "A name cannot hold a slash.");
    } else if let Some(parent) = sftp_parent(path) {
        sftp::rename(s, path, &sftp_join(&parent, trimmed));
    }
}

fn delete_node(s: SessionId, path: &str) {
    let Some(n) = sftp::node(s, Some(path)) else { return };
    if path == "/" {
        return;
    }
    let message = if n.dir {
        "The folder is deleted on the server. Only an empty folder can be deleted."
    } else {
        "The file is deleted on the server; this cannot be undone."
    };
    if app::confirm(&format!("Delete {}?", n.name), message, Some("Delete"), true) {
        sftp::remove(s, path, n.dir);
    }
}

// MARK: - Actions

fn session_by_index(arg: isize) -> Option<SessionId> {
    usize::try_from(arg).ok().and_then(sftp::at)
}

impl ProjectSftp {
    fn row_path(&self, arg: isize) -> Option<String> {
        usize::try_from(arg).ok().and_then(|i| self.laid.get(i)).map(|r| r.path.clone())
    }

    fn click_row(&mut self, owner: HWND, s: SessionId, path: &str) {
        let Some(n) = sftp::node(s, Some(path)) else { return };
        let folder = n.dir || (n.link && (!n.loaded || sftp::kid_count(s, path) > 0));
        // A second click on the same row soon after is a double click: it opens a file by downloading it.
        // SAFETY: plain queries.
        let (now, double) = unsafe { (GetTickCount(), GetDoubleClickTime()) };
        let twice = self.last_click.as_deref() == Some(path) && now.wrapping_sub(self.last_click_at) <= double;
        self.last_click = if twice { None } else { Some(path.to_string()) };
        self.last_click_at = now;
        if twice {
            if !folder && sftp::state(s) == SftpState::Ready {
                download(owner, s, path);
            }
            return;
        }
        sftp::select(s, Some(path));
        if folder {
            sftp::toggle(s, path);
        }
    }

    /// A click on one of the tab's items or header buttons; false when `action` is not the tab's
    /// (C `project_sftp_action`).
    pub fn action(&mut self, cx: &Cx, action: i32, arg: isize, pt: POINT) -> bool {
        let _ = pt;
        if action < self.base || action >= self.base + PROJECT_SFTP_ACTIONS {
            return false;
        }
        self.attach(cx);
        let owner = Self::owner(cx);
        let s = self.shown();
        let ready = s.is_some_and(|s| sftp::state(s) == SftpState::Ready);
        match action - self.base {
            A_SERVER => {
                if let Ok(i) = usize::try_from(arg) {
                    self.connect_row(cx, i);
                }
            }
            A_TAB => sftp::set_active(session_by_index(arg)),
            A_TAB_CLOSE => Self::close_session(session_by_index(arg)),
            A_CLOSE => Self::close_session(s),
            A_RECONNECT => {
                if let Some(s) = s
                    && let Err(error) = sftp::reconnect(s)
                {
                    let error = if error.is_empty() { "The session could not start.".to_string() } else { error };
                    app::alert("Could not reconnect", &error);
                }
            }
            A_ROW => {
                if let (Some(s), Some(path)) = (s, self.row_path(arg)) {
                    self.click_row(owner, s, &path);
                }
            }
            A_TWISTY => {
                if let (Some(s), Some(path)) = (s, self.row_path(arg)) {
                    sftp::toggle(s, &path);
                }
            }
            A_UPLOAD => {
                if let Some(s) = s.filter(|_| ready) {
                    upload_files(owner, Some(s), &target_folder(s));
                }
            }
            A_DOWNLOAD => {
                if let Some(s) = s.filter(|_| ready)
                    && let Some(path) = sftp::selected(s)
                {
                    download(owner, s, &path);
                }
            }
            A_MKDIR => {
                if let Some(s) = s.filter(|_| ready) {
                    make_folder(owner, s, &target_folder(s));
                }
            }
            A_HOME => {
                if let Some(s) = s
                    && let Some(home) = sftp::home(s)
                {
                    sftp::reveal(s, &home);
                }
            }
            A_SHOW_DOWNLOAD => {
                if let Some(local) = s.and_then(sftp::last_download) {
                    let args = utf8_to_wide(&format!("/select,\"{local}\""));
                    // SAFETY: the strings live for the call.
                    unsafe {
                        ShellExecuteW(None, w!("open"), w!("explorer.exe"), PCWSTR(args.as_ptr()), PCWSTR::null(), SW_SHOWNORMAL);
                    }
                }
            }
            _ => {}
        }
        relayout(cx);
        true
    }

    /// A right click on a row of the tree: its menu (C `project_sftp_context`); false when `action` is not the tab's.
    pub fn context(&mut self, cx: &Cx, action: i32, arg: isize, pt: POINT) -> bool {
        if action != self.base + A_ROW {
            return action >= self.base && action < self.base + PROJECT_SFTP_ACTIONS;
        }
        self.attach(cx);
        let owner = Self::owner(cx);
        let (Some(s), Some(path)) = (self.shown(), self.row_path(arg)) else { return true };
        sftp::select(s, Some(&path));
        let ready = sftp::state(s) == SftpState::Ready;
        let folder = opens_as_folder(s, &path);
        let root = path == "/";
        let on = if ready { MENU_ITEM_FLAGS(0) } else { MF_GRAYED };
        let mut chosen = 0;
        // SAFETY: a menu of this function's own, destroyed before it returns.
        unsafe {
            let Ok(menu) = CreatePopupMenu() else { return true };
            let add = |flags: MENU_ITEM_FLAGS, id: i32, text: &str| {
                let wide = utf8_to_wide(text);
                let _ = AppendMenuW(menu, flags, id as usize, PCWSTR(wide.as_ptr()));
            };
            if !root {
                add(MF_STRING | on, MENU_DOWNLOAD, if folder { "Download folder\u{2026}" } else { "Download\u{2026}" });
            }
            if folder {
                add(MF_STRING | on, MENU_UPLOAD, "Upload files here\u{2026}");
                add(MF_STRING | on, MENU_UPLOAD_FOLDER, "Upload a folder here\u{2026}");
                add(MF_STRING | on, MENU_MKDIR, "New folder\u{2026}");
                add(MF_STRING | on, MENU_REFRESH, "Refresh");
            }
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            add(MF_STRING, MENU_COPY_PATH, "Copy path");
            if !root {
                add(MF_STRING | on, MENU_RENAME, "Rename\u{2026}");
                add(MF_STRING | on, MENU_DELETE, "Delete");
            }
            relayout(cx);
            if !owner.is_invalid() {
                chosen = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_LEFTALIGN | TPM_TOPALIGN, pt.x, pt.y, None, owner, None).0;
            }
            let _ = DestroyMenu(menu);
        }
        // The menu ran a message loop: the session may have closed meanwhile.
        let s = self.shown();
        let s = match s {
            Some(s) if sftp::node(s, Some(&path)).is_some() => Some(s),
            _ => {
                if chosen != MENU_COPY_PATH {
                    chosen = 0;
                }
                s
            }
        };
        match (chosen, s) {
            (MENU_COPY_PATH, _) => copy_to_clipboard(owner, &path),
            (MENU_DOWNLOAD, Some(s)) => download(owner, s, &path),
            (MENU_UPLOAD, Some(s)) => upload_files(owner, Some(s), &path),
            (MENU_UPLOAD_FOLDER, Some(s)) => upload_folder(owner, s, &path),
            (MENU_MKDIR, Some(s)) => make_folder(owner, s, &path),
            (MENU_REFRESH, Some(s)) => sftp::list(s, &path),
            (MENU_RENAME, Some(s)) => rename_node(owner, s, &path),
            (MENU_DELETE, Some(s)) => delete_node(s, &path),
            _ => {}
        }
        relayout(cx);
        true
    }
}
