//! Port of app/screen_browser_viewport.c: the view, a child window of the pane that paints the latest frame and turns
//! this window's mouse and keyboard into the page's input; and the address field beside it.

use super::chrome::{address_proc, focus, select_all};
use super::feed::Frame;
use super::internal::*;
use crate::screens::{Cx, WeakScreen};
use crate::store;
use crate::theme::{FontId, font, theme, theme_apply_control};
use briareus_core::api::ApiErrorKind;
use briareus_core::browser::{browser_fit, browser_key_name};
use briareus_core::json::Json;
use briareus_core::strutil::wide_to_utf8;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Once;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateSolidBrush,
    DIB_RGB_COLORS, DT_CENTER, DT_SINGLELINE, DT_VCENTER, DeleteDC, DeleteObject, DrawTextW, EndPaint, FillRect, FrameRect,
    HALFTONE, HDC, InvalidateRect, PAINTSTRUCT, SRCCOPY, ScreenToClient, SelectObject, SetBkMode, SetBrushOrgEx,
    SetStretchBltMode, SetTextColor, StretchDIBits, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetFocus, GetKeyState, ReleaseCapture, SetCapture, VK_CONTROL, VK_F5, VK_MENU, VK_SHIFT};
use windows::Win32::UI::Shell::SetWindowSubclass;
use windows::Win32::UI::WindowsAndMessaging::{
    CS_DBLCLKS, CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DLGC_WANTALLKEYS, DLGC_WANTARROWS, DLGC_WANTCHARS, DLGC_WANTTAB,
    DefWindowProcW, GWLP_USERDATA, GetClientRect, GetSystemMetrics, GetWindowLongPtrW, HMENU, IDC_ARROW, LoadCursorW,
    RegisterClassW, SM_CXDRAG, SendMessageW, SetCursor, SetWindowLongPtrW, WINDOW_EX_STYLE, WINDOW_STYLE, WM_CAPTURECHANGED,
    WM_CHAR, WM_ERASEBKGND, WM_GETDLGCODE, WM_KEYDOWN, WM_KILLFOCUS, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEHWHEEL, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCDESTROY, WM_PAINT, WM_RBUTTONDOWN,
    WM_RBUTTONUP, WM_SETCURSOR, WM_SETFOCUS, WM_SETFONT, WM_SIZE, WM_SYSKEYDOWN, WNDCLASSW, WS_CHILD, WS_TABSTOP,
};
use windows::core::{PCWSTR, w};

const VIEW_CLASS: PCWSTR = w!("BriareusBrowserView");
const ES_AUTOHSCROLL: u32 = 0x0080;
const EM_SETCUEBANNER: u32 = 0x1501;
const WHEEL_DELTA: f64 = 120.0;

/// What the view's window keeps (its GWLP_USERDATA, a leaked `Box`, taken back on WM_NCDESTROY): the screen to tell,
/// and the picture to paint.
struct ViewCtx {
    screen: WeakScreen,
    picture: Rc<RefCell<ViewState>>,
}

fn key_down(vk: u16) -> bool {
    // SAFETY: a plain query of this thread's keyboard state.
    unsafe { GetKeyState(i32::from(vk)) < 0 }
}

fn invalidate(hwnd: Option<HWND>) {
    if let Some(hwnd) = hwnd {
        // SAFETY: our own child window.
        let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
    }
}

fn paint_view(picture: &mut ViewState, hwnd: HWND, dc: HDC) {
    let t = theme();
    let mut rc = RECT::default();
    // SAFETY: GDI drawing into a memory DC of our own, every object selected out and deleted before returning.
    unsafe {
        let _ = GetClientRect(hwnd, &mut rc);
        let (w, h) = (rc.right, rc.bottom);
        if w <= 0 || h <= 0 {
            return;
        }
        let mem = CreateCompatibleDC(Some(dc));
        let bmp = CreateCompatibleBitmap(dc, w, h);
        let old = SelectObject(mem, bmp.into());
        let bg = CreateSolidBrush(COLORREF(t.sunken));
        FillRect(mem, &rc, bg);
        let _ = DeleteObject(bg.into());
        if let Some(pixels) = &picture.pixels {
            let mut d = browser_fit(w - 2, h - 2, picture.pw, picture.ph);
            d.left += 1;
            d.right += 1;
            d.top += 1;
            d.bottom += 1;
            picture.drawn = d;
            let bi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: picture.pw,
                    biHeight: -picture.ph,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            SetStretchBltMode(mem, HALFTONE);
            let _ = SetBrushOrgEx(mem, 0, 0, None);
            StretchDIBits(
                mem,
                d.left,
                d.top,
                d.right - d.left,
                d.bottom - d.top,
                0,
                0,
                picture.pw,
                picture.ph,
                Some(pixels.as_ptr() as *const _),
                &bi,
                DIB_RGB_COLORS,
                SRCCOPY,
            );
        } else {
            picture.drawn = Default::default();
            let note = if picture.feeding { "Waiting for the first picture\u{2026}" } else { "Connecting to the browser\u{2026}" };
            let mut text: Vec<u16> = note.encode_utf16().collect();
            let old_font = SelectObject(mem, font(FontId::Body).into());
            SetBkMode(mem, TRANSPARENT);
            SetTextColor(mem, COLORREF(t.muted));
            let mut r = rc;
            DrawTextW(mem, &mut text, &mut r, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            SelectObject(mem, old_font);
        }
        // A ring in the accent while keys go to the page.
        let ring = CreateSolidBrush(COLORREF(if GetFocus() == hwnd { t.accent } else { t.line }));
        FrameRect(mem, &rc, ring);
        let _ = DeleteObject(ring.into());
        let _ = BitBlt(dc, 0, 0, w, h, Some(mem), 0, 0, SRCCOPY);
        SelectObject(mem, old);
        let _ = DeleteObject(bmp.into());
        let _ = DeleteDC(mem);
    }
}

impl BrowserScreen {
    /// C `screen_browser_show_frame`: the picture on show, or none.
    pub(crate) fn show_frame(&mut self, frame: Option<Frame>) {
        {
            let mut p = self.picture.borrow_mut();
            match frame {
                Some(f) => {
                    p.pixels = Some(f.pixels);
                    (p.pw, p.ph, p.fw, p.fh) = (f.pw, f.ph, f.fw, f.fh);
                }
                None => {
                    p.pixels = None;
                    (p.pw, p.ph, p.fw, p.fh) = (0, 0, 0, 0);
                }
            }
        }
        invalidate(self.view);
    }

    /// C `drain_feed`: takes what the stream left and acts on it.
    pub(crate) fn drain_feed(&mut self, cx: &Cx) {
        let Some(feed) = &self.feed else { return };
        let d = feed.drain();
        if d.heard {
            self.failures = 0;
            if self.state_error.is_some() {
                self.state_error = None;
                self.changed(cx);
            }
        }
        if let Some(frame) = d.frame {
            let was_screenshot = {
                let picture = self.picture.borrow();
                picture.pixels.is_some() && picture.fw == 0
            };
            self.show_frame(Some(frame));
            if self.screenshot_error.take().is_some() || was_screenshot {
                self.changed(cx);
            }
        }
        if let Some(tabs) = d.tabs {
            self.state.read(&tabs);
            self.set_address();
            self.changed(cx);
        }
        if d.closed {
            self.went_down(cx);
            self.read_state(cx);
            self.changed(cx);
        } else if d.ended {
            self.stop_feed(cx);
            let (unauthorized, conflict, retry_after) = match &d.error {
                Some(e) => (e.unauthorized(), e.kind == ApiErrorKind::Http && e.status == 409, e.retry_after),
                None => (false, false, -1.0),
            };
            if unauthorized {
                if let Some(e) = &d.error {
                    store::invalidate_credentials(e);
                }
            } else if conflict {
                self.went_down(cx);
                self.read_state(cx);
                self.changed(cx);
            } else if self.shown
                && let Some(hwnd) = cx.hwnd()
            {
                // A dropped connection: back after a pause that grows while it keeps failing.
                let delay = store::poll_delay_ms(1000, self.failures, retry_after);
                self.failures += 1;
                // SAFETY: a timer on our own pane's window, killed in `stop_feed`.
                unsafe {
                    windows::Win32::UI::WindowsAndMessaging::SetTimer(Some(hwnd), TIMER_RECONNECT, delay.max(1) as u32, None);
                }
            }
        }
    }

    fn press(&mut self, hwnd: HWND, msg: u32, x: i32, y: i32) {
        if self.pressing {
            return;
        }
        self.pressing = true;
        self.dragging = false;
        self.press_x = x;
        self.press_y = y;
        self.clicks = if msg == WM_LBUTTONDBLCLK { 2 } else { 1 };
        self.button = match msg {
            WM_RBUTTONDOWN => "right",
            WM_MBUTTONDOWN => "middle",
            _ => "left",
        };
        // SAFETY: our own view window.
        unsafe { SetCapture(hwnd) };
    }

    fn mouse_move(&mut self, cx: &Cx, x: i32, y: i32) {
        if !self.pressing || self.button != "left" {
            return;
        }
        // SAFETY: a plain query.
        let threshold = unsafe { GetSystemMetrics(SM_CXDRAG) };
        if !self.dragging && (x - self.press_x).abs() + (y - self.press_y).abs() > threshold {
            let down = self.pointer_input("down", self.press_x, self.press_y);
            if down.is_some() {
                self.dragging = true;
                self.send_input(cx, down);
            }
        }
        if self.dragging {
            let mv = self.pointer_input("move", x, y);
            self.send_input(cx, mv);
        }
    }

    fn release(&mut self, cx: &Cx, x: i32, y: i32) {
        if !self.pressing {
            return;
        }
        self.pressing = false;
        // SAFETY: lets go of the capture `press` took.
        let _ = unsafe { ReleaseCapture() };
        if self.dragging {
            let up = self.pointer_input("up", x, y).unwrap_or_else(|| simple_input("up"));
            self.send_input(cx, Some(up));
            return;
        }
        if let Some(mut click) = self.pointer_input("click", self.press_x, self.press_y) {
            if self.button != "left" {
                click.set_str("button", Some(self.button));
            }
            if self.clicks > 1 {
                click.set_num("clickCount", f64::from(self.clicks));
            }
            self.send_input(cx, Some(click));
        }
    }

    fn typed(&mut self, cx: &Cx, c: u16) {
        if (0xD800..=0xDBFF).contains(&c) {
            self.high_surrogate = c;
            return;
        }
        // Control characters came as keys already (Enter, Tab, Backspace, ctrl shortcuts).
        if c < 0x20 || c == 0x7F {
            return;
        }
        let text: Vec<u16> = if (0xDC00..=0xDFFF).contains(&c) {
            if self.high_surrogate == 0 {
                return;
            }
            vec![self.high_surrogate, c]
        } else {
            vec![c]
        };
        self.high_surrogate = 0;
        let mut j = simple_input("type");
        j.set_str("text", Some(&wide_to_utf8(&text)));
        self.send_input(cx, Some(j));
    }

    fn focus_address(&self) {
        if let Some(address) = self.address {
            focus(Some(address));
            select_all(address);
        }
    }

    /// C `screen_browser_ensure_controls`: the controls are children of the pane, which is known once the screen is
    /// shown in it.
    pub(crate) fn ensure_controls(&mut self, cx: &Cx) {
        if self.view.is_some() {
            return;
        }
        let Some(parent) = cx.hwnd() else { return };
        register_view_class();
        // SAFETY: child windows of the pane, destroyed in `destroy`; each frees its own data on WM_NCDESTROY.
        unsafe {
            let module = GetModuleHandleW(None).ok().map(Into::into);
            let Ok(view) = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                VIEW_CLASS,
                w!(""),
                WS_CHILD | WS_TABSTOP,
                0,
                0,
                10,
                10,
                Some(parent),
                None,
                module,
                None,
            ) else {
                return;
            };
            let ctx = Box::new(ViewCtx { screen: cx.screen().downgrade(), picture: self.picture.clone() });
            SetWindowLongPtrW(view, GWLP_USERDATA, Box::into_raw(ctx) as isize);
            self.view = Some(view);
            let address = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("EDIT"),
                w!(""),
                WS_CHILD | WINDOW_STYLE(ES_AUTOHSCROLL),
                0,
                0,
                10,
                10,
                Some(parent),
                Some(HMENU(ID_ADDRESS as isize as _)),
                module,
                None,
            )
            .ok();
            if let Some(address) = address {
                SendMessageW(address, WM_SETFONT, Some(WPARAM(font(FontId::Body).0 as usize)), Some(LPARAM(1)));
                let cue = w!("Enter a web address");
                SendMessageW(address, EM_SETCUEBANNER, Some(WPARAM(1)), Some(LPARAM(cue.as_ptr() as isize)));
                let data = Box::into_raw(Box::new(cx.screen().downgrade())) as usize;
                if !SetWindowSubclass(address, Some(address_proc), ID_ADDRESS as usize, data).as_bool() {
                    drop(Box::from_raw(data as *mut WeakScreen));
                }
                theme_apply_control(address);
            }
            self.address = address;
        }
        self.set_address();
    }
}

fn register_view_class() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        // SAFETY: registering a class whose procedure lives for the program.
        unsafe {
            let wc = WNDCLASSW {
                // Redrawn whole on a resize: the picture is centred, so the pixels it had are in the wrong place.
                style: CS_DBLCLKS | CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(view_proc),
                hInstance: GetModuleHandleW(None).map(Into::into).unwrap_or_default(),
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                lpszClassName: VIEW_CLASS,
                ..Default::default()
            };
            RegisterClassW(&wc);
        }
    });
}

/// Runs `f` on the browser screen now, or once the callback running now returns.
fn tell(ctx: &ViewCtx, f: impl FnOnce(&mut BrowserScreen, &Cx) + 'static) {
    if let Some(screen) = ctx.screen.upgrade() {
        screen.call(move |s, cx| {
            if let Some(b) = s.as_any_mut().downcast_mut::<BrowserScreen>() {
                f(b, cx);
            }
        });
    }
}

unsafe extern "system" fn view_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // SAFETY: GWLP_USERDATA holds the `ViewCtx` `ensure_controls` leaked for this window, or 0; it is freed only here,
    // on WM_NCDESTROY, after which the window gets no more messages.
    unsafe {
        let data = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut ViewCtx;
        if data.is_null() {
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        if msg == WM_NCDESTROY {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            drop(Box::from_raw(data));
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        let ctx = &*data;
        let x = (lp.0 & 0xFFFF) as u16 as i16 as i32;
        let y = ((lp.0 >> 16) & 0xFFFF) as u16 as i16 as i32;
        match msg {
            WM_BROWSER_FEED => {
                tell(ctx, |s, cx| s.drain_feed(cx));
                return LRESULT(0);
            }
            WM_ERASEBKGND => return LRESULT(1),
            WM_SIZE | WM_SETFOCUS | WM_KILLFOCUS => {
                invalidate(Some(hwnd));
                return LRESULT(0);
            }
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(hwnd, &mut ps);
                if let Ok(mut picture) = ctx.picture.try_borrow_mut() {
                    paint_view(&mut picture, hwnd, dc);
                }
                let _ = EndPaint(hwnd, &ps);
                return LRESULT(0);
            }
            WM_GETDLGCODE => return LRESULT((DLGC_WANTALLKEYS | DLGC_WANTCHARS | DLGC_WANTARROWS | DLGC_WANTTAB) as isize),
            WM_SETCURSOR => {
                SetCursor(LoadCursorW(None, IDC_ARROW).ok());
                return LRESULT(1);
            }
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK | WM_RBUTTONDOWN | WM_MBUTTONDOWN => {
                focus(Some(hwnd));
                tell(ctx, move |s, _| s.press(hwnd, msg, x, y));
                return LRESULT(0);
            }
            WM_MOUSEMOVE => {
                tell(ctx, move |s, cx| s.mouse_move(cx, x, y));
                return LRESULT(0);
            }
            WM_LBUTTONUP | WM_RBUTTONUP | WM_MBUTTONUP => {
                tell(ctx, move |s, cx| s.release(cx, x, y));
                return LRESULT(0);
            }
            WM_CAPTURECHANGED => {
                tell(ctx, |s, _| s.pressing = false);
                return LRESULT(0);
            }
            WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
                let mut pt = POINT { x, y };
                let _ = ScreenToClient(hwnd, &mut pt);
                // A notch scrolls 100 pixels, as Chromium does; shift turns it sideways.
                let notches = ((wp.0 >> 16) & 0xFFFF) as u16 as i16 as f64;
                let mut delta = -notches * 100.0 / WHEEL_DELTA;
                let sideways = msg == WM_MOUSEHWHEEL || key_down(VK_SHIFT.0);
                if msg == WM_MOUSEHWHEEL {
                    delta = -delta;
                }
                tell(ctx, move |s, cx| {
                    let Some(mut wheel) = s.pointer_input("wheel", pt.x, pt.y) else { return };
                    wheel.set_num(if sideways { "deltaX" } else { "deltaY" }, delta);
                    s.send_input(cx, Some(wheel));
                });
                return LRESULT(0);
            }
            WM_KEYDOWN | WM_SYSKEYDOWN => {
                let (ctrl, alt) = (key_down(VK_CONTROL.0), key_down(VK_MENU.0));
                let vk = wp.0 as u32;
                if ctrl && vk == u32::from(b'V') {
                    tell(ctx, |s, cx| s.paste(cx));
                    return LRESULT(0);
                }
                if ctrl && vk == u32::from(b'L') {
                    tell(ctx, |s, _| s.focus_address());
                    return LRESULT(0);
                }
                if vk == u32::from(VK_F5.0) {
                    tell(ctx, |s, cx| s.send_input(cx, Some(simple_input("reload"))));
                    return LRESULT(0);
                }
                let character = (u32::from(b'A')..=u32::from(b'Z')).contains(&vk) || (u32::from(b'0')..=u32::from(b'9')).contains(&vk);
                // Letters and digits are typed through WM_CHAR, unless a shortcut holds ctrl or alt.
                if let Some(name) = browser_key_name(vk)
                    && (!character || ctrl || alt)
                {
                    let mut key: Json = simple_input("key");
                    key.set_str("key", Some(name));
                    add_modifiers(&mut key, true);
                    tell(ctx, move |s, cx| s.send_input(cx, Some(key)));
                    return LRESULT(0);
                }
                if msg == WM_KEYDOWN {
                    return LRESULT(0);
                }
            }
            WM_CHAR => {
                let c = wp.0 as u16;
                tell(ctx, move |s, cx| s.typed(cx, c));
                return LRESULT(0);
            }
            _ => {}
        }
        DefWindowProcW(hwnd, msg, wp, lp)
    }
}
