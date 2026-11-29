//! Port of app/screen_mail_wake_controls.c: the native Edit fields over the boxes the layout draws, their keyboard
//! (Tab order that scrolls hidden fields into view, Enter and Ctrl+S save) and their placement.

use super::internal::*;
use crate::screens::{Cx, WeakScreen};
use crate::theme::{FontId, font, theme_apply_control};
use briareus_core::mail_wake::{MAIL_WAKE_CAPS, MAIL_WAKE_FILTER_KEYS, MAIL_WAKE_FILTERS};
use briareus_core::strutil::{utf8_to_wide, wide_to_utf8};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{CreateRectRgn, EqualRect, HRGN, IntersectRect, SetWindowRgn};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{EM_SETLIMITTEXT, EM_SETSEL};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    EnableWindow, GetKeyState, IsWindowEnabled, SetFocus, VK_CONTROL, VK_ESCAPE, VK_RETURN, VK_SHIFT, VK_TAB,
};
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, GetClientRect, GetParent, GetWindowTextLengthW, GetWindowTextW,
    HMENU, MoveWindow, SW_HIDE, SW_SHOWNA, SendMessageW, SetWindowTextW, ShowWindow, WINDOW_EX_STYLE, WINDOW_STYLE, WM_CHAR,
    WM_KEYDOWN, WM_MOUSEWHEEL, WM_NCDESTROY, WM_SETFONT, WS_CHILD, WS_TABSTOP,
};
use windows::core::{PCWSTR, w};

const ES_AUTOHSCROLL: u32 = 0x0080;

fn edit_text(edit: HWND) -> String {
    // SAFETY: the buffer is as long as the text plus its terminator.
    unsafe {
        let n = GetWindowTextLengthW(edit).max(0) as usize;
        let mut buf = vec![0u16; n + 1];
        let got = GetWindowTextW(edit, &mut buf).max(0) as usize;
        wide_to_utf8(&buf[..got.min(n)])
    }
}

fn key_down(vk: u16) -> bool {
    // SAFETY: reads this thread's keyboard state.
    unsafe { GetKeyState(vk as i32) as u16 & 0x8000 != 0 }
}

impl MailWakeScreen {
    /// C `mail_wake_capture`: the field's text into the draft.
    pub(crate) fn capture(&mut self, field: usize) {
        let Some(edit) = self.edits[field] else { return };
        let text = edit_text(edit);
        if field < MAIL_WAKE_CAPS {
            self.draft.caps[field] = text;
        } else {
            let (row, f) = ((field - MAIL_WAKE_CAPS) / MAIL_WAKE_FILTERS, (field - MAIL_WAKE_CAPS) % MAIL_WAKE_FILTERS);
            if let Some(r) = self.draft.rules.at_mut(row).filter(|r| r.is_object()) {
                r.set(MAIL_WAKE_FILTER_KEYS[f], text);
            }
        }
    }

    /// C `mail_wake_fill_controls`: the draft into the fields, without capturing it back.
    pub(crate) fn fill_controls(&mut self) {
        self.filling = true;
        for i in 0..MW_FIELDS {
            let Some(edit) = self.edits[i] else { continue };
            let text = if i < MAIL_WAKE_CAPS {
                Some(self.draft.caps[i].as_str())
            } else {
                let rule = self.draft.rules.at((i - MAIL_WAKE_CAPS) / MAIL_WAKE_FILTERS);
                rule.get(MAIL_WAKE_FILTER_KEYS[(i - MAIL_WAKE_CAPS) % MAIL_WAKE_FILTERS]).str()
            };
            let wide = utf8_to_wide(text.unwrap_or(""));
            // SAFETY: `wide` is NUL-terminated and outlives the call; our own child Edit.
            unsafe {
                let _ = SetWindowTextW(edit, PCWSTR(wide.as_ptr()));
            }
        }
        self.filling = false;
    }

    /// The next (or previous) laid-out field, scrolled into view; the pane when there is none.
    fn focus_next(&mut self, cx: &Cx, field: usize, backwards: bool) {
        let Some(pane) = cx.pane() else { return };
        let mut field = field;
        for _ in 0..MW_FIELDS {
            field = (field + if backwards { MW_FIELDS - 1 } else { 1 }) % MW_FIELDS;
            let Some(edit) = self.edits[field] else { continue };
            // SAFETY: a plain query of our own child Edit.
            if self.laid[field] && unsafe { IsWindowEnabled(edit) }.as_bool() && self.editable() {
                let content = pane.content_rect();
                let (scroll, height) = (pane.scroll_y(), content.bottom - content.top);
                if self.rects[field].top < scroll || self.rects[field].bottom > scroll + height {
                    pane.scroll_to(self.rects[field].top);
                    // The pane's own placement waits for this callback; the field must show before it takes focus.
                    let (content, scroll) = (pane.content_rect(), pane.scroll_y());
                    self.place_controls(cx, &content, scroll);
                }
                // SAFETY: focusing our own child Edit.
                unsafe {
                    let _ = SetFocus(Some(edit));
                }
                return;
            }
        }
        // SAFETY: focusing the pane's window.
        unsafe {
            let _ = SetFocus(Some(pane.hwnd()));
        }
    }

    /// C `mail_wake_ensure_controls`: the fields are made once the screen has a pane.
    pub(crate) fn ensure_controls(&mut self, cx: &Cx) {
        if self.edits[0].is_some() {
            return;
        }
        let Some(owner) = cx.hwnd() else { return };
        for (i, slot) in self.edits.iter_mut().enumerate() {
            // SAFETY: a child Edit of the pane, destroyed in `release`; its subclass frees its data on WM_NCDESTROY.
            let edit = unsafe {
                let module = GetModuleHandleW(None).ok().map(Into::into);
                let style = WS_CHILD | WS_TABSTOP | WINDOW_STYLE(ES_AUTOHSCROLL);
                let id = HMENU((MW_FIELD_ID + i as i32) as isize as _);
                let Ok(edit) = CreateWindowExW(WINDOW_EX_STYLE(0), w!("EDIT"), w!(""), style, 0, 0, 10, 10, Some(owner), Some(id), module, None)
                else {
                    continue;
                };
                SendMessageW(edit, WM_SETFONT, Some(WPARAM(font(FontId::Body).0 as usize)), Some(LPARAM(1)));
                SendMessageW(edit, EM_SETLIMITTEXT, Some(WPARAM(4096)), Some(LPARAM(0)));
                let data = Box::into_raw(Box::new(cx.screen().downgrade())) as usize;
                if !SetWindowSubclass(edit, Some(field_proc), i, data).as_bool() {
                    drop(Box::from_raw(data as *mut WeakScreen));
                }
                theme_apply_control(edit);
                edit
            };
            *slot = Some(edit);
        }
        self.fill_controls();
    }

    /// C `mail_wake_place`.
    pub(crate) fn place_controls(&mut self, cx: &Cx, content: &RECT, scroll: i32) {
        let Some(pane) = cx.pane() else { return };
        let mut client = RECT::default();
        // SAFETY: rect out pointer for the pane's own window.
        unsafe {
            let _ = GetClientRect(pane.hwnd(), &mut client);
        }
        let margin = (client.right - client.left - pane.content_width()) / 2;
        let editable = self.editable();
        let current = self.current();
        for i in 0..MW_FIELDS {
            let Some(e) = self.edits[i] else { continue };
            // SAFETY: our own child Edit throughout.
            unsafe {
                let _ = EnableWindow(e, editable);
                if !self.shown || !self.laid[i] || !current {
                    let _ = ShowWindow(e, SW_HIDE);
                    continue;
                }
                let rc = self.rects[i];
                let r = RECT {
                    left: content.left + margin + rc.left,
                    top: content.top + rc.top - scroll,
                    right: content.left + margin + rc.right,
                    bottom: content.top + rc.bottom - scroll,
                };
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
                } else if self.clipped[i] {
                    SetWindowRgn(e, None::<HRGN>, true);
                }
                self.clipped[i] = clipped;
                let _ = ShowWindow(e, SW_SHOWNA);
            }
        }
    }
}

/// What a field's key runs on its screen.
type FieldCall = Box<dyn FnOnce(&mut MailWakeScreen, &Cx)>;

/// C `field_proc`. The subclass's reference data is a leaked `Box<WeakScreen>`, taken back on WM_NCDESTROY; its id
/// is the field's index.
unsafe extern "system" fn field_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM, id: usize, data: usize) -> LRESULT {
    // SAFETY: `data` is the `Box<WeakScreen>` `ensure_controls` gave this subclass; it lives until WM_NCDESTROY.
    let screen = || unsafe { (*(data as *const WeakScreen)).upgrade() };
    let with = |f: FieldCall| {
        if let Some(s) = screen() {
            s.with_as(f);
        }
    };
    let ctrl = key_down(VK_CONTROL.0);
    if msg == WM_KEYDOWN {
        if wp.0 == VK_TAB.0 as usize {
            let backwards = key_down(VK_SHIFT.0);
            with(Box::new(move |s, cx| s.focus_next(cx, id, backwards)));
            return LRESULT(0);
        }
        if wp.0 == VK_ESCAPE.0 as usize {
            // SAFETY: focusing the pane, the field's parent.
            unsafe {
                let _ = SetFocus(GetParent(hwnd).ok());
            }
            return LRESULT(0);
        }
        if ctrl && wp.0 == 'A' as usize {
            // SAFETY: a message to our own Edit.
            unsafe {
                SendMessageW(hwnd, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
            }
            return LRESULT(0);
        }
        if (ctrl && wp.0 == 'S' as usize) || wp.0 == VK_RETURN.0 as usize {
            with(Box::new(|s, cx| s.save(cx)));
            return LRESULT(0);
        }
    }
    if msg == WM_CHAR && matches!(wp.0, 0x09 | 0x0d | 0x13 | 0x01 | 0x1b) {
        return LRESULT(0);
    }
    // SAFETY: forwarding to the parent and the subclass chain, as every subclass must.
    unsafe {
        if msg == WM_MOUSEWHEEL {
            if let Ok(parent) = GetParent(hwnd) {
                SendMessageW(parent, msg, Some(wp), Some(lp));
            }
            return LRESULT(0);
        }
        if msg == WM_NCDESTROY {
            let _ = RemoveWindowSubclass(hwnd, Some(field_proc), id);
            drop(Box::from_raw(data as *mut WeakScreen));
        }
        DefSubclassProc(hwnd, msg, wp, lp)
    }
}
