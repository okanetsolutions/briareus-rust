//! Port of app/dialogs.c, app/dialogs.h and app/dialogs_input_internal.h: modal dialogs (rename, one line of text,
//! a password, an errand's input, an item's title and body, a usage range, a mail reply draft) and the dialog theming
//! helpers (`dialog_theme`, `dialog_ctl_color`).
//!
//! Each dialog is a template of res/briareus.rc run by `DialogBoxParamW` between `app::modal_begin`/`modal_end`. Its
//! state is a `Box` whose pointer rides in `DWLP_USER` while the dialog runs and is taken back when it ends. The proc
//! only ever borrows it shared (a message sent from inside a handler re-enters the proc); what the dialog answers is
//! kept in `RefCell`s, borrowed only between Win32 calls.

use crate::app;
use crate::canvas::Canvas;
use crate::pane::Pane;
use crate::screens::ScreenRef;
use crate::theme::{
    Color, DT_CENTER, DT_SINGLELINE, DT_VCENTER, FontId, blend, format_clock, px, theme, theme_apply_control,
    theme_apply_window,
};
use crate::saved_prompts::{PromptOwner, PromptPicker, Reach};
use crate::voice::{VoiceNote, VoiceState};
use briareus_core::board::BoardAction;
use briareus_core::memories::{BODY_LIMIT, DESCRIPTION_LIMIT, MEMORY_TYPES, MemoryContent, NAME_LIMIT};
use briareus_core::saved_prompt::{saved_prompt_insert, saved_prompt_scope_allowed};
use briareus_core::usage::{UsageRange, usage_range_make};
use briareus_core::mail_reply::mail_reply_body;
use briareus_core::strutil::{utf8_to_wide, wide_to_utf8};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateRoundRectRgn, CreateSolidBrush, DeleteObject, EndPaint, HBRUSH, HDC, InflateRect, InvalidateRect,
    MapWindowPoints, PAINTSTRUCT, SetBkColor, SetBkMode, SetTextColor, SetWindowRgn, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{DRAWITEMSTRUCT, SetWindowTheme};
use windows::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, GetFocus, SetFocus};
use windows::Win32::UI::WindowsAndMessaging::{
    DLGPROC, DialogBoxParamW, EndDialog, EnumChildWindows, GWL_STYLE, GetClassNameW, GetClientRect, GetDlgCtrlID, GetDlgItem,
    GetWindowLongPtrW, GetWindowLongW, GetWindowRect, GetWindowTextLengthW, GetWindowTextW, HWND_TOPMOST, IsWindowVisible,
    KillTimer, MB_ICONINFORMATION, MB_OK, MessageBoxW, SW_SHOW, SetTimer,
    SW_HIDE, SWP_NOMOVE, SWP_NOSIZE, SendMessageW, SetDlgItemTextW, SetWindowLongPtrW, SetWindowPos,
    SetWindowTextW, ShowWindow, WINDOW_LONG_PTR_INDEX, WM_CLOSE, WM_COMMAND, WM_CTLCOLORBTN, WM_CTLCOLORDLG,
    WM_CTLCOLOREDIT, WM_CTLCOLORLISTBOX, WM_CTLCOLORSTATIC, WM_DESTROY, WM_DRAWITEM, WM_INITDIALOG, WM_PAINT,
    WM_SHOWWINDOW, WM_TIMER,
};
use windows::core::{PCWSTR, w};

/// The resource ids of res/resource.h: the dialog templates and their controls.
pub mod ids {
    pub const IDI_APP: i32 = 101;
    pub const IDR_MANIFEST: i32 = 2;

    pub const IDC_MODEL: i32 = 204;
    pub const IDC_EFFORT: i32 = 205;
    pub const IDC_NOTE: i32 = 206;
    pub const IDC_START: i32 = 208;
    pub const IDC_MIC: i32 = 209;
    pub const IDC_MODEL_LABEL: i32 = 210;
    pub const IDC_EFFORT_LABEL: i32 = 211;
    pub const IDC_RECORDING: i32 = 215;

    pub const IDD_RENAME: i32 = 300;
    pub const IDC_TITLE: i32 = 301;
    pub const IDC_TITLE_LABEL: i32 = 302;

    pub const IDD_ACTION_INPUT: i32 = 500;
    pub const IDC_INPUT: i32 = 501;
    pub const IDC_HINT: i32 = 502;
    pub const IDC_PROMPT_LIBRARY: i32 = 503;

    pub const IDD_EDIT_ITEM: i32 = 700;
    pub const IDC_EDIT_TITLE: i32 = 701;
    pub const IDC_EDIT_BODY: i32 = 702;
    pub const IDC_EDIT_TITLE_LABEL: i32 = 703;
    pub const IDC_EDIT_BODY_LABEL: i32 = 704;

    pub const IDD_USAGE_RANGE: i32 = 800;
    pub const IDC_USAGE_FROM: i32 = 801;
    pub const IDC_USAGE_TO: i32 = 802;

    pub const IDD_MAIL_REPLY: i32 = 900;
    pub const IDD_ACTION_RUNTIME: i32 = 1000;

    pub const IDD_EDIT_MEMORY: i32 = 1100;
    pub const IDC_MEMORY_NAME: i32 = 1101;
    pub const IDC_MEMORY_TYPE: i32 = 1102;
    pub const IDC_MEMORY_DESCRIPTION: i32 = 1103;
    pub const IDC_MEMORY_BODY: i32 = 1104;
    pub const IDD_MERGE_MEMORIES: i32 = 1200;

    pub const IDS_APP_TITLE: i32 = 1000;

    /// The standard buttons (winuser.h).
    pub const IDOK: i32 = 1;
    pub const IDCANCEL: i32 = 2;
}

use ids::*;

/// The Win32 message and flag values the dialogs use, as plain numbers (winuser.h).
pub(crate) mod win {
    pub const DM_SETDEFID: u32 = 0x0401;
    pub const EM_SETSEL: u32 = 0x00B1;
    pub const EM_GETRECT: u32 = 0x00B2;
    pub const EM_SETRECT: u32 = 0x00B3;
    pub const EM_SETLIMITTEXT: u32 = 0x00C5;
    pub const EM_SETPASSWORDCHAR: u32 = 0x00CC;
    pub const EM_SETMARGINS: u32 = 0x00D3;
    pub const EC_LEFTMARGIN: usize = 0x0001;
    pub const EC_RIGHTMARGIN: usize = 0x0002;
    pub const ES_MULTILINE: i32 = 0x0004;
    pub const EN_SETFOCUS: u32 = 0x0100;
    pub const EN_KILLFOCUS: u32 = 0x0200;
    pub const EN_CHANGE: u32 = 0x0300;
    pub const CBN_SELCHANGE: u32 = 1;
    pub const CB_ADDSTRING: u32 = 0x0143;
    pub const CB_GETCURSEL: u32 = 0x0147;
    pub const CB_RESETCONTENT: u32 = 0x014B;
    pub const CB_SETCURSEL: u32 = 0x014E;
    pub const ODT_BUTTON: u32 = 4;
    pub const ODS_SELECTED: u32 = 0x0001;
    pub const ODS_DISABLED: u32 = 0x0004;
    pub const ODS_FOCUS: u32 = 0x0010;
}

/// `DWLP_USER`: the dialog's own pointer slot, after its message result and its procedure.
const DWLP_USER: WINDOW_LONG_PTR_INDEX = WINDOW_LONG_PTR_INDEX((2 * size_of::<isize>()) as i32);

thread_local! {
    static DIALOG_BRUSH: Cell<HBRUSH> = Cell::new(HBRUSH::default());
    static EDIT_BRUSH: Cell<HBRUSH> = Cell::new(HBRUSH::default());
}

// MARK: - Controls

fn colorref(c: Color) -> COLORREF {
    COLORREF(c)
}

/// The control `id` of `dialog` (null when it has none).
pub(crate) fn item(dialog: HWND, id: i32) -> HWND {
    // SAFETY: GetDlgItem only reads the window tree.
    unsafe { GetDlgItem(Some(dialog), id) }.unwrap_or_default()
}

/// `SendMessageW` with plain numbers.
pub(crate) fn send(hwnd: HWND, msg: u32, wp: usize, lp: isize) -> isize {
    // SAFETY: every message sent through here takes numbers, or a pointer the caller keeps alive for the call.
    unsafe { SendMessageW(hwnd, msg, Some(WPARAM(wp)), Some(LPARAM(lp))) }.0
}

fn window_text(h: HWND) -> String {
    // SAFETY: the buffer is as long as the text plus its terminator.
    unsafe {
        let n = GetWindowTextLengthW(h).max(0) as usize;
        let mut buf = vec![0u16; n + 1];
        let got = GetWindowTextW(h, &mut buf).max(0) as usize;
        wide_to_utf8(&buf[..got.min(n)])
    }
}

/// A control's text with Windows' CRLF line breaks as LF.
pub(crate) fn control_text(dialog: HWND, id: i32) -> String {
    window_text(item(dialog, id)).replace("\r\n", "\n")
}

/// Sets a control's text, LF line breaks shown as the CRLF an Edit needs.
pub(crate) fn set_control_text(dialog: HWND, id: i32, text: &str) {
    let wide = utf8_to_wide(&text.replace('\n', "\r\n"));
    // SAFETY: `wide` is NUL-terminated and outlives the call.
    let _ = unsafe { SetDlgItemTextW(dialog, id, PCWSTR(wide.as_ptr())) };
}

fn set_window_title(dialog: HWND, text: &str) {
    let wide = utf8_to_wide(text);
    // SAFETY: as above.
    let _ = unsafe { SetWindowTextW(dialog, PCWSTR(wide.as_ptr())) };
}

fn enable(dialog: HWND, id: i32, enabled: bool) {
    // SAFETY: enabling a child control of the dialog.
    let _ = unsafe { EnableWindow(item(dialog, id), enabled) };
}

fn focus(dialog: HWND, id: i32) {
    // SAFETY: focusing a child control of the dialog.
    let _ = unsafe { SetFocus(Some(item(dialog, id))) };
}

fn end(dialog: HWND, result: i32) {
    // SAFETY: ends the dialog box this proc runs.
    let _ = unsafe { EndDialog(dialog, result as isize) };
}

fn loword(wp: WPARAM) -> i32 {
    (wp.0 & 0xFFFF) as i32
}
fn hiword(wp: WPARAM) -> u32 {
    ((wp.0 >> 16) & 0xFFFF) as u32
}

// MARK: - Theming

unsafe extern "system" fn theme_child(child: HWND, _lp: LPARAM) -> windows::core::BOOL {
    let mut class = [0u16; 32];
    // SAFETY: the buffer's length is passed with it.
    let n = unsafe { GetClassNameW(child, &mut class) }.max(0) as usize;
    let name = wide_to_utf8(&class[..n]).to_ascii_lowercase();
    match name.as_str() {
        "button" | "listbox" | "edit" => theme_apply_control(child),
        "combobox" => {
            let style = if theme().dark { w!("DarkMode_CFD") } else { w!("Explorer") };
            // SAFETY: static strings.
            let _ = unsafe { SetWindowTheme(child, style, PCWSTR::null()) };
        }
        _ => {}
    }
    true.into()
}

fn replace_brush(slot: &'static std::thread::LocalKey<Cell<HBRUSH>>, color: Color) -> HBRUSH {
    slot.with(|b| {
        let old = b.get();
        if !old.is_invalid() {
            // SAFETY: the brush was made here and no paint holds it any more.
            let _ = unsafe { DeleteObject(old.into()) };
        }
        // SAFETY: a plain solid brush, kept until it is replaced.
        let brush = unsafe { CreateSolidBrush(colorref(color)) };
        b.set(brush);
        brush
    })
}

/// Applies the theme to a dialog and its controls.
pub fn dialog_theme(dialog: HWND) {
    theme_apply_window(dialog);
    // SAFETY: the callback only themes each child.
    let _ = unsafe { EnumChildWindows(Some(dialog), Some(theme_child), LPARAM(0)) };
    replace_brush(&DIALOG_BRUSH, theme().background);
}

/// Paints dialog backgrounds and static text in the theme; call from WM_CTLCOLOR* handlers. 0 for other messages.
pub fn dialog_ctl_color(dialog: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let _ = (dialog, lp);
    let t = theme();
    let hdc = HDC(wp.0 as _);
    if msg == WM_CTLCOLORDLG || msg == WM_CTLCOLORSTATIC || msg == WM_CTLCOLORBTN {
        // SAFETY: the control's device context for this paint, handed over by the message.
        unsafe {
            SetTextColor(hdc, colorref(t.text));
            SetBkColor(hdc, colorref(t.background));
            SetBkMode(hdc, TRANSPARENT);
        }
        let mut brush = DIALOG_BRUSH.with(Cell::get);
        if brush.is_invalid() {
            brush = replace_brush(&DIALOG_BRUSH, t.background);
        }
        return LRESULT(brush.0 as isize);
    }
    if msg == WM_CTLCOLOREDIT || msg == WM_CTLCOLORLISTBOX {
        // SAFETY: as above.
        unsafe {
            SetTextColor(hdc, colorref(t.text));
            SetBkColor(hdc, colorref(t.elevated));
        }
        return LRESULT(replace_brush(&EDIT_BRUSH, t.elevated).0 as isize);
    }
    LRESULT(0)
}

/// Static text in the secondary colour (labels, notes) or the danger colour (errors), on the dialog's background.
fn dialog_static_color(dialog: HWND, wp: WPARAM, lp: LPARAM, color: Color) -> isize {
    let brush = dialog_ctl_color(dialog, WM_CTLCOLORSTATIC, wp, lp);
    // SAFETY: as in `dialog_ctl_color`.
    unsafe { SetTextColor(HDC(wp.0 as _), colorref(color)) };
    brush.0
}

// MARK: - Running a dialog

/// A dialog box over one of our windows keeps the others waiting too (`app::modal_begin`); one asked from elsewhere
/// (a null `owner`) does not. `state` rides in the dialog's `DWLP_USER` (set by the proc's WM_INITDIALOG with
/// [`attach_state`]) and comes back with the dialog's result: -1 when the template could not be loaded.
pub(crate) fn modal_box<S>(id: i32, owner: HWND, proc: DLGPROC, state: Box<S>) -> (isize, Box<S>) {
    let raw = Box::into_raw(state);
    let owned = !owner.is_invalid();
    if owned {
        app::modal_begin(owner);
    }
    // SAFETY: the template is a resource of this executable; `raw` stays valid until it is taken back below, after
    // the dialog (and every message to its proc) has ended.
    let result = unsafe {
        let module = GetModuleHandleW(None).ok().map(Into::into);
        DialogBoxParamW(module, PCWSTR(id as usize as *const u16), owned.then_some(owner), proc, LPARAM(raw as isize))
    };
    if owned {
        app::modal_end();
    }
    // SAFETY: `raw` came from `Box::into_raw` above and the dialog no longer reaches it.
    (result, unsafe { Box::from_raw(raw) })
}

/// Keeps WM_INITDIALOG's parameter (a [`modal_box`] state) in `DWLP_USER`.
pub(crate) fn attach_state(dialog: HWND, lp: LPARAM) {
    // SAFETY: storing a pointer in the dialog's own slot.
    unsafe { SetWindowLongPtrW(dialog, DWLP_USER, lp.0) };
}

/// The state [`attach_state`] kept, `None` before WM_INITDIALOG.
///
/// # Safety
/// `S` must be the type the dialog's [`modal_box`] was given, and the reference must not outlive the message.
pub(crate) unsafe fn dialog_state<'a, S>(dialog: HWND) -> Option<&'a S> {
    // SAFETY: the slot holds null or the `Box<S>` pointer `modal_box` keeps alive while the dialog runs.
    unsafe { (GetWindowLongPtrW(dialog, DWLP_USER) as *const S).as_ref() }
}

// MARK: - Drawing the dialogs' own controls

/// Edits lose their system border and get a rounded frame painted by the dialog, focused in the accent colour.
fn dialog_prepare_edit(dialog: HWND, id: i32) {
    let e = item(dialog, id);
    let mut r = RECT::default();
    // SAFETY: plain calls on the dialog's own Edit; the region belongs to the window once set.
    unsafe {
        let _ = GetClientRect(e, &mut r);
        let region = CreateRoundRectRgn(0, 0, r.right + 1, r.bottom + 1, px(8), px(8));
        SetWindowRgn(e, Some(region), true);
    }
    let margins = (px(8) as u32 & 0xFFFF) as isize | ((px(8) as isize & 0xFFFF) << 16);
    send(e, win::EM_SETMARGINS, win::EC_LEFTMARGIN | win::EC_RIGHTMARGIN, margins);
    // SAFETY: reads the Edit's style.
    if unsafe { GetWindowLongW(e, GWL_STYLE) } & win::ES_MULTILINE != 0 {
        let mut f = RECT::default();
        send(e, win::EM_GETRECT, 0, &mut f as *mut RECT as isize);
        f.top += px(6);
        f.bottom -= px(6);
        send(e, win::EM_SETRECT, 0, &f as *const RECT as isize);
    }
}

fn edit_frame_rect(dialog: HWND, e: HWND) -> RECT {
    let mut r = RECT::default();
    // SAFETY: plain geometry calls on the dialog's own windows.
    unsafe {
        let _ = GetWindowRect(e, &mut r);
        let mut pts = [POINT { x: r.left, y: r.top }, POINT { x: r.right, y: r.bottom }];
        MapWindowPoints(None, Some(dialog), &mut pts);
        r = RECT { left: pts[0].x, top: pts[0].y, right: pts[1].x, bottom: pts[1].y };
        let _ = InflateRect(&mut r, px(2), px(2));
    }
    r
}

fn dialog_paint_frames(dialog: HWND, ids: &[i32]) {
    let t = theme();
    let mut ps = PAINTSTRUCT::default();
    // SAFETY: WM_PAINT's own BeginPaint/EndPaint pair.
    let hdc = unsafe { BeginPaint(dialog, &mut ps) };
    for &id in ids {
        let e = item(dialog, id);
        // SAFETY: reads the Edit's visibility.
        if e.is_invalid() || !unsafe { IsWindowVisible(e) }.as_bool() {
            continue;
        }
        // Each frame is drawn on its own, since a borrowed canvas paints all of the rectangle it is given.
        let r = edit_frame_rect(dialog, e);
        let Some(mut cv) = Canvas::begin_dc(hdc, &r) else { continue };
        let local = RECT { left: 0, top: 0, right: r.right - r.left, bottom: r.bottom - r.top };
        cv.fill_rect(&local, t.background);
        // SAFETY: reads the focus.
        let focused = unsafe { GetFocus() } == e;
        cv.fill_round_rect(&local, px(9), t.elevated, if focused { t.accent } else { t.border });
        cv.end_dc();
    }
    // SAFETY: as above.
    let _ = unsafe { EndPaint(dialog, &ps) };
}

fn dialog_invalidate_frame(dialog: HWND, id: i32) {
    let e = item(dialog, id);
    if e.is_invalid() {
        return;
    }
    let r = edit_frame_rect(dialog, e);
    // SAFETY: invalidates part of the dialog.
    let _ = unsafe { InvalidateRect(Some(dialog), Some(&r), true) };
}

/// Buttons are owner-drawn as the app's: the one that goes ahead filled in the accent colour, the rest bordered.
fn dialog_draw_button(di: &DRAWITEMSTRUCT, prominent: bool) {
    let t = theme();
    let state = di.itemState.0;
    let disabled = state & win::ODS_DISABLED != 0;
    let pressed = state & win::ODS_SELECTED != 0;
    let focused = state & win::ODS_FOCUS != 0;
    let (mut fill, border, mut text) = if prominent {
        let fill = if disabled { blend(t.secondary, t.background, 0.35) } else { t.accent };
        (fill, fill, t.white)
    } else {
        (t.surface, if focused { t.accent } else { t.border }, t.text)
    };
    if pressed {
        fill = blend(t.text, fill, 0.12);
    }
    if disabled {
        text = blend(text, fill, 0.5);
    }
    let Some(mut cv) = Canvas::begin_dc(di.hDC, &di.rcItem) else { return };
    // The canvas starts at the item's corner.
    let mut rc = RECT { left: 0, top: 0, right: di.rcItem.right - di.rcItem.left, bottom: di.rcItem.bottom - di.rcItem.top };
    cv.fill_rect(&rc, t.background);
    cv.fill_round_rect(&rc, px(6), fill, border);
    let mut label = [0u16; 64];
    // SAFETY: the buffer's length is passed with it.
    let n = unsafe { GetWindowTextW(di.hwndItem, &mut label) }.max(0) as usize;
    cv.draw_textw(&label[..n], &mut rc, FontId::SubheadlineSemibold, text, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
    cv.end_dc();
}

fn dialog_draw_item(lp: LPARAM, prominent_id: i32) -> bool {
    // SAFETY: WM_DRAWITEM's lParam is the DRAWITEMSTRUCT for this message.
    let Some(di) = (unsafe { (lp.0 as *const DRAWITEMSTRUCT).as_ref() }) else { return false };
    if di.CtlType.0 != win::ODT_BUTTON {
        return false;
    }
    dialog_draw_button(di, di.CtlID as i32 == prominent_id);
    true
}

/// The theming messages every dialog answers alike; `None` for the rest. `frames` are the Edits whose frames it paints,
/// `prominent` the button filled in the accent colour, `label` the static text colour.
fn common_message(dialog: HWND, msg: u32, wp: WPARAM, lp: LPARAM, frames: &[i32], prominent: i32, label: Color) -> Option<isize> {
    match msg {
        WM_CTLCOLORSTATIC => Some(dialog_static_color(dialog, wp, lp, label)),
        WM_CTLCOLORDLG | WM_CTLCOLOREDIT | WM_CTLCOLORBTN => Some(dialog_ctl_color(dialog, msg, wp, lp).0),
        WM_PAINT => {
            dialog_paint_frames(dialog, frames);
            Some(1)
        }
        WM_DRAWITEM => Some(dialog_draw_item(lp, prominent) as isize),
        WM_CLOSE => {
            end(dialog, IDCANCEL);
            Some(1)
        }
        _ => None,
    }
}

/// An Edit's focus changed: repaint its frame. True when `wp` was that notification for `id`.
fn frame_focus(dialog: HWND, wp: WPARAM) -> bool {
    let code = hiword(wp);
    if code == win::EN_SETFOCUS || code == win::EN_KILLFOCUS {
        dialog_invalidate_frame(dialog, loword(wp));
        return true;
    }
    false
}

// MARK: - Rename

struct RenameState {
    caption: String,
    label: String,
    ok_label: String,
    current: String,
    secret: bool,
    result: RefCell<Option<String>>,
}

unsafe extern "system" fn rename_proc(dialog: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> isize {
    if msg == WM_INITDIALOG {
        attach_state(dialog, lp);
    }
    // SAFETY: this proc runs only the dialogs `rename_box` starts with a `RenameState`.
    let Some(r) = (unsafe { dialog_state::<RenameState>(dialog) }) else { return 0 };
    if let Some(answer) = common_message(dialog, msg, wp, lp, &[IDC_TITLE], IDOK, theme().secondary) {
        return answer;
    }
    match msg {
        WM_INITDIALOG => {
            dialog_theme(dialog);
            dialog_prepare_edit(dialog, IDC_TITLE);
            send(dialog, win::DM_SETDEFID, IDOK as usize, 0);
            set_window_title(dialog, &r.caption);
            set_control_text(dialog, IDC_TITLE_LABEL, &r.label);
            set_control_text(dialog, IDOK, &r.ok_label);
            set_control_text(dialog, IDC_TITLE, &r.current);
            if r.secret {
                send(item(dialog, IDC_TITLE), win::EM_SETPASSWORDCHAR, 0x25CF, 0);
                // Asked by another program (ssh), so this window has to come forward by itself.
                // SAFETY: plain window calls on the dialog.
                unsafe {
                    let _ = SetWindowPos(dialog, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE);
                    crate::app::bring_forward(dialog);
                }
            }
            send(item(dialog, IDC_TITLE), win::EM_SETSEL, 0, -1);
            focus(dialog, IDC_TITLE);
            0
        }
        WM_COMMAND => {
            let id = loword(wp);
            if id == IDC_TITLE && frame_focus(dialog, wp) {
                return 1;
            }
            if id == IDOK {
                *r.result.borrow_mut() = Some(control_text(dialog, IDC_TITLE));
                end(dialog, IDOK);
                return 1;
            }
            if id == IDCANCEL {
                end(dialog, IDCANCEL);
                return 1;
            }
            0
        }
        _ => 0,
    }
}

fn rename_box(owner: HWND, caption: &str, label: &str, ok_label: &str, current: &str, secret: bool) -> Option<String> {
    let state = RenameState {
        caption: caption.to_string(),
        label: label.to_string(),
        ok_label: ok_label.to_string(),
        current: current.to_string(),
        secret,
        result: RefCell::new(None),
    };
    let (result, state) = modal_box(IDD_RENAME, owner, Some(rename_proc), Box::new(state));
    let text = state.result.into_inner();
    if result != IDOK as isize {
        if secret && let Some(mut t) = text {
            // SAFETY: zero bytes are valid UTF-8.
            unsafe { t.as_bytes_mut().fill(0) };
        }
        return None;
    }
    text
}

/// One line of text under a caption and a label, with `ok_label` on its button; `None` when cancelled.
pub fn dialog_text(owner: HWND, caption: &str, label: &str, ok_label: &str, current: Option<&str>) -> Option<String> {
    rename_box(owner, caption, label, ok_label, current.unwrap_or(""), false)
}

/// A password or passphrase, typed hidden under `label`; `None` when cancelled.
pub fn dialog_password(owner: HWND, caption: &str, label: &str) -> Option<String> {
    rename_box(owner, caption, label, "OK", "", true)
}

/// A new title, or `None` when cancelled.
pub fn dialog_rename(owner: HWND, current: Option<&str>) -> Option<String> {
    dialog_text(owner, "Rename conversation", "Title", "Save", current)
}

// MARK: - Voice in dialogs

/// The recording clock's timer (C `SetTimer(v->dialog, 7, ..)`).
const VOICE_TIMER: usize = 7;

/// Appends dictated `text` to control `id`, a space before it unless the text there already ends in one, and puts the
/// caret at the end (C `append_control_text`).
fn append_control_text(dialog: HWND, id: i32, text: &str) {
    let current = control_text(dialog, id);
    let gap = if current.is_empty() || current.ends_with([' ', '\n', '\t']) { "" } else { " " };
    set_control_text(dialog, id, &format!("{current}{gap}{text}"));
    let edit = item(dialog, id);
    // SAFETY: a length read of the dialog's own Edit.
    let len = unsafe { GetWindowTextLengthW(edit) }.max(0) as usize;
    send(edit, win::EM_SETSEL, len, len as isize);
}

/// Tells the dialog its input changed: a multiline Edit sends no EN_CHANGE for WM_SETTEXT, and Start follows it.
fn input_changed(dialog: HWND) {
    send(dialog, WM_COMMAND, ((win::EN_CHANGE as usize) << 16) | IDC_INPUT as usize, item(dialog, IDC_INPUT).0 as isize);
}

impl InputState {
    /// A transcript joins the latest draft, so text typed while it was pending stays (C `dialog_voice_append`).
    pub(crate) fn voice_append(&self, text: &str) {
        if text.is_empty() {
            return;
        }
        let dialog = self.dialog.get();
        append_control_text(dialog, IDC_INPUT, text);
        input_changed(dialog);
    }

    /// The note's state, text or error changed (C `dialog_voice_changed`).
    fn voice_changed(self: &Rc<Self>) {
        // The note may report from inside its own record/stop; then this runs once that call returns.
        let Ok(voice) = self.voice.try_borrow() else {
            let me = Rc::downgrade(self);
            crate::store::defer(move || {
                if let Some(me) = me.upgrade() {
                    me.voice_changed();
                }
            });
            return;
        };
        let Some(note) = voice.as_ref() else { return };
        let (text, error, state) = (note.take_text(), note.take_error(), note.state());
        drop(voice);
        let dialog = self.dialog.get();
        if let Some(text) = text {
            self.voice_append(&text);
        }
        if let Some(error) = error {
            let (wt, wm) = (utf8_to_wide("Voice note"), utf8_to_wide(&error));
            let style = app::quiet_style(MB_OK | MB_ICONINFORMATION);
            // SAFETY: the strings live for the call; the dialog is our own.
            unsafe { MessageBoxW(Some(dialog), PCWSTR(wm.as_ptr()), PCWSTR(wt.as_ptr()), style) };
        }
        let label = match state {
            VoiceState::Recording => "Stop and transcribe",
            VoiceState::Transcribing => "Transcribing\u{2026}",
            VoiceState::Starting => "Starting\u{2026}",
            _ => "Record a voice note",
        };
        set_control_text(dialog, IDC_MIC, label);
        enable(dialog, IDC_MIC, matches!(state, VoiceState::Idle | VoiceState::Recording));
        // SAFETY: the dialog's own timer.
        unsafe {
            if state == VoiceState::Recording {
                SetTimer(Some(dialog), VOICE_TIMER, 1000, None);
            } else {
                let _ = KillTimer(Some(dialog), VOICE_TIMER);
                set_control_text(dialog, IDC_RECORDING, "");
            }
        }
    }

    /// C `dialog_voice_tick`.
    fn voice_tick(&self) {
        let voice = self.voice.borrow();
        let Some(note) = voice.as_ref() else { return };
        note.tick();
        if note.state() == VoiceState::Recording {
            let text = format!("Recording {} \u{B7} Esc discards", format_clock(note.elapsed()));
            set_control_text(self.dialog.get(), IDC_RECORDING, &text);
        }
    }

    /// C `dialog_voice_toggle`.
    fn voice_toggle(&self) {
        let voice = self.voice.borrow();
        let Some(note) = voice.as_ref() else { return };
        match note.state() {
            VoiceState::Recording => note.stop(),
            VoiceState::Idle => note.record(),
            _ => {}
        }
    }
}

// MARK: - Action input

/// An errand's input dialog (C `InputState`): its text, the microphone recording into it where this token may
/// transcribe, and the "feedback" saved-prompt library, bound to the dialog and the screen that asked.
pub(crate) struct InputState {
    action: BoardAction,
    number: i32,
    /// The project the library is bound to (tests change it, as the C suite does).
    pub(crate) repo: RefCell<String>,
    source: ScreenRef,
    pane: Option<Pane>,
    source_window: HWND,
    pub(crate) dialog: Cell<HWND>,
    closed: Cell<bool>,
    input: RefCell<Option<String>>,
    pub(crate) prompts: RefCell<Option<PromptPicker>>,
    voice: RefCell<Option<VoiceNote>>,
}

/// The dialog as its prompt library's owner (C `input_current`, `input_draft`, `input_insert`).
pub(crate) struct InputOwner<'a>(pub(crate) &'a InputState);

impl PromptOwner for InputOwner<'_> {
    fn prompt_current(&self, repo: Option<&str>, _identity: &str) -> bool {
        repo == Some(self.0.repo.borrow().as_str()) && self.0.current()
    }
    fn prompt_draft(&self) -> String {
        control_text(self.0.dialog.get(), IDC_INPUT)
    }
    fn prompt_insert(&mut self, body: &str) {
        let dialog = self.0.dialog.get();
        let joined = saved_prompt_insert(Some(&self.prompt_draft()), Some(body));
        set_control_text(dialog, IDC_INPUT, &joined);
        let edit = item(dialog, IDC_INPUT);
        // SAFETY: a length read and a focus move on the dialog's own Edit.
        let len = unsafe { GetWindowTextLengthW(edit) }.max(0) as usize;
        send(edit, win::EM_SETSEL, len, len as isize);
        // SAFETY: as above.
        let _ = unsafe { SetFocus(Some(edit)) };
        input_changed(dialog);
    }
}

impl InputState {
    /// Whether the dialog still answers the screen that asked: still open, and that screen still on top of its pane in
    /// a visible window (C `input_current`, but for the project).
    fn current(&self) -> bool {
        let dialog = self.dialog.get();
        // SAFETY: visibility reads.
        let visible = |h: HWND| !h.is_invalid() && unsafe { IsWindowVisible(h) }.as_bool();
        if self.closed.get() || !visible(dialog) || !visible(self.source_window) {
            return false;
        }
        self.pane.as_ref().and_then(Pane::top).is_some_and(|top| top == self.source)
    }
    fn update(&self) {
        let dialog = self.dialog.get();
        let text = control_text(dialog, IDC_INPUT);
        enable(dialog, IDC_START, !(text.trim().is_empty() && self.action.input.required));
    }
    /// The picker as the library's owner sees it (`None` once the dialog closed).
    pub(crate) fn picker(&self) -> Option<PromptPicker> {
        self.prompts.borrow().clone()
    }
    /// C `input_close`: the library's requests are cancelled and the note is dropped.
    fn close(&self) {
        self.closed.set(true);
        if let Some(p) = self.prompts.borrow_mut().take() {
            p.free();
        }
        let note = self.voice.borrow_mut().take();
        drop(note);
    }
}

#[cfg(test)]
thread_local! {
    /// The errand input dialog running on this thread, for tests that drive it from inside its modal loop.
    static OPEN_INPUT: RefCell<std::rc::Weak<InputState>> = const { RefCell::new(std::rc::Weak::new()) };
}

/// The errand input dialog open on this thread (tests).
#[cfg(test)]
pub(crate) fn input_state() -> Option<Rc<InputState>> {
    OPEN_INPUT.with(|o| o.borrow().upgrade())
}

unsafe extern "system" fn input_proc(dialog: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> isize {
    if msg == WM_INITDIALOG {
        attach_state(dialog, lp);
    }
    // SAFETY: this proc runs only the dialog `dialog_action_input` starts with an `Rc<InputState>`.
    let Some(s) = (unsafe { dialog_state::<Rc<InputState>>(dialog) }) else { return 0 };
    if msg == WM_CTLCOLORSTATIC {
        // SAFETY: lParam is the static control being painted.
        let id = unsafe { GetDlgCtrlID(HWND(lp.0 as _)) };
        let t = theme();
        return dialog_static_color(dialog, wp, lp, if id == IDC_HINT { t.text } else { t.secondary });
    }
    if let Some(answer) = common_message(dialog, msg, wp, lp, &[IDC_INPUT], IDC_START, theme().secondary) {
        return answer;
    }
    match msg {
        WM_INITDIALOG => {
            s.dialog.set(dialog);
            dialog_theme(dialog);
            dialog_prepare_edit(dialog, IDC_INPUT);
            send(dialog, win::DM_SETDEFID, IDC_START as usize, 0);
            set_window_title(dialog, &s.action.label);
            let input = &s.action.input;
            let hint = input.placeholder.as_deref().filter(|p| !p.is_empty()).or(input.label.as_deref());
            set_control_text(dialog, IDC_HINT, hint.unwrap_or(""));
            let note = format!("{}. This runs a paid agent on pull request #{} and may write to GitHub.", s.action.hint, s.number);
            set_control_text(dialog, IDC_NOTE, &note);
            if crate::store::can_transcribe() {
                let me = Rc::downgrade(s);
                let note = VoiceNote::new(move || {
                    if let Some(me) = me.upgrade() {
                        me.voice_changed();
                    }
                });
                *s.voice.borrow_mut() = Some(note);
            } else {
                // SAFETY: hides a child control of the dialog.
                let _ = unsafe { ShowWindow(item(dialog, IDC_MIC), SW_HIDE) };
            }
            let me = Rc::downgrade(s);
            let reach: Reach = Rc::new(move |f: &mut dyn FnMut(&mut dyn PromptOwner)| {
                let Some(me) = me.upgrade() else { return false };
                f(&mut InputOwner(&me));
                true
            });
            let repo = s.repo.borrow().clone();
            let picker = PromptPicker::dialog_new(dialog, reach, Some(&repo), "feedback");
            picker.visible(true);
            *s.prompts.borrow_mut() = Some(picker);
            let library = s.action.id == "custom-feedback"
                && crate::store::supports("prompts")
                && crate::store::with_store(|st| {
                    saved_prompt_scope_allowed(Some(st.device.permission.as_str()).filter(|p| !p.is_empty()), &st.device.repos, Some(&repo))
                });
            // SAFETY: shows or hides a child control of the dialog.
            let _ = unsafe { ShowWindow(item(dialog, IDC_PROMPT_LIBRARY), if library { SW_SHOW } else { SW_HIDE }) };
            s.update();
            focus(dialog, IDC_INPUT);
            0
        }
        WM_TIMER => {
            if wp.0 == VOICE_TIMER {
                s.voice_tick();
            }
            1
        }
        WM_SHOWWINDOW => {
            if let Some(p) = s.picker() {
                p.visible(wp.0 != 0);
            }
            0
        }
        WM_DESTROY => {
            s.close();
            1
        }
        WM_COMMAND => match loword(wp) {
            IDC_INPUT => {
                if hiword(wp) == win::EN_CHANGE {
                    s.update();
                } else {
                    frame_focus(dialog, wp);
                }
                1
            }
            IDC_MIC => {
                s.voice_toggle();
                1
            }
            IDC_PROMPT_LIBRARY => {
                let mut r = RECT::default();
                // SAFETY: the button's own rectangle, in screen coordinates.
                let _ = unsafe { GetWindowRect(item(dialog, IDC_PROMPT_LIBRARY), &mut r) };
                if let Some(p) = s.picker() {
                    p.open(&mut InputOwner(s), POINT { x: r.left, y: r.bottom });
                }
                1
            }
            IDC_START => {
                if !s.picker().is_some_and(|p| p.owner_current(&InputOwner(s))) {
                    end(dialog, IDCANCEL);
                    return 1;
                }
                let text = control_text(dialog, IDC_INPUT);
                let trimmed = text.trim();
                if trimmed.is_empty() && s.action.input.required {
                    return 1;
                }
                *s.input.borrow_mut() = Some(trimmed.to_string());
                end(dialog, IDOK);
                1
            }
            IDCANCEL => {
                end(dialog, IDCANCEL);
                1
            }
            _ => 0,
        },
        _ => 0,
    }
}

/// What an errand needs to be told before it runs on pull request `number`: the text (possibly empty when optional)
/// when started, `None` when cancelled or when `source` stopped being the screen on show.
pub fn dialog_action_input(owner: HWND, source: &ScreenRef, repo: &str, action: &BoardAction, number: i32) -> Option<String> {
    let pane = source.pane();
    let source_window = pane.as_ref().map(Pane::hwnd).unwrap_or_default();
    let state = Rc::new(InputState {
        action: action.clone(),
        number,
        repo: RefCell::new(repo.to_string()),
        source: source.clone(),
        pane,
        source_window,
        dialog: Cell::new(HWND::default()),
        closed: Cell::new(false),
        input: RefCell::new(None),
        prompts: RefCell::new(None),
        voice: RefCell::new(None),
    });
    #[cfg(test)]
    OPEN_INPUT.with(|o| *o.borrow_mut() = Rc::downgrade(&state));
    let (result, state) = modal_box(IDD_ACTION_INPUT, owner, Some(input_proc), Box::new(state));
    state.close();
    if result != IDOK as isize {
        return None;
    }
    Some(state.input.borrow_mut().take().unwrap_or_default())
}

// MARK: - Edit an issue or pull request

struct EditItemState {
    caption: String,
    labels: Option<(&'static str, &'static str, &'static str)>,
    title: RefCell<String>,
    body: RefCell<String>,
}

fn edit_item_update(dialog: HWND) {
    let text = control_text(dialog, IDC_EDIT_TITLE);
    enable(dialog, IDOK, !text.trim().is_empty());
}

unsafe extern "system" fn edit_item_proc(dialog: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> isize {
    if msg == WM_INITDIALOG {
        attach_state(dialog, lp);
    }
    // SAFETY: this proc runs only the dialog `dialog_edit_item` starts with an `EditItemState`.
    let Some(s) = (unsafe { dialog_state::<EditItemState>(dialog) }) else { return 0 };
    if let Some(answer) = common_message(dialog, msg, wp, lp, &[IDC_EDIT_TITLE, IDC_EDIT_BODY], IDOK, theme().secondary) {
        return answer;
    }
    match msg {
        WM_INITDIALOG => {
            dialog_theme(dialog);
            dialog_prepare_edit(dialog, IDC_EDIT_TITLE);
            dialog_prepare_edit(dialog, IDC_EDIT_BODY);
            send(dialog, win::DM_SETDEFID, IDOK as usize, 0);
            // GitHub takes a body of up to 65,536 characters.
            send(item(dialog, IDC_EDIT_BODY), win::EM_SETLIMITTEXT, 65536, 0);
            set_window_title(dialog, &s.caption);
            if let Some((title, body, ok)) = s.labels {
                set_control_text(dialog, IDC_EDIT_TITLE_LABEL, title);
                set_control_text(dialog, IDC_EDIT_BODY_LABEL, body);
                set_control_text(dialog, IDOK, ok);
            }
            let title = s.title.borrow().clone();
            set_control_text(dialog, IDC_EDIT_TITLE, &title);
            // GitHub keeps a body as it was typed, often with CRLF; the box adds its own CR to each line.
            let body = s.body.borrow().replace("\r\n", "\n");
            set_control_text(dialog, IDC_EDIT_BODY, &body);
            edit_item_update(dialog);
            focus(dialog, IDC_EDIT_TITLE);
            send(item(dialog, IDC_EDIT_TITLE), win::EM_SETSEL, 0, -1);
            0
        }
        WM_COMMAND => match loword(wp) {
            IDC_EDIT_TITLE | IDC_EDIT_BODY => {
                if hiword(wp) == win::EN_CHANGE && loword(wp) == IDC_EDIT_TITLE {
                    edit_item_update(dialog);
                } else {
                    frame_focus(dialog, wp);
                }
                1
            }
            IDOK => {
                let title = control_text(dialog, IDC_EDIT_TITLE);
                let body = control_text(dialog, IDC_EDIT_BODY);
                let trimmed = title.trim();
                if trimmed.is_empty() {
                    return 1;
                }
                *s.title.borrow_mut() = trimmed.to_string();
                *s.body.borrow_mut() = body;
                end(dialog, IDOK);
                1
            }
            IDCANCEL => {
                end(dialog, IDCANCEL);
                1
            }
            _ => 0,
        },
        _ => 0,
    }
}

/// An issue's or pull request's title and description, edited from `title` and `body`: both on Save (the title
/// trimmed), which a blank title keeps disabled; `None` when cancelled.
pub fn dialog_edit_item(owner: HWND, caption: &str, title: &str, body: &str) -> Option<(String, String)> {
    edit_item(owner, caption, title, body, None)
}

/// The alarm's time and the instruction the session will receive when it wakes.
pub fn dialog_alarm(owner: HWND, daily: bool) -> Option<(String, String)> {
    let (caption, time) = if daily {
        ("Schedule a daily alarm", "Time and IANA timezone (e.g. 09:30 America/Caracas)")
    } else {
        ("Schedule a one-time alarm", "ISO timestamp with UTC offset (e.g. 2027-03-15T09:30:00-04:00)")
    };
    edit_item(owner, caption, "", "", Some((time, "Instruction to run", "Schedule")))
}

fn edit_item(owner: HWND, caption: &str, title: &str, body: &str, labels: Option<(&'static str, &'static str, &'static str)>) -> Option<(String, String)> {
    let state = EditItemState { caption: caption.to_string(), labels, title: RefCell::new(title.to_string()), body: RefCell::new(body.to_string()) };
    let (result, state) = modal_box(IDD_EDIT_ITEM, owner, Some(edit_item_proc), Box::new(state));
    (result == IDOK as isize).then(|| (state.title.into_inner(), state.body.into_inner()))
}

// MARK: - Project memory

struct MemoryDialog {
    caption: &'static str,
    merge_note: Option<String>,
    content: RefCell<MemoryContent>,
}

fn memory_input(dialog: HWND, merging: bool) -> Option<MemoryContent> {
    let body = control_text(dialog, IDC_MEMORY_BODY);
    if body.trim().is_empty() || body.trim_end().encode_utf16().count() > BODY_LIMIT {
        return None;
    }
    if merging {
        return Some(MemoryContent { name: String::new(), kind: String::new(), description: String::new(), body });
    }
    let name = control_text(dialog, IDC_MEMORY_NAME);
    if name.trim().is_empty() {
        return None;
    }
    let selected = send(item(dialog, IDC_MEMORY_TYPE), win::CB_GETCURSEL, 0, 0);
    let kind = MEMORY_TYPES.get(selected as usize)?.to_string();
    Some(MemoryContent { name, kind, description: control_text(dialog, IDC_MEMORY_DESCRIPTION), body })
}

unsafe extern "system" fn memory_proc(dialog: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> isize {
    if msg == WM_INITDIALOG {
        attach_state(dialog, lp);
    }
    // SAFETY: only the memory dialogs call this proc, with a MemoryDialog state.
    let Some(s) = (unsafe { dialog_state::<MemoryDialog>(dialog) }) else { return 0 };
    let merging = s.merge_note.is_some();
    let frames: &[i32] = if merging {
        &[IDC_NOTE, IDC_MEMORY_BODY]
    } else {
        &[IDC_MEMORY_NAME, IDC_MEMORY_DESCRIPTION, IDC_MEMORY_BODY]
    };
    if let Some(answer) = common_message(dialog, msg, wp, lp, frames, IDOK, theme().secondary) {
        return answer;
    }
    match msg {
        WM_INITDIALOG => {
            dialog_theme(dialog);
            set_window_title(dialog, s.caption);
            for &id in frames {
                dialog_prepare_edit(dialog, id);
            }
            let content = s.content.borrow().clone();
            if let Some(note) = &s.merge_note {
                set_control_text(dialog, IDC_NOTE, note);
            } else {
                send(item(dialog, IDC_MEMORY_NAME), win::EM_SETLIMITTEXT, NAME_LIMIT, 0);
                send(item(dialog, IDC_MEMORY_DESCRIPTION), win::EM_SETLIMITTEXT, DESCRIPTION_LIMIT, 0);
                set_control_text(dialog, IDC_MEMORY_NAME, &content.name);
                set_control_text(dialog, IDC_MEMORY_DESCRIPTION, &content.description);
                let combo = item(dialog, IDC_MEMORY_TYPE);
                for kind in MEMORY_TYPES {
                    let wide = utf8_to_wide(kind);
                    send(combo, win::CB_ADDSTRING, 0, wide.as_ptr() as isize);
                }
                let selected = MEMORY_TYPES.iter().position(|&kind| kind == content.kind).unwrap_or(2);
                send(combo, win::CB_SETCURSEL, selected, 0);
            }
            set_control_text(dialog, IDC_MEMORY_BODY, &content.body.replace("\r\n", "\n"));
            enable(dialog, IDOK, memory_input(dialog, merging).is_some());
            send(dialog, win::DM_SETDEFID, IDOK as usize, 0);
            focus(dialog, if merging { IDC_MEMORY_BODY } else { IDC_MEMORY_NAME });
            0
        }
        WM_COMMAND => match loword(wp) {
            IDC_MEMORY_NAME | IDC_MEMORY_TYPE | IDC_MEMORY_DESCRIPTION | IDC_MEMORY_BODY => {
                if matches!(hiword(wp), win::EN_CHANGE | win::CBN_SELCHANGE) {
                    enable(dialog, IDOK, memory_input(dialog, merging).is_some());
                } else {
                    frame_focus(dialog, wp);
                }
                1
            }
            IDOK => {
                if let Some(content) = memory_input(dialog, merging) {
                    *s.content.borrow_mut() = content;
                    end(dialog, IDOK);
                }
                1
            }
            IDCANCEL => {
                end(dialog, IDCANCEL);
                1
            }
            _ => 0,
        },
        _ => 0,
    }
}

pub fn dialog_edit_memory(owner: HWND, original: Option<&MemoryContent>) -> Option<MemoryContent> {
    let state = MemoryDialog {
        caption: if original.is_some() { "Edit memory" } else { "New memory" },
        merge_note: None,
        content: RefCell::new(original.cloned().unwrap_or_else(|| MemoryContent {
            name: String::new(), kind: "project".into(), description: String::new(), body: String::new(),
        })),
    };
    let (result, state) = modal_box(IDD_EDIT_MEMORY, owner, Some(memory_proc), Box::new(state));
    (result == IDOK as isize).then(|| state.content.into_inner())
}

pub fn dialog_merge_memories(owner: HWND, target: &MemoryContent, source: &MemoryContent) -> Option<String> {
    let state = MemoryDialog {
        caption: "Merge memories",
        merge_note: Some(format!("Keep {} and archive {}. Review the merged body before confirming.", target.name, source.name)),
        content: RefCell::new(MemoryContent { body: format!("{}\n\n{}", target.body, source.body), ..target.clone() }),
    };
    let (result, state) = modal_box(IDD_MERGE_MEMORIES, owner, Some(memory_proc), Box::new(state));
    (result == IDOK as isize).then(|| state.content.into_inner().body)
}

// MARK: - Usage calendar days

struct UsageRangeState {
    value: RefCell<UsageRange>,
}

fn usage_range_read(dialog: HWND) -> Option<UsageRange> {
    usage_range_make(&control_text(dialog, IDC_USAGE_FROM), &control_text(dialog, IDC_USAGE_TO))
}

fn usage_range_update(dialog: HWND) {
    let valid = usage_range_read(dialog).is_some();
    enable(dialog, IDOK, valid);
    set_control_text(dialog, IDC_HINT, if valid { "" } else { "Enter valid days spanning at most 366 inclusive days." });
}

unsafe extern "system" fn usage_range_proc(dialog: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> isize {
    if msg == WM_INITDIALOG {
        attach_state(dialog, lp);
    }
    // SAFETY: this proc runs only the dialog `dialog_usage_range` starts with a `UsageRangeState`.
    let Some(s) = (unsafe { dialog_state::<UsageRangeState>(dialog) }) else { return 0 };
    if let Some(answer) = common_message(dialog, msg, wp, lp, &[IDC_USAGE_FROM, IDC_USAGE_TO], IDOK, theme().secondary) {
        return answer;
    }
    match msg {
        WM_INITDIALOG => {
            dialog_theme(dialog);
            dialog_prepare_edit(dialog, IDC_USAGE_FROM);
            dialog_prepare_edit(dialog, IDC_USAGE_TO);
            send(dialog, win::DM_SETDEFID, IDOK as usize, 0);
            let value = s.value.borrow().clone();
            set_control_text(dialog, IDC_USAGE_FROM, &value.from);
            set_control_text(dialog, IDC_USAGE_TO, &value.to);
            usage_range_update(dialog);
            focus(dialog, IDC_USAGE_FROM);
            send(item(dialog, IDC_USAGE_FROM), win::EM_SETSEL, 0, -1);
            0
        }
        WM_COMMAND => match loword(wp) {
            IDC_USAGE_FROM | IDC_USAGE_TO => {
                if hiword(wp) == win::EN_CHANGE {
                    usage_range_update(dialog);
                } else {
                    frame_focus(dialog, wp);
                }
                1
            }
            IDOK => {
                if let Some(range) = usage_range_read(dialog) {
                    *s.value.borrow_mut() = range;
                    end(dialog, IDOK);
                }
                1
            }
            IDCANCEL => {
                end(dialog, IDCANCEL);
                1
            }
            _ => 0,
        },
        _ => 0,
    }
}

/// Two inclusive YYYY-MM-DD days, starting from `range`: the new range on Apply, `None` on Cancel.
pub fn dialog_usage_range(owner: HWND, range: &UsageRange) -> Option<UsageRange> {
    let state = UsageRangeState { value: RefCell::new(range.clone()) };
    let (result, state) = modal_box(IDD_USAGE_RANGE, owner, Some(usage_range_proc), Box::new(state));
    (result == IDOK as isize).then(|| state.value.into_inner())
}

// MARK: - Plain-text messages

struct MessageDraftState {
    title: Option<String>,
    context: String,
    text: RefCell<String>,
}

fn mail_draft_update(dialog: HWND, slack: bool) {
    let text = control_text(dialog, IDC_INPUT);
    if slack {
        set_control_text(dialog, IDC_RECORDING, if text.trim().is_empty() { "Enter a message." } else { "" });
        return;
    }
    let ok = mail_reply_body(Some(&text)).is_some();
    set_control_text(
        dialog,
        IDC_RECORDING,
        if ok { "Plain text, ready to send from the reader." } else { "Use nonempty text, at most 100000 UTF-16 characters." },
    );
}

unsafe extern "system" fn message_draft_proc(dialog: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> isize {
    if msg == WM_INITDIALOG {
        attach_state(dialog, lp);
    }
    // SAFETY: the mail and Slack composers start this proc with a `MessageDraftState`.
    let Some(s) = (unsafe { dialog_state::<MessageDraftState>(dialog) }) else { return 0 };
    if msg == WM_CTLCOLORSTATIC {
        return dialog_ctl_color(dialog, msg, wp, lp).0;
    }
    if let Some(answer) = common_message(dialog, msg, wp, lp, &[IDC_INPUT], IDC_START, theme().secondary) {
        return answer;
    }
    let slack = s.title.is_some();
    match msg {
        WM_INITDIALOG => {
            dialog_theme(dialog);
            dialog_prepare_edit(dialog, IDC_INPUT);
            set_window_title(dialog, s.title.as_deref().unwrap_or("Mail reply draft"));
            set_control_text(dialog, IDC_HINT, if slack { "Message" } else { "Plain-text reply; review recipient and thread before sending." });
            set_control_text(dialog, IDC_NOTE, &s.context);
            set_control_text(dialog, IDC_START, if slack { "Send" } else { "Save draft" });
            send(item(dialog, IDC_INPUT), win::EM_SETLIMITTEXT, if slack { 8000 } else { 200000 }, 0);
            let text = s.text.borrow().clone();
            set_control_text(dialog, IDC_INPUT, &text);
            mail_draft_update(dialog, slack);
            send(dialog, win::DM_SETDEFID, IDC_START as usize, 0);
            focus(dialog, IDC_INPUT);
            0
        }
        WM_COMMAND => match loword(wp) {
            IDC_INPUT => {
                if hiword(wp) == win::EN_CHANGE {
                    mail_draft_update(dialog, slack);
                } else {
                    frame_focus(dialog, wp);
                }
                1
            }
            IDC_START => {
                let text = control_text(dialog, IDC_INPUT);
                if slack && (text.trim().is_empty() || text.encode_utf16().count() > 8000) {
                    return 1;
                }
                *s.text.borrow_mut() = text;
                end(dialog, IDOK);
                1
            }
            IDCANCEL => {
                end(dialog, IDCANCEL);
                1
            }
            _ => 0,
        },
        _ => 0,
    }
}

/// A multiline plain-text reply draft, starting from `text` under `context`: the new draft on Save, `None` on Cancel
/// (which keeps the previous one). Never sends.
pub fn dialog_mail_reply(owner: HWND, context: &str, text: &str) -> Option<String> {
    let state = MessageDraftState { title: None, context: context.to_string(), text: RefCell::new(text.to_string()) };
    let (result, state) = modal_box(IDD_MAIL_REPLY, owner, Some(message_draft_proc), Box::new(state));
    (result == IDOK as isize).then(|| state.text.into_inner())
}

/// A multiline Slack composer. Returns the message when Send is pressed.
pub fn dialog_slack_message(owner: HWND, title: &str, context: &str) -> Option<String> {
    let state = MessageDraftState { title: Some(title.to_string()), context: context.to_string(), text: RefCell::default() };
    let (result, state) = modal_box(IDD_MAIL_REPLY, owner, Some(message_draft_proc), Box::new(state));
    (result == IDOK as isize).then(|| state.text.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resource_ids_match_resource_h() {
        assert_eq!((IDD_RENAME, IDC_TITLE, IDC_TITLE_LABEL), (300, 301, 302));
        assert_eq!((IDD_ACTION_INPUT, IDC_INPUT, IDC_HINT, IDC_PROMPT_LIBRARY), (500, 501, 502, 503));
        assert_eq!((IDD_EDIT_ITEM, IDD_USAGE_RANGE, IDD_MAIL_REPLY, IDD_ACTION_RUNTIME), (700, 800, 900, 1000));
        assert_eq!(DWLP_USER.0 as usize, 2 * size_of::<isize>());
    }

    #[test]
    fn a_missing_template_answers_cancel_and_returns_the_state() {
        // No owner: the app's modal bookkeeping is not reached. Id 1 is no dialog template.
        let (result, state) = modal_box(1, HWND::default(), Some(rename_proc), Box::new(7u32));
        assert_eq!(result, -1);
        assert_eq!(*state, 7);
    }
}
