//! Port of app/screen_settings_github_internal.h: the GitHub account form's fields, actions and state (C
//! `GithubForm`), and the native single-line boxes it shares with the Forge account form (the C repeats them in each
//! form's view file: the box proc, placing, creating).

use super::internal::{margin_of, wide};
use crate::screens::{Cx, Screen, WeakScreen};
use crate::store::Slot;
use crate::theme::{FontId, font, theme_apply_control};
use briareus_core::api::ApiClient;
use briareus_core::json::Json;
use std::cell::Cell;
use std::collections::hash_map::RandomState;
use std::hash::BuildHasher;
use std::rc::Rc;
use std::sync::Arc;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{CreateRectRgn, EqualRect, IntersectRect, SetWindowRgn};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, SetFocus, VK_CONTROL, VK_ESCAPE, VK_RETURN, VK_SHIFT, VK_TAB};
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, GetParent, HMENU, MoveWindow, SW_HIDE, SW_SHOWNA, SendMessageW, ShowWindow, WINDOW_EX_STYLE, WINDOW_STYLE,
    WM_CHAR, WM_KEYDOWN, WM_MOUSEWHEEL, WM_NCDESTROY, WM_SETFONT, WS_CHILD, WS_TABSTOP,
};
use windows::core::{PCWSTR, w};

pub const GH_LABEL: usize = 0;
pub const GH_TOKEN: usize = 1;
pub const GH_COUNT: usize = 2;

pub const ACT_GITHUB_SAVE: i32 = 1700;
pub const ACT_GITHUB_DELETE: i32 = 1701;
pub const ACT_GITHUB_REPO: i32 = 1702;
pub const ACT_GITHUB_FOCUS: i32 = 1703;

pub const ID_GITHUB_FIELD: i32 = 2600;

// The Edit control's styles, notifications and messages the forms use (not all are in the windows crate's typed sets).
pub const ES_PASSWORD: u32 = 0x0020;
pub const ES_AUTOHSCROLL: u32 = 0x0080;
pub const EN_SETFOCUS: i32 = 0x0100;
pub const EN_KILLFOCUS: i32 = 0x0200;
pub const EN_CHANGE: i32 = 0x0300;
pub const EM_SETSEL: u32 = 0x00B1;
pub const EM_SETLIMITTEXT: u32 = 0x00C5;
pub const EM_SETCUEBANNER: u32 = 0x1501;

/// One GitHub account's form (C `GithubForm`).
pub struct GithubForm {
    /// Owned server metadata; never the token.
    pub(crate) row: Json,
    /// The draft project assignment.
    pub(crate) repos: Json,
    /// 0 until the account is saved.
    pub(crate) id: f64,
    /// What the C keeps as the screen's id: `settings-github:new`, then `settings-github:<id>` once saved. The
    /// `ScreenRef`'s own id is fixed at creation.
    pub(crate) form_id: String,
    /// The write-only token lives only in its password edit and the outgoing request.
    pub(crate) edits: [Option<HWND>; GH_COUNT],
    pub(crate) rects: [RECT; GH_COUNT],
    pub(crate) laid: [bool; GH_COUNT],
    pub(crate) clipped: [bool; GH_COUNT],
    pub(crate) req_save: Slot,
    pub(crate) req_delete: Slot,
    /// The connection and token identity owning this draft.
    pub(crate) client: Option<Arc<ApiClient>>,
    pub(crate) device: Option<String>,
    pub(crate) dirty: bool,
    pub(crate) filling: bool,
    pub(crate) shown: bool,
    pub(crate) tab_dot: bool,
    /// The box with the focus, -1 for none; shared with the boxes' paint, which draws its border.
    pub(crate) focused: Rc<Cell<isize>>,
    pub(crate) focus_first: Option<usize>,
    pub(crate) error: Option<String>,
    /// What each box held when last filled or seen (see [`KnownText`]).
    pub(crate) known: KnownText<GH_COUNT>,
}

// MARK: - The boxes both account forms share

/// A hash of each box's text as last filled or seen. A box's change notice arrives after the callback that filled it
/// (the pane defers it while the form is busy, where the C ignored it synchronously under `filling`), so a notice whose
/// text is what the box already held is no edit. Hashes, so a token is not kept a second time.
pub struct KnownText<const N: usize> {
    hashes: [u64; N],
    hasher: RandomState,
}

impl<const N: usize> Default for KnownText<N> {
    fn default() -> Self {
        let hasher = RandomState::new();
        let empty = hasher.hash_one("");
        KnownText { hashes: [empty; N], hasher }
    }
}

impl<const N: usize> KnownText<N> {
    /// Box `f` now holds `text`.
    pub fn set(&mut self, f: usize, text: &str) {
        self.hashes[f] = self.hasher.hash_one(text);
    }
    /// Box `f` says it changed to `text`: whether that is news, which it then knows.
    pub fn changed(&mut self, f: usize, text: &str) -> bool {
        let hash = self.hasher.hash_one(text);
        if hash == self.hashes[f] {
            return false;
        }
        self.hashes[f] = hash;
        true
    }
}

/// A form of single-line boxes whose keys go to it (Tab, Return, Ctrl+S).
pub(crate) trait FieldForm: Screen + Sized {
    const COUNT: usize;
    fn field_edit(&self, f: usize) -> Option<HWND>;
    fn save_form(&mut self, cx: &Cx);
}

/// What a box's key asks of its form.
type FormCall<F> = dyn FnOnce(&mut F, &Cx);

fn key_down(vk: u16) -> bool {
    // SAFETY: GetKeyState only reads this thread's keyboard state.
    unsafe { GetKeyState(vk as i32) as u16 & 0x8000 != 0 }
}

pub(crate) fn focus(edit: Option<HWND>) {
    if let Some(edit) = edit {
        // SAFETY: focuses one of our own child Edits.
        unsafe {
            let _ = SetFocus(Some(edit));
        }
    }
}

/// Sets a box's cue banner.
pub(crate) fn set_cue(edit: HWND, cue: &str) {
    let w = wide(cue);
    // SAFETY: the buffer outlives the synchronous message.
    unsafe {
        SendMessageW(edit, EM_SETCUEBANNER, Some(WPARAM(1)), Some(LPARAM(w.as_ptr() as isize)));
    }
}

/// Tab, Return, Ctrl+S, Ctrl+A and Escape in a box, and the wheel over it scrolls the page (C `github_field_proc`,
/// `forge_field_proc`). The reference data is a leaked `Box<WeakScreen>`, taken back when the box is destroyed.
unsafe extern "system" fn field_proc<F: FieldForm>(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM, id: usize, data: usize) -> LRESULT {
    let f = id;
    // SAFETY: `data` is the `Box<WeakScreen>` `create_box` gave this subclass; it lives until WM_NCDESTROY.
    let weak = unsafe { &*(data as *const WeakScreen) };
    let on_form = |g: Box<FormCall<F>>| {
        if let Some(screen) = weak.upgrade() {
            screen.call(move |s, cx| {
                if let Some(s) = s.as_any_mut().downcast_mut::<F>() {
                    g(s, cx);
                }
            });
        }
    };
    let ctrl = key_down(VK_CONTROL.0);
    match msg {
        WM_KEYDOWN => {
            let vk = wp.0 as u16;
            if vk == VK_TAB.0 {
                let step = if key_down(VK_SHIFT.0) { F::COUNT - 1 } else { 1 };
                on_form(Box::new(move |s, _| focus(s.field_edit((f + step) % F::COUNT))));
                return LRESULT(0);
            }
            if ctrl && vk == b'S' as u16 {
                on_form(Box::new(|s, cx| s.save_form(cx)));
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
                // SAFETY: focus moves to the pane that owns the box.
                unsafe {
                    let _ = SetFocus(GetParent(hwnd).ok());
                }
                return LRESULT(0);
            }
            if vk == VK_RETURN.0 {
                on_form(Box::new(move |s, _| focus(s.field_edit((f + 1) % F::COUNT))));
                return LRESULT(0);
            }
        }
        WM_CHAR => {
            if matches!(wp.0, 0x09 | 0x13 | 0x01 | 0x1B | 0x0D) {
                return LRESULT(0);
            }
        }
        WM_MOUSEWHEEL => {
            // SAFETY: the wheel goes on to the pane, which scrolls the page.
            unsafe {
                if let Ok(parent) = GetParent(hwnd) {
                    SendMessageW(parent, msg, Some(wp), Some(lp));
                }
            }
            return LRESULT(0);
        }
        WM_NCDESTROY => {
            // SAFETY: the subclass installed in `create_box`; its data is freed once, here.
            unsafe {
                let _ = RemoveWindowSubclass(hwnd, Some(field_proc::<F>), id);
                drop(Box::from_raw(data as *mut WeakScreen));
            }
        }
        _ => {}
    }
    // SAFETY: the default handling of the subclassed Edit.
    unsafe { DefSubclassProc(hwnd, msg, wp, lp) }
}

/// One of a form's boxes, a child of the pane's window with control id `control`, its keys going to the form
/// (C `*_ensure_controls`' loop body).
pub(crate) fn create_box<F: FieldForm>(cx: &Cx, f: usize, control: i32, password: bool, mono: bool, limit: usize, cue: &str) -> Option<HWND> {
    let owner = cx.hwnd()?;
    let style = ES_AUTOHSCROLL | if password { ES_PASSWORD } else { 0 };
    // SAFETY: a child Edit of the pane, destroyed by the form; its subclass frees its data on WM_NCDESTROY.
    let edit = unsafe {
        let module = GetModuleHandleW(None).ok().map(Into::into);
        let edit = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("EDIT"),
            PCWSTR::null(),
            WS_CHILD | WS_TABSTOP | WINDOW_STYLE(style),
            0,
            0,
            10,
            10,
            Some(owner),
            Some(HMENU(control as usize as _)),
            module,
            None,
        )
        .ok()?;
        let fid = if mono { FontId::Mono } else { FontId::Body };
        SendMessageW(edit, WM_SETFONT, Some(WPARAM(font(fid).0 as usize)), Some(LPARAM(1)));
        SendMessageW(edit, EM_SETLIMITTEXT, Some(WPARAM(limit)), Some(LPARAM(0)));
        let data = Box::into_raw(Box::new(cx.screen().downgrade())) as usize;
        if !SetWindowSubclass(edit, Some(field_proc::<F>), f, data).as_bool() {
            drop(Box::from_raw(data as *mut WeakScreen));
        }
        edit
    };
    set_cue(edit, cue);
    theme_apply_control(edit);
    Some(edit)
}

/// Moves the boxes over where the layout put them, clipped to the content (C `*_place`).
pub(crate) fn place_boxes(cx: &Cx, edits: &[Option<HWND>], rects: &[RECT], laid: &[bool], clipped: &mut [bool], shown: bool, content: &RECT, scroll_y: i32) {
    let m = cx.pane().map_or(0, |p| margin_of(&p));
    for f in 0..edits.len() {
        let Some(e) = edits[f] else { continue };
        // SAFETY: moving, clipping, showing and hiding our own child Edit; the region is handed to the window.
        unsafe {
            if !shown || !laid[f] {
                let _ = ShowWindow(e, SW_HIDE);
                continue;
            }
            let lr = rects[f];
            let r = RECT { left: content.left + m + lr.left, top: content.top + lr.top - scroll_y, right: content.left + m + lr.right, bottom: content.top + lr.bottom - scroll_y };
            let mut visible = RECT::default();
            if !IntersectRect(&mut visible, &r, content).as_bool() {
                let _ = ShowWindow(e, SW_HIDE);
                continue;
            }
            let _ = MoveWindow(e, r.left, r.top, r.right - r.left, r.bottom - r.top, true);
            let now = !EqualRect(&visible, &r).as_bool();
            if now {
                let rgn = CreateRectRgn(visible.left - r.left, visible.top - r.top, visible.right - r.left, visible.bottom - r.top);
                SetWindowRgn(e, Some(rgn), true);
            } else if clipped[f] {
                SetWindowRgn(e, None, true);
            }
            clipped[f] = now;
            let _ = ShowWindow(e, SW_SHOWNA);
        }
    }
}

/// Hides the boxes (C `*_visible(false)`).
pub(crate) fn hide_boxes(edits: &[Option<HWND>]) {
    for e in edits.iter().flatten() {
        // SAFETY: hides our own child Edit.
        unsafe {
            let _ = ShowWindow(*e, SW_HIDE);
        }
    }
}

/// EN_SETFOCUS on box `f`: the page scrolls it into view (C `*_command`).
pub(crate) fn focus_scroll(cx: &Cx, rect: &RECT) {
    let Some(pane) = cx.pane() else { return };
    let content = pane.content_rect();
    let px = crate::theme::px;
    let (top, bottom, y) = (rect.top - px(40), rect.bottom + px(16), pane.scroll_y());
    if top < y || bottom > y + (content.bottom - content.top) {
        pane.scroll_to(top);
    }
    pane.repaint();
}
