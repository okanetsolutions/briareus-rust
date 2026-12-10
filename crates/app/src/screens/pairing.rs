//! Port of app/screen_pairing.c: the server address and the one-time token; Connect has the store pair, which puts
//! the token in Credential Manager.
//
// CONTRACT (app-foundation skeleton): `new` is fixed; the rest is the port's.

use super::{Cx, Screen, ScreenKind, ScreenRef, WeakScreen};
use crate::doc::{ButtonStyle, Doc, Paint};
use crate::store;
use crate::theme::{DT_LEFT, DT_SINGLELINE, DT_WORDBREAK, FontId, blend, font, px, theme, theme_apply_control};
use briareus_core::strutil::{utf8_to_wide, wide_to_utf8};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{SetFocus, VK_RETURN};
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, GetDlgItem, GetParent, GetWindowTextLengthW, GetWindowTextW, HMENU, MoveWindow, SW_HIDE,
    SW_SHOW, SendMessageW, SetWindowTextW, ShowWindow, WINDOW_EX_STYLE, WINDOW_STYLE, WM_CHAR, WM_KEYDOWN, WM_NCDESTROY,
    WM_SETFONT, WS_CHILD,
};
use windows::core::{PCWSTR, w};

pub const KIND: ScreenKind = ScreenKind::Pairing;

const ACT_CONNECT: i32 = 1000;
const ID_SERVER: i32 = 101;
const ID_TOKEN: i32 = 102;

const ES_PASSWORD: u32 = 0x0020;
const ES_AUTOHSCROLL: u32 = 0x0080;
const EN_CHANGE: i32 = 0x0300;
const EM_SETCUEBANNER: u32 = 0x1501;

/// The pairing form (C `PairingScreen`): two native Edits over the boxes the layout draws.
#[derive(Default)]
pub struct PairingScreen {
    server: Option<HWND>,
    token: Option<HWND>,
    /// Content coordinates from the last layout.
    server_rc: RECT,
    token_rc: RECT,
    placed: bool,
}

/// C `pairing_screen_new`.
pub fn new() -> ScreenRef {
    ScreenRef::new(Some("pairing"), PairingScreen::default())
}

fn edit_text(edit: Option<HWND>) -> String {
    let Some(edit) = edit else { return String::new() };
    // SAFETY: the buffer is as long as the text plus its terminator.
    unsafe {
        let n = GetWindowTextLengthW(edit).max(0) as usize;
        let mut buf = vec![0u16; n + 1];
        let got = GetWindowTextW(edit, &mut buf).max(0) as usize;
        wide_to_utf8(&buf[..got.min(n)])
    }
}

/// Enter in the server field moves on to the token; in the token field it connects. The subclass's reference data is
/// a leaked `Box<WeakScreen>`, taken back when the field is destroyed.
unsafe extern "system" fn edit_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM, id: usize, data: usize) -> LRESULT {
    // SAFETY: `data` is the `Box<WeakScreen>` `ensure_controls` gave this subclass; it lives until WM_NCDESTROY.
    unsafe {
        if msg == WM_KEYDOWN && wp.0 == VK_RETURN.0 as usize {
            if id as i32 == ID_SERVER {
                let token = GetDlgItem(GetParent(hwnd).ok(), ID_TOKEN).unwrap_or_default();
                let _ = SetFocus(Some(token));
            } else if let Some(screen) = (*(data as *const WeakScreen)).upgrade() {
                screen.call(|s, cx| {
                    if let Some(p) = s.as_any_mut().downcast_mut::<PairingScreen>() {
                        p.connect(cx);
                    }
                });
            }
            return LRESULT(0);
        }
        if msg == WM_CHAR && wp.0 == VK_RETURN.0 as usize {
            return LRESULT(0);
        }
        if msg == WM_NCDESTROY {
            let _ = RemoveWindowSubclass(hwnd, Some(edit_proc), id);
            drop(Box::from_raw(data as *mut WeakScreen));
        }
        DefSubclassProc(hwnd, msg, wp, lp)
    }
}

impl PairingScreen {
    fn can_connect(&self) -> bool {
        if store::with_store(|s| s.connecting) {
            return false;
        }
        // The store checks the address and the token's shape and says what is wrong with them.
        !edit_text(self.server).is_empty() && !edit_text(self.token).is_empty()
    }

    fn connect(&mut self, cx: &Cx) {
        if !self.can_connect() {
            return;
        }
        store::connect(&edit_text(self.server), &edit_text(self.token));
        cx.relayout();
    }

    /// The fields are created once the pane is known: a classic Edit control notifies the parent it was created
    /// with, so they cannot be made first and re-parented later.
    fn ensure_controls(&mut self, cx: &Cx) {
        if self.server.is_some() {
            return;
        }
        let Some(owner) = cx.hwnd() else { return };
        let make = |id: i32, style: u32, cue: PCWSTR| -> Option<HWND> {
            // SAFETY: a child Edit of the pane, destroyed in `destroy`; its subclass frees its data on WM_NCDESTROY.
            unsafe {
                let module = GetModuleHandleW(None).ok().map(Into::into);
                let style = WS_CHILD | WINDOW_STYLE(ES_AUTOHSCROLL | style);
                let edit = CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    w!("EDIT"),
                    w!(""),
                    style,
                    0,
                    0,
                    10,
                    10,
                    Some(owner),
                    Some(HMENU(id as isize as _)),
                    module,
                    None,
                )
                .ok()?;
                SendMessageW(edit, WM_SETFONT, Some(WPARAM(font(FontId::Body).0 as usize)), Some(LPARAM(1)));
                SendMessageW(edit, EM_SETCUEBANNER, Some(WPARAM(1)), Some(LPARAM(cue.as_ptr() as isize)));
                let data = Box::into_raw(Box::new(cx.screen().downgrade())) as usize;
                if !SetWindowSubclass(edit, Some(edit_proc), id as usize, data).as_bool() {
                    drop(Box::from_raw(data as *mut WeakScreen));
                }
                theme_apply_control(edit);
                Some(edit)
            }
        };
        self.server = make(ID_SERVER, 0, w!("https://briareus.example.com"));
        self.token = make(ID_TOKEN, ES_PASSWORD, w!("Token"));
        if let Some(server) = self.server {
            let text = utf8_to_wide(&store::with_store(|s| s.server.clone()).unwrap_or_default());
            // SAFETY: `text` is NUL-terminated and outlives the call.
            let _ = unsafe { SetWindowTextW(server, PCWSTR(text.as_ptr())) };
        }
    }

    fn show_controls(&self, shown: bool) {
        for edit in [self.server, self.token].into_iter().flatten() {
            // SAFETY: shows or hides our own child Edit.
            let _ = unsafe { ShowWindow(edit, if shown { SW_SHOW } else { SW_HIDE }) };
        }
    }
}

impl Screen for PairingScreen {
    fn destroy(&mut self, _cx: &Cx) {
        for edit in [self.server.take(), self.token.take()].into_iter().flatten() {
            // SAFETY: our own child Edit.
            let _ = unsafe { DestroyWindow(edit) };
        }
    }

    fn layout(&mut self, _cx: &Cx, doc: &mut Doc) {
        let t = theme();
        let width = doc.width;
        let col = width.min(px(520));
        let x = (width - col) / 2;
        doc.space(px(48));
        let logo = RECT { left: x, top: doc.y, right: x + px(52), bottom: doc.y + px(52) };
        doc.add(
            &logo,
            Paint::Custom(Box::new(|_doc, _item, cv, rc| {
                let t = theme();
                let fill = blend(t.accent, t.background, 0.14);
                cv.fill_round_rect(rc, px(14), fill, fill);
                cv.draw_glyph('\u{E81E}', rc, FontId::IconHuge, t.accent);
            })),
        );
        doc.y += px(52) + px(14);
        doc.text(x, col, "Connect to Briareus", FontId::LargeTitle, t.text, DT_LEFT | DT_SINGLELINE);
        doc.space(px(24));
        let bx = doc.box_begin(x, col, 0, t.elevated, t.border, px(18));
        if let Some(it) = doc.item_mut(bx) {
            it.hover_fill = false;
        }
        let row_h = px(48);
        let field_glyph = |glyph: char| {
            Paint::Custom(Box::new(move |_doc, _item, cv, rc| cv.draw_glyph(glyph, rc, FontId::Icon, theme().secondary)))
        };
        let row = |y: i32, left: i32, right: i32| RECT { left, top: y + (row_h - px(20)) / 2, right, bottom: y + (row_h + px(20)) / 2 };
        doc.add(&row(doc.y, x + px(14), x + px(14) + px(20)), field_glyph('\u{E774}'));
        self.server_rc = row(doc.y, x + px(44), x + col - px(14));
        doc.y += row_h;
        doc.rule(x + px(44), col - px(44));
        doc.add(&row(doc.y, x + px(14), x + px(14) + px(20)), field_glyph('\u{E8D7}'));
        self.token_rc = row(doc.y, x + px(44), x + col - px(14));
        doc.y += row_h;
        doc.box_end(bx, 0);
        doc.space(px(8));
        let help = "Ask an admin to issue a token on the server with npm run create-token -- --label Desktop --permission manage --repo owner/name (use read for read-only access).";
        doc.text(x + px(4), col - px(8), help, FontId::Footnote, t.secondary, DT_LEFT | DT_WORDBREAK);
        doc.space(px(24));
        let enabled = self.can_connect();
        let (connecting, error) = store::with_store(|s| (s.connecting, s.connection_error.clone()));
        let label = if connecting { "Connecting\u{2026}" } else { "Connect" };
        doc.button(x, col, label, ButtonStyle::Prominent, ACT_CONNECT, 0, enabled);
        if let Some(error) = error {
            doc.space(px(16));
            doc.notice_box(x, col, &error);
        }
        doc.space(px(40));
    }

    fn place(&mut self, _cx: &Cx, content: &RECT, scroll_y: i32) {
        let m = px(16);
        for (edit, rc) in [(self.server, self.server_rc), (self.token, self.token_rc)] {
            if let Some(edit) = edit {
                // SAFETY: moves our own child Edit.
                let _ = unsafe {
                    MoveWindow(edit, content.left + m + rc.left, content.top + rc.top - scroll_y, rc.right - rc.left, rc.bottom - rc.top, true)
                };
            }
        }
        if !self.placed && self.server.is_some() {
            self.placed = true;
            let empty = store::with_store(|s| s.server.as_deref().is_none_or(str::is_empty));
            let first = if empty { self.server } else { self.token };
            // SAFETY: focuses our own child Edit.
            let _ = unsafe { SetFocus(first) };
        }
    }

    fn action(&mut self, cx: &Cx, action: i32, _arg: isize, _pt: POINT) {
        if action == ACT_CONNECT {
            self.connect(cx);
        }
    }

    fn command(&mut self, cx: &Cx, id: i32, code: i32, _control: HWND) {
        if (id == ID_SERVER || id == ID_TOKEN) && code == EN_CHANGE {
            cx.relayout();
        }
    }

    fn visible(&mut self, cx: &Cx, shown: bool) {
        if shown {
            self.ensure_controls(cx);
        }
        self.show_controls(shown);
    }
}
