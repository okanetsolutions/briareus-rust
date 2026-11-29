//! Port of app/forge_site_editor.c: the deploy script's and the .env's native editors, their text, and where they sit.

use super::internal::*;
use crate::doc::{Doc, ItemPaint, Paint};
use crate::theme::{FontId, font, px, theme, theme_apply_control};
use briareus_core::ssh_settings::wipe_string;
use std::cell::RefCell;
use std::rc::Weak;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{CreateRectRgn, EqualRect, IntersectRect, SetWindowRgn};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetFocus, GetKeyState, SetFocus, VK_CONTROL, VK_ESCAPE};
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, GetParent, GetWindowTextLengthW, GetWindowTextW, HMENU, MoveWindow, SW_HIDE, SW_SHOWNA, SendMessageW,
    SetWindowTextW, ShowWindow, WINDOW_EX_STYLE, WINDOW_STYLE, WM_CHAR, WM_KEYDOWN, WM_NCDESTROY, WM_SETFONT, WS_CHILD, WS_HSCROLL,
    WS_TABSTOP, WS_VSCROLL,
};
use windows::core::{PCWSTR, w};

const ES_MULTILINE: u32 = 0x0004;
const ES_AUTOVSCROLL: u32 = 0x0040;
const ES_AUTOHSCROLL: u32 = 0x0080;
const ES_WANTRETURN: u32 = 0x1000;
const EM_SETSEL: u32 = 0x00B1;
const EM_SETLIMITTEXT: u32 = 0x00C5;

// MARK: - The editors' text

/// Forge's text with "\n" line ends, as the edit control's with "\r\n" (C `to_edit_text`).
fn to_edit_text(text: &str) -> Vec<u16> {
    let mut s = String::with_capacity(text.len() + 16);
    for c in text.chars() {
        if c == '\r' {
            continue;
        }
        if c == '\n' {
            s.push('\r');
        }
        s.push(c);
    }
    let w: Vec<u16> = s.encode_utf16().chain(std::iter::once(0)).collect();
    wipe_string(&mut s);
    w
}

/// An editor's text with its "\r" dropped (C `forge_site_editor_text`); the wide copy is erased.
pub fn editor_text(e: HWND) -> String {
    // SAFETY: reads the text of our own Edit into a buffer of the length it reports.
    let mut buf = unsafe {
        let n = GetWindowTextLengthW(e).max(0) as usize;
        let mut buf = vec![0u16; n + 1];
        let got = GetWindowTextW(e, &mut buf).max(0) as usize;
        buf.truncate(got.min(n));
        buf
    };
    let text: String = String::from_utf16_lossy(&buf).chars().filter(|&c| c != '\r').collect();
    buf.iter_mut().for_each(|c| *c = 0);
    text
}

fn set_editor_text(e: HWND, text: &str) {
    let mut w = to_edit_text(text);
    // SAFETY: the buffer outlives the call.
    unsafe {
        let _ = SetWindowTextW(e, PCWSTR(w.as_ptr()));
    }
    w.iter_mut().for_each(|c| *c = 0);
}

impl SiteState {
    /// C `forge_site_fill_editor`.
    pub(crate) fn fill_editor(&mut self, ed: usize) {
        let Some(e) = self.edits[ed] else { return };
        self.filling = true;
        set_editor_text(e, &self.saved[ed]);
        let mut now = editor_text(e);
        self.known[ed] = self.text_hash(&now);
        wipe_string(&mut now);
        self.filling = false;
        self.changed[ed] = false;
    }

    /// C `forge_site_editor_changed`.
    pub(crate) fn editor_changed(&self, ed: usize) -> bool {
        let Some(e) = self.edits[ed] else { return false };
        if !self.loaded[ed] {
            return false;
        }
        let mut now = editor_text(e);
        let differs = now != self.saved[ed];
        wipe_string(&mut now);
        differs || (ed == ED_SCRIPT && self.auto_source != self.saved_auto_source)
    }

    /// C `forge_site_note_change`.
    pub(crate) fn note_change(&mut self, ed: usize) {
        if self.filling {
            return;
        }
        let Some(e) = self.edits[ed] else { return };
        let mut now = editor_text(e);
        let hash = self.text_hash(&now);
        wipe_string(&mut now);
        // What the editor was filled with (see `known`): no edit.
        if hash == self.known[ed] {
            return;
        }
        self.known[ed] = hash;
        let changed = self.editor_changed(ed);
        if changed != self.changed[ed] {
            self.changed[ed] = changed;
            self.refresh_view();
        }
        if self.notice[ed].is_some() {
            self.notice[ed] = None;
            self.refresh_view();
        }
    }

    // MARK: - Layout

    /// The editor `ed` in a box from `doc.y` to the bottom of the pane (C `forge_site_layout_editor`).
    pub(crate) fn layout_editor(&mut self, doc: &mut Doc, x: i32, w: i32, ed: usize) {
        let view = self.pane().map(|p| p.content_rect()).unwrap_or_default();
        let h = ((view.bottom - view.top) - doc.y - px(40)).max(px(260));
        let rc = RECT { left: x, top: doc.y, right: x + w, bottom: doc.y + h };
        let edit = self.edits[ed];
        let paint: ItemPaint = Box::new(move |_, _, cv, rc| {
            let t = theme();
            // SAFETY: reads which window has the focus.
            let focused = edit.is_some_and(|e| unsafe { GetFocus() } == e);
            cv.fill_round_rect(rc, px(6), t.field, if focused { t.accent_dim } else { t.line });
        });
        let item = doc.add(&rc, Paint::Custom(paint));
        if let Some(it) = doc.item_mut(item) {
            it.arg = ed as isize;
            it.action = self.base + A_FOCUS;
        }
        self.rects[ed] = RECT { left: rc.left + px(8), top: rc.top + px(6), right: rc.right - px(4), bottom: rc.bottom - px(4) };
        self.laid[ed] = true;
        doc.y = rc.bottom;
    }

    // MARK: - The editors

    /// C `forge_site_place`: only the open tab's editor shows, where the layout put it.
    pub(crate) fn place(&mut self, content: Option<&RECT>, scroll_y: i32, shown: bool) {
        self.shown = shown;
        let m = match (shown, content, self.pane()) {
            (true, Some(_), Some(pane)) => margin_of(&pane),
            _ => 0,
        };
        let open = self.open_editor();
        for ed in 0..ED_COUNT {
            let Some(e) = self.edits[ed] else { continue };
            // SAFETY: moving, clipping, showing and hiding our own child Edit; the region is handed to the window.
            unsafe {
                let Some(content) = content.filter(|_| shown && self.laid[ed] && open == Some(ed)) else {
                    let _ = ShowWindow(e, SW_HIDE);
                    continue;
                };
                let lr = self.rects[ed];
                let r = RECT { left: content.left + m + lr.left, top: content.top + lr.top - scroll_y, right: content.left + m + lr.right, bottom: content.top + lr.bottom - scroll_y };
                let mut visible = RECT::default();
                if !IntersectRect(&mut visible, &r, content).as_bool() {
                    let _ = ShowWindow(e, SW_HIDE);
                    continue;
                }
                let _ = MoveWindow(e, r.left, r.top, r.right - r.left, r.bottom - r.top, true);
                let clipped = !EqualRect(&visible, &r).as_bool();
                if clipped {
                    let rgn = CreateRectRgn(visible.left - r.left, visible.top - r.top, visible.right - r.left, visible.bottom - r.top);
                    SetWindowRgn(e, Some(rgn), true);
                } else if self.clipped[ed] {
                    SetWindowRgn(e, None, true);
                }
                self.clipped[ed] = clipped;
                let _ = ShowWindow(e, SW_SHOWNA);
            }
        }
    }

    /// The editors, created with the pane as parent so their notifications reach the host (see `ForgeSite::command`)
    /// (C `forge_site_ensure_editors`).
    pub(crate) fn ensure_editors(&mut self) {
        if self.edits[0].is_some() {
            return;
        }
        let Some(owner) = self.pane().map(|p| p.hwnd()) else { return };
        for ed in 0..ED_COUNT {
            let style = ES_MULTILINE | ES_AUTOVSCROLL | ES_AUTOHSCROLL | ES_WANTRETURN;
            // SAFETY: a child Edit of the pane, destroyed when the site is dropped; its subclass frees its data on
            // WM_NCDESTROY.
            let edit = unsafe {
                let module = GetModuleHandleW(None).ok().map(Into::into);
                let Ok(edit) = CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    w!("EDIT"),
                    PCWSTR::null(),
                    WS_CHILD | WS_TABSTOP | WS_VSCROLL | WS_HSCROLL | WINDOW_STYLE(style),
                    0,
                    0,
                    10,
                    10,
                    Some(owner),
                    Some(HMENU((ID_EDITOR as usize + ed) as _)),
                    module,
                    None,
                ) else {
                    continue;
                };
                SendMessageW(edit, WM_SETFONT, Some(WPARAM(font(FontId::MonoSmall).0 as usize)), Some(LPARAM(1)));
                SendMessageW(edit, EM_SETLIMITTEXT, Some(WPARAM(1024 * 1024)), Some(LPARAM(0)));
                let data = Box::into_raw(Box::new(EditorRef { site: self.me.clone(), host: self.host.clone() })) as usize;
                if !SetWindowSubclass(edit, Some(editor_proc), ed, data).as_bool() {
                    drop(Box::from_raw(data as *mut EditorRef));
                }
                edit
            };
            theme_apply_control(edit);
            self.edits[ed] = Some(edit);
            if self.loaded[ed] {
                self.fill_editor(ed);
            }
        }
    }
}

/// What an editor's subclass reaches its site through.
struct EditorRef {
    site: Weak<RefCell<SiteState>>,
    host: crate::screens::WeakScreen,
}

fn key_down(vk: u16) -> bool {
    // SAFETY: GetKeyState only reads this thread's keyboard state.
    unsafe { GetKeyState(vk as i32) as u16 & 0x8000 != 0 }
}

/// Ctrl+S, Ctrl+A and Escape in an editor (C `editor_proc`). The reference data is a leaked `Box<EditorRef>`, taken
/// back when the editor is destroyed.
unsafe extern "system" fn editor_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM, id: usize, data: usize) -> LRESULT {
    // SAFETY: `data` is the `Box<EditorRef>` `ensure_editors` gave this subclass; it lives until WM_NCDESTROY.
    let r = unsafe { &*(data as *const EditorRef) };
    let ctrl = key_down(VK_CONTROL.0);
    match msg {
        WM_KEYDOWN => {
            let vk = wp.0 as u16;
            if ctrl && vk == b'S' as u16 {
                // Through the host's queue, so the site is never reached while one of the host's callbacks runs.
                if let Some(host) = r.host.upgrade() {
                    let site = r.site.clone();
                    host.call(move |_, _| {
                        if let Some(site) = site.upgrade() {
                            super::save(&site);
                        }
                    });
                }
                return LRESULT(0);
            }
            if ctrl && vk == b'A' as u16 {
                // SAFETY: selects all of our own Edit's text.
                unsafe {
                    SendMessageW(hwnd, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
                }
                return LRESULT(0);
            }
            if vk == VK_ESCAPE.0 {
                // SAFETY: focus moves to the pane that owns the editor.
                unsafe {
                    let _ = SetFocus(GetParent(hwnd).ok());
                }
                return LRESULT(0);
            }
        }
        WM_CHAR => {
            if matches!(wp.0, 0x13 | 0x01 | 0x1B) {
                return LRESULT(0);
            }
        }
        WM_NCDESTROY => {
            // SAFETY: the subclass installed in `ensure_editors`; its data is freed once, here.
            unsafe {
                let _ = RemoveWindowSubclass(hwnd, Some(editor_proc), id);
                drop(Box::from_raw(data as *mut EditorRef));
            }
        }
        _ => {}
    }
    // SAFETY: the default handling of the subclassed Edit.
    unsafe { DefSubclassProc(hwnd, msg, wp, lp) }
}
