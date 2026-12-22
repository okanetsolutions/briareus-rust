//! The Pull requests tab's search box: an edit over a rounded box above the card, as the Files tab's finder, that keeps
//! the rows whose title, number, branch, author or labels hold every word typed. What is typed lasts as long as the
//! board and, unlike the pickers, is not saved.

use super::internal::{ACT_CLEAR_SEARCH, ACT_FOCUS_SEARCH};
use crate::doc::{Doc, Paint};
use crate::project::files::{paint_clear, paint_find};
use crate::screens::Cx;
use crate::screens::conversation::{EN_CHANGE, control_text, set_text};
use crate::theme::{FontId, edit_line_height, font, px, theme_apply_control};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{EM_SETCUEBANNER, EM_SETSEL};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, SetFocus, VK_CONTROL, VK_ESCAPE, VK_F5, VK_MENU, VK_RETURN};
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, EN_KILLFOCUS, EN_SETFOCUS, ES_AUTOHSCROLL, GetParent, HMENU, SW_HIDE, SendMessageW, ShowWindow,
    WINDOW_EX_STYLE, WINDOW_STYLE, WM_CHAR, WM_KEYDOWN, WM_MOUSEWHEEL, WM_NCDESTROY, WM_SETFONT, WS_CHILD, WS_TABSTOP,
};
use windows::core::w;

/// The edit's control id, beside the Files finder's on the same pane.
pub(crate) const ID_PULL_SEARCH: i32 = 0x5F32;

#[derive(Default)]
pub(crate) struct PullSearch {
    /// What is searched for, trimmed; "" keeps every row.
    pub query: String,
    edit: Option<HWND>,
    /// Where the edit goes, in content coordinates.
    rc: RECT,
}

impl PullSearch {
    fn ensure(&mut self, cx: &Cx) {
        if self.edit.is_some() {
            return;
        }
        let Some(owner) = cx.hwnd() else { return };
        // SAFETY: a child edit of the pane, destroyed in `destroy`; the cue is a static string.
        unsafe {
            let module = GetModuleHandleW(None).ok().map(Into::into);
            let style = WS_CHILD | WS_TABSTOP | WINDOW_STYLE(ES_AUTOHSCROLL as u32);
            let Ok(edit) = CreateWindowExW(
                WINDOW_EX_STYLE(0), w!("EDIT"), w!(""), style, 0, 0, 10, 10, Some(owner),
                Some(HMENU(ID_PULL_SEARCH as isize as _)), module, None,
            ) else { return };
            SendMessageW(edit, WM_SETFONT, Some(WPARAM(font(FontId::Body).0 as usize)), Some(LPARAM(1)));
            SendMessageW(edit, EM_SETCUEBANNER, Some(WPARAM(1)), Some(LPARAM(w!("Search pull requests").as_ptr() as isize)));
            let _ = SetWindowSubclass(edit, Some(search_proc), 0, 0);
            theme_apply_control(edit);
            self.edit = Some(edit);
        }
    }

    /// The box at the cursor, with an ✕ while something is typed; advances.
    pub fn layout(&mut self, cx: &Cx, doc: &mut Doc, w: i32) {
        self.ensure(cx);
        let bx = RECT { left: 0, top: doc.y, right: w, bottom: doc.y + px(34) };
        let edit = self.edit;
        let i = doc.add(&bx, Paint::Custom(Box::new(move |_doc, _it, cv, rc| paint_find(edit, cv, rc))));
        if let Some(it) = doc.item_mut(i) {
            it.action = ACT_FOCUS_SEARCH;
            it.hover_fill = false;
        }
        let clear_w = if self.query.is_empty() { 0 } else { px(28) };
        let fh = edit_line_height(FontId::Body);
        let top = bx.top + (bx.bottom - bx.top - fh) / 2;
        self.rc = RECT { left: px(32), top, right: w - px(10) - clear_w, bottom: top + fh };
        if clear_w > 0 {
            let c = RECT { left: w - px(8) - clear_w, right: w - px(8), ..bx };
            let i = doc.add(&c, paint_clear());
            if let Some(it) = doc.item_mut(i) {
                it.action = ACT_CLEAR_SEARCH;
                it.hand = true;
                it.tip = Some("Clear".to_string());
            }
        }
        doc.y = bx.bottom;
    }

    /// Puts the edit over its box, or hides it when the tab is not `shown`.
    pub fn place(&self, cx: &Cx, content: &RECT, scroll_y: i32, shown: bool) {
        let Some(edit) = self.edit else { return };
        match cx.pane() {
            Some(pane) if shown => {
                // SAFETY: sets the current theme font on our own child edit.
                unsafe {
                    SendMessageW(edit, WM_SETFONT, Some(WPARAM(font(FontId::Body).0 as usize)), Some(LPARAM(0)));
                }
                pane.place_clipped(edit, &self.rc, content, scroll_y);
            }
            _ => {
                // SAFETY: hides our own child edit.
                let _ = unsafe { ShowWindow(edit, SW_HIDE) };
            }
        }
    }

    /// The edit's notifications; false for another control's.
    pub fn command(&mut self, cx: &Cx, id: i32, code: i32) -> bool {
        if id != ID_PULL_SEARCH || self.edit.is_none() {
            return false;
        }
        match code as u32 {
            EN_CHANGE => {
                let query = control_text(self.edit).trim().to_string();
                if query != self.query {
                    self.query = query;
                    cx.relayout();
                }
            }
            // The box's frame shows the focus in the accent colour.
            EN_SETFOCUS | EN_KILLFOCUS => {
                if let Some(pane) = cx.pane() {
                    pane.repaint();
                }
            }
            _ => {}
        }
        true
    }

    pub fn focus(&self) {
        if let Some(edit) = self.edit {
            // SAFETY: focuses our own child edit.
            let _ = unsafe { SetFocus(Some(edit)) };
        }
    }

    pub fn clear(&mut self, cx: &Cx) {
        self.query.clear();
        set_text(self.edit, "");
        cx.relayout();
    }

    pub fn destroy(&mut self) {
        if let Some(edit) = self.edit.take() {
            // SAFETY: our own child edit.
            let _ = unsafe { DestroyWindow(edit) };
        }
    }
}

/// The edit's keys: Escape clears it and gives the pane the keyboard back, Ctrl+A selects its text; the wheel scrolls
/// the page under it.
unsafe extern "system" fn search_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM, id: usize, _data: usize) -> LRESULT {
    // SAFETY: plain messages to the edit this subclasses and its parent.
    unsafe {
        let down = |vk: u16| GetKeyState(vk as i32) < 0;
        match msg {
            WM_KEYDOWN if wp.0 == VK_F5.0 as usize => {
                if let Ok(parent) = GetParent(hwnd) {
                    SendMessageW(parent, msg, Some(wp), Some(lp));
                }
                return LRESULT(0);
            }
            WM_KEYDOWN if wp.0 == VK_ESCAPE.0 as usize => {
                // Its EN_CHANGE brings the rows back.
                set_text(Some(hwnd), "");
                let _ = SetFocus(GetParent(hwnd).ok());
                return LRESULT(0);
            }
            WM_KEYDOWN if wp.0 == 'A' as usize && down(VK_CONTROL.0) && !down(VK_MENU.0) => {
                SendMessageW(hwnd, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
                return LRESULT(0);
            }
            // Enter, Escape and ^A would only beep.
            WM_CHAR if [VK_RETURN.0 as usize, VK_ESCAPE.0 as usize, 0x01].contains(&wp.0) => return LRESULT(0),
            WM_MOUSEWHEEL => {
                if let Ok(parent) = GetParent(hwnd) {
                    SendMessageW(parent, msg, Some(wp), Some(lp));
                }
                return LRESULT(0);
            }
            WM_NCDESTROY => {
                let _ = RemoveWindowSubclass(hwnd, Some(search_proc), id);
            }
            _ => {}
        }
        DefSubclassProc(hwnd, msg, wp, lp)
    }
}
