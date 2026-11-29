//! Port of app/screen_settings_project_controls.c: the project form's native edits: made once the pane is known,
//! placed over the boxes the layout draws, and their keys (Tab, Return, Ctrl+S, Ctrl+A, Escape, the wheel).

use super::FIELDS;
use super::internal::*;
use super::project::FormScreen;
use super::project_fields::{is_edit, is_multiline};
use crate::common::form_shortcut_character;
use crate::screens::{Cx, WeakScreen};
use crate::theme::{FontId, font, theme_apply_control};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{CreateRectRgn, EqualRect, IntersectRect, SetWindowRgn};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, SetFocus, VK_CONTROL, VK_ESCAPE, VK_RETURN, VK_SHIFT, VK_TAB};
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, GetParent, HMENU, MoveWindow, SW_HIDE, SW_SHOWNA, SendMessageW, ShowWindow, WINDOW_EX_STYLE, WINDOW_STYLE,
    WM_CHAR, WM_KEYDOWN, WM_MOUSEWHEEL, WM_NCDESTROY, WM_SETFONT, WS_CHILD, WS_TABSTOP,
};
use windows::core::w;

const ES_MULTILINE: u32 = 0x0004;
const ES_AUTOVSCROLL: u32 = 0x0040;
const ES_AUTOHSCROLL: u32 = 0x0080;
const ES_WANTRETURN: u32 = 0x1000;
const EM_SETSEL: u32 = 0x00B1;
const EM_GETLINECOUNT: u32 = 0x00BA;
const EM_SETLIMITTEXT: u32 = 0x00C5;
const EM_SETCUEBANNER: u32 = 0x1501;

fn key_down(vk: u16) -> bool {
    // SAFETY: GetKeyState only reads this thread's keyboard state.
    unsafe { GetKeyState(i32::from(vk)) as u16 & 0x8000 != 0 }
}

fn focus(hwnd: Option<HWND>) {
    // SAFETY: focuses one of our own windows.
    unsafe {
        let _ = SetFocus(hwnd);
    }
}

impl FormScreen {
    pub(crate) fn form_place(&mut self, cx: &Cx, content: &RECT, scroll_y: i32) {
        let Some(pane) = cx.pane() else { return };
        let m = margin_of(&pane);
        for f in 0..F_COUNT {
            let Some(e) = self.edits[f] else { continue };
            // SAFETY: moves, clips and shows our own child Edit; a region handed to the window is owned by it.
            unsafe {
                if !self.shown || !self.laid[f] {
                    let _ = ShowWindow(e, SW_HIDE);
                    continue;
                }
                let rc = self.rects[f];
                let r = RECT {
                    left: content.left + m + rc.left,
                    top: content.top + rc.top - scroll_y,
                    right: content.left + m + rc.right,
                    bottom: content.top + rc.bottom - scroll_y,
                };
                let mut visible = RECT::default();
                if !IntersectRect(&mut visible, &r, content).as_bool() {
                    let _ = ShowWindow(e, SW_HIDE);
                    continue;
                }
                let _ = MoveWindow(e, r.left, r.top, r.right - r.left, r.bottom - r.top, true);
                // A box half under the header or the window's edge shows only its visible part.
                let clipped = !EqualRect(&visible, &r).as_bool();
                if clipped {
                    let rgn = CreateRectRgn(visible.left - r.left, visible.top - r.top, visible.right - r.left, visible.bottom - r.top);
                    SetWindowRgn(e, Some(rgn), true);
                } else if self.clipped[f] {
                    SetWindowRgn(e, None, true);
                }
                self.clipped[f] = clipped;
                let _ = ShowWindow(e, SW_SHOWNA);
            }
        }
    }

    /// The next or previous edit that is laid out, for Tab.
    pub(crate) fn next_field(&self, from: usize, step: i32) -> usize {
        let n = F_COUNT as i32;
        for k in 1..=n {
            let f = ((from as i32 + step * k) % n + n) % n;
            if self.edits[f as usize].is_some() && self.laid[f as usize] {
                return f as usize;
            }
        }
        from
    }

    pub(crate) fn form_ensure_controls(&mut self, cx: &Cx) {
        if self.edits[F_REPO].is_some() {
            return;
        }
        let Some(owner) = cx.hwnd() else { return };
        for f in 0..F_COUNT {
            if !is_edit(f) {
                continue;
            }
            let d = &FIELDS[f];
            let style = WS_CHILD
                | WS_TABSTOP
                | WINDOW_STYLE(if is_multiline(f) { ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN } else { ES_AUTOHSCROLL });
            // SAFETY: a child Edit of the pane, destroyed in `destroy`; its subclass frees its data on WM_NCDESTROY.
            let edit = unsafe {
                let module = GetModuleHandleW(None).ok().map(Into::into);
                let Ok(e) = CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    w!("EDIT"),
                    w!(""),
                    style,
                    0,
                    0,
                    10,
                    10,
                    Some(owner),
                    Some(HMENU((ID_FIELD + f as i32) as isize as _)),
                    module,
                    None,
                ) else {
                    continue;
                };
                let hfont = font(if d.mono { FontId::Mono } else { FontId::Body });
                SendMessageW(e, WM_SETFONT, Some(WPARAM(hfont.0 as usize)), Some(LPARAM(1)));
                SendMessageW(e, EM_SETLIMITTEXT, Some(WPARAM(0)), Some(LPARAM(0)));
                if let Some(cue) = d.cue {
                    let w = wide(cue);
                    SendMessageW(e, EM_SETCUEBANNER, Some(WPARAM(1)), Some(LPARAM(w.as_ptr() as isize)));
                }
                let data = Box::into_raw(Box::new(cx.screen().downgrade())) as usize;
                if !SetWindowSubclass(e, Some(field_proc), f, data).as_bool() {
                    drop(Box::from_raw(data as *mut WeakScreen));
                }
                theme_apply_control(e);
                e
            };
            self.edits[f] = Some(edit);
        }
        self.form_fill(Some(cx));
    }
}

/// What the form answers about itself for an edit's keys; `None` while the form is gone or busy.
fn ask<R>(weak: &WeakScreen, f: impl FnOnce(&mut FormScreen) -> R) -> Option<R> {
    weak.upgrade()?.with_as(|s: &mut FormScreen, _| f(s))
}

/// The edits' keys. The subclass's reference data is a leaked `Box<WeakScreen>`, taken back on WM_NCDESTROY.
unsafe extern "system" fn field_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM, id: usize, data: usize) -> LRESULT {
    let f = id;
    match msg {
        WM_NCDESTROY => {
            // SAFETY: `data` is the box `form_ensure_controls` gave this subclass, freed exactly once, here.
            unsafe {
                let _ = RemoveWindowSubclass(hwnd, Some(field_proc), id);
                drop(Box::from_raw(data as *mut WeakScreen));
            }
        }
        WM_KEYDOWN => {
            // SAFETY: `data` is the subclass's `Box<WeakScreen>`, alive until WM_NCDESTROY.
            let weak = unsafe { &*(data as *const WeakScreen) };
            let vk = wp.0 as u16;
            let ctrl = key_down(VK_CONTROL.0);
            if vk == VK_TAB.0 {
                let step = if key_down(VK_SHIFT.0) { -1 } else { 1 };
                if let Some(next) = ask(weak, |s| s.edits[s.next_field(f, step)]).flatten() {
                    focus(Some(next));
                }
                return LRESULT(0);
            }
            if ctrl && vk == u16::from(b'S') {
                if let Some(screen) = weak.upgrade() {
                    screen.call(|s, cx| {
                        if let Some(s) = s.as_any_mut().downcast_mut::<FormScreen>() {
                            s.form_save(cx);
                        }
                    });
                }
                return LRESULT(0);
            }
            if ctrl && vk == u16::from(b'A') {
                // SAFETY: selects the edit's own text.
                unsafe {
                    SendMessageW(hwnd, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
                }
                return LRESULT(0);
            }
            if vk == VK_ESCAPE.0 {
                // SAFETY: a plain query of our own control's parent.
                focus(unsafe { GetParent(hwnd) }.ok());
                return LRESULT(0);
            }
            if vk == VK_RETURN.0 && !is_multiline(f) {
                if let Some(next) = ask(weak, |s| s.edits[s.next_field(f, 1)]).flatten() {
                    focus(Some(next));
                }
                return LRESULT(0);
            }
        }
        WM_CHAR => {
            // The control characters of the keys handled above, which an edit would otherwise beep at or type.
            if char::from_u32(wp.0 as u32).is_some_and(|c| form_shortcut_character(c, is_multiline(f))) {
                return LRESULT(0);
            }
        }
        WM_MOUSEWHEEL => {
            // SAFETY: `data` is the subclass's `Box<WeakScreen>`, alive until WM_NCDESTROY.
            let weak = unsafe { &*(data as *const WeakScreen) };
            // The form scrolls under the pointer unless a long box has more of its own to show.
            let own = is_multiline(f) && {
                // SAFETY: asks our own edit for its line count.
                let lines = unsafe { SendMessageW(hwnd, EM_GETLINECOUNT, None, None) }.0;
                ask(weak, |s| lines > s.shown_rows(f) as isize).unwrap_or(false)
            };
            if !own {
                // SAFETY: forwards the wheel to our own control's parent, the pane.
                unsafe {
                    if let Ok(parent) = GetParent(hwnd) {
                        SendMessageW(parent, msg, Some(wp), Some(lp));
                    }
                }
                return LRESULT(0);
            }
        }
        _ => {}
    }
    // SAFETY: the default handling of a subclassed window's message.
    unsafe { DefSubclassProc(hwnd, msg, wp, lp) }
}
