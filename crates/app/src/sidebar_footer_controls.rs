//! Port of app/sidebar_footer_controls.c: the sidebar footer's native buttons (owner-drawn), their commands and keys.
//!
//! The footer paints itself (screens/projects/toolbar.rs) and lays these three buttons over its SSH servers, Sign out and
//! Settings rectangles, so they take the keyboard focus, Tab between each other and show tooltips. Each button's id is its
//! action, which `command` hands back for the screen to run.

use crate::canvas::Canvas;
use crate::screens::projects::{ACT_SETTINGS, ACT_SIGN_OUT, ACT_SSH};
use crate::sidebar_kit::RADIUS_CONTROL;
use crate::theme::{FontId, px, theme, theme_apply_control};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{InvalidateRect, PtInRect, ScreenToClient};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{DRAWITEMSTRUCT, TOOLTIPS_CLASSW, TTTOOLINFOW, TTF_IDISHWND, TTF_SUBCLASS};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, SetFocus, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_ESCAPE, VK_SHIFT, VK_TAB,
};
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, GetCursorPos, GetDlgItem, GetParent, HMENU, IDC_HAND, IsWindowVisible, LoadCursorW,
    MoveWindow, SW_HIDE, SW_SHOWNA, SendMessageW, SetCursor, ShowWindow, WINDOW_EX_STYLE, WINDOW_STYLE, WM_CHAR, WM_KEYDOWN,
    WM_KILLFOCUS, WM_MOUSEMOVE, WM_NCDESTROY, WM_SETCURSOR, WM_SETFOCUS, WM_USER, WS_CHILD, WS_EX_TOPMOST, WS_POPUP,
    WS_TABSTOP,
};
use windows::core::{PCWSTR, PWSTR, w};

/// The buttons' actions (their control ids), names and tips, left to right: ⚙ Settings last, in the corner.
pub const FOOTER_ACTIONS: [i32; 3] = [ACT_SSH, ACT_SIGN_OUT, ACT_SETTINGS];
const NAMES: [PCWSTR; 3] = [w!("SSH servers"), w!("Sign out"), w!("Settings")];
const TIPS: [&str; 3] = ["SSH servers (Ctrl+Shift+H)", "Sign out", "Settings"];
/// SignOut in both Segoe Fluent Icons and Segoe MDL2 Assets.
pub const FOOT_SIGN_OUT_GLYPH: char = '\u{F3B1}';
/// Settings (the outline gear) in both icon fonts.
pub const FOOT_SETTINGS_GLYPH: char = '\u{E713}';
const GLYPHS: [char; 3] = ['\u{E756}', FOOT_SIGN_OUT_GLYPH, FOOT_SETTINGS_GLYPH];

const WM_MOUSELEAVE: u32 = 0x02A3;
const BS_OWNERDRAW: u32 = 0x000B;
const BN_CLICKED: i32 = 0;
const ODT_BUTTON: u32 = 4;
const ODS_SELECTED: u32 = 0x0001;
const ODS_FOCUS: u32 = 0x0010;
const TTS_ALWAYSTIP: u32 = 0x01;
const TTS_NOPREFIX: u32 = 0x02;
const TTM_ADDTOOLW: u32 = WM_USER + 50;

/// Where the foot's parts were painted, in pane client coordinates, and its native buttons (C `FooterRects`). The
/// player's rectangles stay empty while no media session is open.
#[derive(Clone, Debug, Default)]
pub struct FooterRects {
    pub select_rc: RECT,
    pub version_rc: RECT,
    pub ssh_rc: RECT,
    pub settings_rc: RECT,
    pub signout_rc: RECT,
    pub previous_rc: RECT,
    pub toggle_rc: RECT,
    pub next_rc: RECT,
    /// The whole player, for the wheel; the slider's track takes clicks around it.
    pub player_rc: RECT,
    pub mute_rc: RECT,
    pub volume_rc: RECT,
    /// The SSH servers, Settings and Sign out buttons, once made.
    pub buttons: [HWND; 3],
    pub tip: HWND,
    pub track_left: i32,
    pub track_right: i32,
}

fn rect_empty(r: &RECT) -> bool {
    r.right <= r.left || r.bottom <= r.top
}

/// Tab and Shift+Tab move between the visible buttons and then back to the pane; Escape returns to it.
unsafe extern "system" fn button_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM, id: usize, _ref: usize) -> LRESULT {
    // SAFETY: plain calls on the button and its parent pane, inside the button's own message.
    unsafe {
        if msg == WM_SETCURSOR {
            if let Ok(hand) = LoadCursorW(None, IDC_HAND) {
                SetCursor(Some(hand));
            }
            return LRESULT(1);
        }
        let parent = GetParent(hwnd).unwrap_or_default();
        if msg == WM_KEYDOWN && wp.0 == VK_TAB.0 as usize {
            let step: isize = if GetKeyState(VK_SHIFT.0 as i32) < 0 { -1 } else { 1 };
            let mut next = id as isize + step;
            while (0..3).contains(&next) {
                let button = GetDlgItem(Some(parent), FOOTER_ACTIONS[next as usize]).unwrap_or_default();
                if !button.is_invalid() && IsWindowVisible(button).as_bool() {
                    let _ = SetFocus(Some(button));
                    return LRESULT(0);
                }
                next += step;
            }
            let _ = SetFocus(Some(parent));
            return LRESULT(0);
        }
        if msg == WM_CHAR && (wp.0 == VK_TAB.0 as usize || wp.0 == VK_ESCAPE.0 as usize) {
            return LRESULT(0);
        }
        if msg == WM_KEYDOWN && wp.0 == VK_ESCAPE.0 as usize {
            let _ = SetFocus(Some(parent));
            return LRESULT(0);
        }
        if msg == WM_MOUSEMOVE {
            let mut tracking = TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: hwnd,
                dwHoverTime: 0,
            };
            let _ = TrackMouseEvent(&mut tracking);
        }
        if matches!(msg, WM_SETFOCUS | WM_KILLFOCUS | WM_MOUSEMOVE | WM_MOUSELEAVE) {
            let _ = InvalidateRect(Some(hwnd), None, false);
        }
        if msg == WM_NCDESTROY {
            let _ = RemoveWindowSubclass(hwnd, Some(button_proc), id);
        }
        DefSubclassProc(hwnd, msg, wp, lp)
    }
}

impl FooterRects {
    /// Paints one of the buttons (C `screen_projects_footer_draw`): true when `item` is one of them on `pane_hwnd`.
    pub fn draw(&self, pane_hwnd: HWND, item: &DRAWITEMSTRUCT) -> bool {
        // SAFETY: reads the button's parent.
        if item.CtlType.0 != ODT_BUTTON || unsafe { GetParent(item.hwndItem) }.unwrap_or_default() != pane_hwnd {
            return false;
        }
        let Some(i) = FOOTER_ACTIONS.iter().position(|&a| a as u32 == item.CtlID) else { return false };
        let t = theme();
        let rc = item.rcItem;
        let mut pt = POINT::default();
        // SAFETY: cursor position reads.
        let hot = unsafe {
            let _ = GetCursorPos(&mut pt);
            let _ = ScreenToClient(item.hwndItem, &mut pt);
            PtInRect(&rc, pt).as_bool()
        };
        let state = item.itemState.0;
        let focused = state & ODS_FOCUS != 0;
        let pressed = state & ODS_SELECTED != 0;
        let Some(mut cv) = Canvas::begin_dc(item.hDC, &rc) else { return true };
        let local = RECT { left: 0, top: 0, right: rc.right - rc.left, bottom: rc.bottom - rc.top };
        cv.fill_rect(&local, t.sidebar);
        // A ghost: only the muted glyph at rest; the raise plate under the pointer, the pressed accent while held,
        // and an accent ring with the keyboard focus.
        if pressed || hot || focused {
            let fill = if pressed {
                t.accent_dim
            } else if hot {
                t.raise
            } else {
                t.sidebar
            };
            cv.fill_round_rect(&local, px(RADIUS_CONTROL), fill, if focused { t.accent } else { fill });
        }
        let font = if FOOTER_ACTIONS[i] == ACT_SETTINGS { FontId::IconLarge } else { FontId::Icon };
        cv.draw_glyph(GLYPHS[i], &local, font, if hot || focused || pressed { t.ink } else { t.muted });
        cv.end_dc();
        true
    }

    /// Makes the buttons on first use and lays them over the painted rectangles, hiding any whose rectangle is empty
    /// (C `screen_projects_footer_controls`).
    pub fn place(&mut self, parent: HWND) {
        let rects = [self.ssh_rc, self.signout_rc, self.settings_rc];
        // SAFETY: child windows of the pane, destroyed in `destroy`; the subclass removes itself on WM_NCDESTROY.
        unsafe {
            let module = GetModuleHandleW(None).ok().map(Into::into);
            for i in 0..3 {
                if self.buttons[i].is_invalid() {
                    let style = WS_CHILD | WS_TABSTOP | WINDOW_STYLE(BS_OWNERDRAW);
                    let id = HMENU(FOOTER_ACTIONS[i] as isize as _);
                    let created =
                        CreateWindowExW(WINDOW_EX_STYLE(0), w!("BUTTON"), NAMES[i], style, 0, 0, 0, 0, Some(parent), Some(id), module, None);
                    let Ok(button) = created else { continue };
                    self.buttons[i] = button;
                    let _ = SetWindowSubclass(button, Some(button_proc), i, 0);
                    theme_apply_control(button);
                }
                let r = rects[i];
                let _ = MoveWindow(self.buttons[i], r.left, r.top, r.right - r.left, r.bottom - r.top, true);
                let _ = ShowWindow(self.buttons[i], if rect_empty(&r) { SW_HIDE } else { SW_SHOWNA });
                let _ = InvalidateRect(Some(self.buttons[i]), None, false);
            }
            if self.tip.is_invalid() {
                let style = WS_POPUP | WINDOW_STYLE(TTS_ALWAYSTIP | TTS_NOPREFIX);
                let Ok(tip) = CreateWindowExW(WS_EX_TOPMOST, TOOLTIPS_CLASSW, None, style, 0, 0, 0, 0, Some(parent), None, module, None)
                else {
                    return;
                };
                self.tip = tip;
                for (i, text) in TIPS.iter().enumerate() {
                    let mut wide = briareus_core::strutil::utf8_to_wide(text);
                    let ti = TTTOOLINFOW {
                        // TTTOOLINFOW_V2_SIZE: without lpReserved, which only common controls 6 know.
                        cbSize: (size_of::<TTTOOLINFOW>() - size_of::<usize>()) as u32,
                        uFlags: TTF_IDISHWND | TTF_SUBCLASS,
                        hwnd: parent,
                        uId: self.buttons[i].0 as usize,
                        lpszText: PWSTR(wide.as_mut_ptr()),
                        ..Default::default()
                    };
                    // The tooltip copies the text.
                    SendMessageW(tip, TTM_ADDTOOLW, Some(WPARAM(0)), Some(LPARAM(&ti as *const TTTOOLINFOW as isize)));
                }
            }
        }
    }

    /// Hides the buttons while their screen is not on show.
    pub fn hide(&self) {
        for b in self.buttons.iter().filter(|b| !b.is_invalid()) {
            // SAFETY: hides a child window of ours.
            let _ = unsafe { ShowWindow(*b, SW_HIDE) };
        }
    }

    /// Destroys the buttons and the tooltip (C `screen_projects_footer_free`).
    pub fn destroy(&mut self) {
        // SAFETY: windows this footer made.
        unsafe {
            if !self.tip.is_invalid() {
                let _ = DestroyWindow(self.tip);
            }
            for b in self.buttons.iter().filter(|b| !b.is_invalid()) {
                let _ = DestroyWindow(*b);
            }
        }
        self.tip = HWND::default();
        self.buttons = [HWND::default(); 3];
    }

    /// The action of a click on one of the buttons (WM_COMMAND's `id`, `code` and `control`), for the screen to run
    /// (C `screen_projects_footer_command`).
    pub fn command(id: i32, code: i32, control: HWND) -> Option<i32> {
        if code != BN_CLICKED || control.is_invalid() {
            return None;
        }
        FOOTER_ACTIONS.iter().copied().find(|&a| a == id)
    }

    /// Tab (Shift+Tab from the right) moves the focus from the pane into the buttons; true when it did.
    pub fn key(&self, vk: u32, ctrl: bool, shift: bool) -> bool {
        if ctrl || vk != VK_TAB.0 as u32 {
            return false;
        }
        for n in 0..3 {
            let b = self.buttons[if shift { 2 - n } else { n }];
            // SAFETY: visibility reads and the focus of a child window of ours.
            if !b.is_invalid() && unsafe { IsWindowVisible(b) }.as_bool() {
                let _ = unsafe { SetFocus(Some(b)) };
                return true;
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_click_on_a_footer_button_is_an_action() {
        let control = HWND(1 as _);
        assert_eq!(FooterRects::command(ACT_SETTINGS, BN_CLICKED, control), Some(ACT_SETTINGS));
        assert_eq!(FooterRects::command(ACT_SETTINGS, 5, control), None);
        assert_eq!(FooterRects::command(ACT_SETTINGS, BN_CLICKED, HWND::default()), None);
        assert_eq!(FooterRects::command(4242, BN_CLICKED, control), None);
    }

    #[test]
    fn keys_without_buttons_are_not_taken() {
        let f = FooterRects::default();
        assert!(!f.key(VK_TAB.0 as u32, false, false));
        assert!(!f.key(VK_TAB.0 as u32, true, false));
        assert!(!f.key(0x41, false, false));
    }
}
