//! Port of app/screen_provider_settings_controls.c: the tabs, the native edits over the boxes, and the Binary and
//! Mode menus.

use super::fields::{is_multiline, set_edit_text};
use super::internal::*;
use super::{FIELDS, g_tab};
use crate::common::{doc_tab, form_shortcut_character};
use crate::doc::Doc;
use crate::screens::{Cx, WeakScreen};
use crate::theme::{FontId, font, px, theme_apply_control};
use briareus_core::json::Json;
use briareus_core::strutil::utf8_to_wide;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{CreateRectRgn, EqualRect, IntersectRect, SetWindowRgn};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, SetFocus, VK_CONTROL, VK_ESCAPE, VK_RETURN, VK_SHIFT, VK_TAB};
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DestroyMenu, GetClientRect, GetParent, HMENU, MF_CHECKED, MF_STRING,
    MENU_ITEM_FLAGS, MoveWindow, SW_HIDE, SW_SHOWNA, SendMessageW, ShowWindow, TPM_LEFTALIGN, TPM_RETURNCMD, TPM_TOPALIGN,
    TrackPopupMenu, WINDOW_EX_STYLE, WINDOW_STYLE, WM_CHAR, WM_KEYDOWN, WM_MOUSEWHEEL, WM_NCDESTROY, WM_SETFONT, WS_CHILD,
    WS_TABSTOP,
};
use windows::core::{PCWSTR, w};

const ES_MULTILINE: u32 = 0x0004;
const ES_PASSWORD: u32 = 0x0020;
const ES_AUTOVSCROLL: u32 = 0x0040;
const ES_AUTOHSCROLL: u32 = 0x0080;
const ES_WANTRETURN: u32 = 0x1000;
const EM_SETSEL: u32 = 0x00B1;
const EM_GETLINECOUNT: u32 = 0x00BA;
const EM_SETLIMITTEXT: u32 = 0x00C5;
const EM_SETCUEBANNER: u32 = 0x1501;

const TABS: [(&str, char); T_COUNT] = [("Provider", '\u{E713}'), ("Models", '\u{E8FD}'), ("Status", '\u{E9D9}')];

impl FormScreen {
    /// The tab shown: Status only once the provider is saved.
    pub(crate) fn open_tab(&self) -> usize {
        if g_tab() == T_STATUS && self.id == 0 { T_PROVIDER } else { g_tab() }
    }

    pub(crate) fn layout_tabs(&mut self, doc: &mut Doc, x: i32, w: i32) {
        let h = px(42);
        let (mut tx, mut ty) = (x, doc.y);
        let open = self.open_tab();
        for (t, (title, glyph)) in TABS.iter().enumerate() {
            if t == T_STATUS && self.id == 0 {
                continue;
            }
            let changed = self.dirty && self.tab_changed(t);
            if t == open {
                self.tab_dot = changed;
            }
            let title = if changed { format!("{title} \u{2022}") } else { title.to_string() };
            doc_tab(doc, &mut tx, &mut ty, x, x + w, h, *glyph, &title, None, t == open, ACT_TAB, t as isize);
        }
        doc.y = ty + h;
        doc.rule(x, w);
        doc.space(px(18));
    }

    // MARK: The edits

    pub(crate) fn form_place(&mut self, cx: &Cx, content: &RECT, scroll_y: i32) {
        let Some(pane) = cx.pane() else { return };
        let mut client = RECT::default();
        // SAFETY: the pane's own window.
        unsafe {
            let _ = GetClientRect(pane.hwnd(), &mut client);
        }
        let m = (client.right - client.left - pane.content_width()) / 2;
        for f in 0..F_COUNT {
            let Some(e) = self.edits[f] else { continue };
            // SAFETY: shows, hides, moves and clips our own child Edit; the region is handed to the window.
            unsafe {
                if !self.shown || !self.laid[f] {
                    let _ = ShowWindow(e, SW_HIDE);
                    continue;
                }
                let rf = self.rects[f];
                let r = RECT {
                    left: content.left + m + rf.left,
                    top: content.top + rf.top - scroll_y,
                    right: content.left + m + rf.right,
                    bottom: content.top + rf.bottom - scroll_y,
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
                } else if self.clipped[f] {
                    SetWindowRgn(e, None, true);
                }
                self.clipped[f] = clipped;
                let _ = ShowWindow(e, SW_SHOWNA);
            }
        }
    }

    /// The next field laid out with an edit, `step` 1 or -1 from `from`, wrapping.
    pub(crate) fn next_field(&self, from: usize, step: i32) -> usize {
        let n = F_COUNT as i32;
        for k in 1..=n {
            let f = (from as i32 + step * k).rem_euclid(n) as usize;
            if self.edits[f].is_some() && self.laid[f] {
                return f;
            }
        }
        from
    }

    /// Creates the edits once the pane is known, then fills them from the row.
    pub(crate) fn form_ensure_controls(&mut self, cx: &Cx) {
        if self.edits[F_LABEL].is_some() {
            return;
        }
        let Some(owner) = cx.hwnd() else { return };
        for (f, def) in FIELDS.iter().enumerate() {
            let mut style = WS_TABSTOP.0
                | if is_multiline(f) { ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN } else { ES_AUTOHSCROLL }
                | if def.secret { ES_PASSWORD } else { 0 };
            style |= WS_CHILD.0;
            // SAFETY: a child Edit of the pane, destroyed in `destroy`; its subclass frees its data on WM_NCDESTROY.
            let edit = unsafe {
                let module = GetModuleHandleW(None).ok().map(Into::into);
                let Ok(e) = CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    w!("EDIT"),
                    w!(""),
                    WINDOW_STYLE(style),
                    0,
                    0,
                    10,
                    10,
                    Some(owner),
                    Some(HMENU((ID_FIELD as usize + f) as _)),
                    module,
                    None,
                ) else {
                    continue;
                };
                let hfont = font(if def.mono { FontId::Mono } else { FontId::Body });
                SendMessageW(e, WM_SETFONT, Some(WPARAM(hfont.0 as usize)), Some(LPARAM(1)));
                SendMessageW(e, EM_SETLIMITTEXT, Some(WPARAM(0)), Some(LPARAM(0)));
                if let Some(cue) = def.cue {
                    let wide = utf8_to_wide(cue);
                    SendMessageW(e, EM_SETCUEBANNER, Some(WPARAM(1)), Some(LPARAM(wide.as_ptr() as isize)));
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
        self.form_fill();
    }

    /// Builds the Binary menu: every supported id, the current one checked. The caller destroys it.
    pub(crate) fn binary_menu(&self) -> HMENU {
        // SAFETY: a new popup menu filled with our own items.
        unsafe {
            let m = CreatePopupMenu().unwrap_or_default();
            for i in 0..self.binary_count() {
                let id = self.binary_id(i);
                append_item(m, i + 1, &super::binary::binary_title(id), id == Some(self.binary.as_str()));
            }
            m
        }
    }

    pub(crate) fn select_binary(&mut self, cx: &Cx, binary: &str) {
        if store_busy(self) || binary.is_empty() || binary == self.binary {
            return;
        }
        self.cancel_login(cx);
        self.req_test = None;
        self.binary = binary.to_string();
        // Keep every edit and the optional mode so switching back restores unsaved values.
        self.test_result = None;
        self.form_changed(cx);
        cx.relayout();
    }

    pub(crate) fn pick_binary(&mut self, cx: &Cx, pt: POINT) {
        // The menu pumps messages; retain its IDs if the catalog arrives while it is open.
        let mut ids = Json::array();
        for i in 0..self.binary_count() {
            ids.push(self.binary_id(i));
        }
        let chosen = popup_menu(cx, self.binary_menu(), pt);
        if chosen >= 1 && chosen as usize <= ids.count() {
            let id = ids.at(chosen as usize - 1).str().unwrap_or("").to_string();
            self.select_binary(cx, &id);
        }
    }

    pub(crate) fn select_mode(&mut self, cx: &Cx, token: bool) {
        if store_busy(self) || !super::binary::mode_offered(&self.binary) || token == self.token {
            return;
        }
        // Switching back brings back what the endpoint/key boxes hold.
        self.cancel_login(cx);
        self.req_test = None;
        self.token = token;
        self.test_result = None;
        self.form_changed(cx);
        cx.relayout();
    }

    pub(crate) fn pick_mode(&mut self, cx: &Cx, pt: POINT) {
        // SAFETY: a new popup menu filled with our own items.
        let m = unsafe { CreatePopupMenu().unwrap_or_default() };
        append_item(m, 1, "Login", !self.token);
        append_item(m, 2, "API token", self.token);
        let chosen = popup_menu(cx, m, pt);
        if chosen != 0 {
            self.select_mode(cx, chosen == 2);
        }
    }
}

/// A save or delete under way locks the binary and the mode.
fn store_busy(s: &FormScreen) -> bool {
    crate::store::is_pending(&s.req_save) || crate::store::is_pending(&s.req_delete)
}

fn popup_menu(cx: &Cx, menu: HMENU, pt: POINT) -> i32 {
    let owner = cx.hwnd().unwrap_or_default();
    // SAFETY: our own menu, destroyed here; TPM_RETURNCMD returns the chosen id.
    unsafe {
        let chosen = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_LEFTALIGN | TPM_TOPALIGN, pt.x, pt.y, None, owner, None);
        let _ = DestroyMenu(menu);
        chosen.0
    }
}

fn append_item(menu: HMENU, id: usize, text: &str, checked: bool) {
    let wide = utf8_to_wide(text);
    let flags = MF_STRING | if checked { MF_CHECKED } else { MENU_ITEM_FLAGS(0) };
    // SAFETY: `wide` is NUL-terminated and outlives the call; the menu copies it.
    unsafe {
        let _ = AppendMenuW(menu, flags, id, PCWSTR(wide.as_ptr()));
    }
}

fn key_down(vk: u16) -> bool {
    // SAFETY: GetKeyState only reads this thread's keyboard state.
    unsafe { GetKeyState(vk as i32) as u16 & 0x8000 != 0 }
}

/// Runs `f` on the form behind a field's subclass now, or once its running callback returns.
fn form_call(data: usize, f: impl FnOnce(&mut FormScreen, &Cx) + 'static) {
    // SAFETY: `data` is the `Box<WeakScreen>` given to the subclass; it lives until WM_NCDESTROY.
    let weak = unsafe { &*(data as *const WeakScreen) };
    if let Some(screen) = weak.upgrade() {
        screen.call(move |s, cx| {
            if let Some(s) = s.as_any_mut().downcast_mut::<FormScreen>() {
                f(s, cx);
            }
        });
    }
}

/// Reads the form behind a field's subclass; `None` while it is busy or gone.
fn form_read<R>(data: usize, f: impl FnOnce(&FormScreen) -> R) -> Option<R> {
    // SAFETY: as in `form_call`.
    let weak = unsafe { &*(data as *const WeakScreen) };
    weak.upgrade()?.with_as::<FormScreen, _>(|s, _| f(s))
}

/// Tab and Shift+Tab move between the laid-out fields, Ctrl+S saves, Ctrl+A selects all, Escape hands the keys back
/// to the pane, Enter finishes the login in its code box and moves on from a one-line box.
unsafe extern "system" fn field_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM, id: usize, data: usize) -> LRESULT {
    let f = id;
    let ctrl = key_down(VK_CONTROL.0);
    let focus_next = |step: i32| {
        if let Some(Some(next)) = form_read(data, |s| s.edits[s.next_field(f, step)]) {
            // SAFETY: focuses our own child Edit.
            unsafe {
                let _ = SetFocus(Some(next));
            }
        }
    };
    match msg {
        WM_KEYDOWN => {
            let vk = wp.0 as u16;
            if vk == VK_TAB.0 {
                focus_next(if key_down(VK_SHIFT.0) { -1 } else { 1 });
                return LRESULT(0);
            }
            if ctrl && vk == b'S' as u16 {
                form_call(data, |s, cx| s.form_save(cx));
                return LRESULT(0);
            }
            if ctrl && vk == b'A' as u16 {
                // SAFETY: selects the text of this Edit.
                unsafe { SendMessageW(hwnd, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1))) };
                return LRESULT(0);
            }
            if vk == VK_ESCAPE.0 {
                // SAFETY: focuses this Edit's parent, the pane.
                unsafe {
                    let _ = SetFocus(GetParent(hwnd).ok());
                }
                return LRESULT(0);
            }
            // Enter in the login code finishes the login; elsewhere it moves on.
            if vk == VK_RETURN.0 && f == F_LOGIN_CODE {
                form_call(data, |s, cx| s.login_finish(cx));
                return LRESULT(0);
            }
            if vk == VK_RETURN.0 && !is_multiline(f) {
                focus_next(1);
                return LRESULT(0);
            }
        }
        WM_CHAR => {
            if let Some(c) = char::from_u32(wp.0 as u32)
                && form_shortcut_character(c, is_multiline(f))
            {
                return LRESULT(0);
            }
        }
        WM_MOUSEWHEEL => {
            // SAFETY: asks this Edit for its line count.
            let count = unsafe { SendMessageW(hwnd, EM_GETLINECOUNT, None, None) }.0 as i32;
            let own = is_multiline(f) && form_read(data, |s| count > s.shown_rows(f)).unwrap_or(false);
            if !own {
                // SAFETY: hands the wheel to the pane.
                unsafe {
                    if let Ok(parent) = GetParent(hwnd) {
                        SendMessageW(parent, msg, Some(wp), Some(lp));
                    }
                }
                return LRESULT(0);
            }
        }
        WM_NCDESTROY => {
            // SAFETY: the subclass installed in `form_ensure_controls`, and its data, freed once.
            unsafe {
                let _ = RemoveWindowSubclass(hwnd, Some(field_proc), id);
                drop(Box::from_raw(data as *mut WeakScreen));
            }
        }
        _ => {}
    }
    // SAFETY: the default handling of a subclassed window's message.
    unsafe { DefSubclassProc(hwnd, msg, wp, lp) }
}

/// Clears an edit (the login code once the login finished).
pub(crate) fn clear_edit(edit: Option<HWND>) {
    if let Some(e) = edit {
        set_edit_text(e, "");
    }
}
