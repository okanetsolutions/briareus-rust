//! Port of app/screen_web_app.c: WhatsApp Web in the detail pane, from the sidebar strip. One browser serves every
//! visit: leaving the screen hides it instead of closing it, so the chats stay loaded and coming back is instant. The
//! WebView2 profile is kept on disk, so the QR code is scanned once. It moves into a window of its own, and its browser
//! goes with it.

use super::{Cx, HeaderButton, HeaderInfo, Screen, ScreenFlags, ScreenKind, ScreenRef, WeakScreen};
use crate::app;
use crate::doc::Doc;
use crate::theme::{DT_SINGLELINE, DT_WORDBREAK, FontId, open_web_url, px, theme};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use webview::WebView;
use windows::Win32::Foundation::{POINT, RECT};

pub const KIND: ScreenKind = ScreenKind::WebApp;

pub const ACT_RELOAD: i32 = 1000;
pub const ACT_BROWSER: i32 = 1001;

/// The web apps the sidebar opens (C `WebApp`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WebApp {
    WhatsApp,
}

const WEB_APP_COUNT: usize = 1;

struct WebAppInfo {
    id: &'static str,
    name: &'static str,
    host: &'static str,
    url: &'static str,
    reload_tip: &'static str,
}

impl WebApp {
    fn index(self) -> usize {
        match self {
            WebApp::WhatsApp => 0,
        }
    }
    fn info(self) -> &'static WebAppInfo {
        &APPS[self.index()]
    }
}

const APPS: [WebAppInfo; WEB_APP_COUNT] = [WebAppInfo {
    id: "whatsapp",
    name: "WhatsApp",
    host: "web.whatsapp.com",
    url: "https://web.whatsapp.com/",
    reload_tip: "Reload WhatsApp",
}];

thread_local! {
    /// Live as long as the detail pane, their parent while no window holds them.
    static WEB: RefCell<[Option<Rc<WebView>>; WEB_APP_COUNT]> = const { RefCell::new([None]) };
    /// The screen showing each, which hears its changes: its serial and handle.
    static CURRENT: RefCell<[Option<(u64, WeakScreen)>; WEB_APP_COUNT]> = const { RefCell::new([None]) };
    static SERIAL: Cell<u64> = const { Cell::new(0) };
}

fn web(app: WebApp) -> Option<Rc<WebView>> {
    WEB.with(|w| w.borrow()[app.index()].clone())
}

fn set_web(app: WebApp, value: Option<Rc<WebView>>) {
    WEB.with(|w| w.borrow_mut()[app.index()] = value);
}

fn current_serial(app: WebApp) -> Option<u64> {
    CURRENT.with(|c| c.borrow()[app.index()].as_ref().map(|(serial, _)| *serial))
}

fn web_changed(app: WebApp) {
    let Some(screen) = CURRENT.with(|c| c.borrow()[app.index()].as_ref().and_then(|(_, s)| s.upgrade())) else { return };
    let Some(pane) = screen.pane() else { return };
    pane.relayout();
    pane.header_changed();
}

/// C `WebAppScreen`.
pub struct WebAppScreen {
    pub app: WebApp,
    pub shown: bool,
    serial: u64,
}

/// The screen (C `web_app_screen_new`).
pub fn new(app: WebApp) -> ScreenRef {
    let serial = SERIAL.with(|s| {
        s.set(s.get() + 1);
        s.get()
    });
    ScreenRef::new(Some(app.info().id), WebAppScreen { app, shown: false, serial })
}

impl WebAppScreen {
    fn is_current(&self) -> bool {
        current_serial(self.app) == Some(self.serial)
    }
}

impl Screen for WebAppScreen {
    fn flags(&self) -> ScreenFlags {
        ScreenFlags { detachable: true, ..ScreenFlags::default() }
    }

    fn destroy(&mut self, _cx: &Cx) {
        if !self.is_current() {
            return;
        }
        CURRENT.with(|c| c.borrow_mut()[self.app.index()] = None);
        // A window of its own closing hands the browser back to the detail pane, which outlives it.
        if let Some(web) = web(self.app) {
            web.show(false);
            if let Some(detail) = app::detail_pane() {
                web.set_parent(detail.hwnd());
            }
        }
    }

    fn layout(&mut self, _cx: &Cx, doc: &mut Doc) {
        let web = web(self.app);
        if web.as_ref().is_some_and(|w| w.ready()) {
            return;
        }
        let t = theme();
        let w = doc.width;
        let error = web.as_ref().and_then(|w| w.error().map(str::to_string));
        let opening = format!("Opening {}\u{2026}", self.app.info().name);
        doc.space(px(18));
        doc.text(px(4), w - px(8), error.as_deref().unwrap_or(&opening), FontId::Body, if error.is_some() { t.danger } else { t.muted }, DT_WORDBREAK);
        if error.is_some() {
            doc.space(px(8));
            let i = doc.text(px(4), w - px(8), "Open in your browser instead \u{2197}", FontId::Body, t.accent, DT_SINGLELINE);
            if let Some(item) = doc.item_mut(i) {
                item.action = ACT_BROWSER;
                item.hand = true;
            }
        }
    }

    fn header(&mut self, _cx: &Cx, info: &mut HeaderInfo) {
        let a = self.app.info();
        info.title = a.name.to_string();
        info.subtitle = a.host.to_string();
        info.buttons.push(HeaderButton {
            glyph: '\u{E72C}',
            action: ACT_RELOAD,
            enabled: web(self.app).is_some_and(|w| w.ready()),
            tip: Some(a.reload_tip.to_string()),
            ..HeaderButton::default()
        });
        info.buttons.push(HeaderButton {
            glyph: '\u{E774}',
            action: ACT_BROWSER,
            enabled: true,
            tip: Some("Open in your browser".to_string()),
            ..HeaderButton::default()
        });
    }

    fn action(&mut self, _cx: &Cx, action: i32, _arg: isize, _pt: POINT) {
        if action == ACT_RELOAD {
            if let Some(web) = web(self.app) {
                web.reload();
            }
        } else if action == ACT_BROWSER {
            open_web_url(self.app.info().url);
        }
    }

    /// The browser fills the pane under its header, edge to edge.
    fn place(&mut self, cx: &Cx, content: &RECT, _scroll_y: i32) {
        if !self.shown || !self.is_current() {
            return;
        }
        let Some(hwnd) = cx.hwnd() else { return };
        let web = match web(self.app) {
            Some(web) => {
                web.set_parent(hwnd);
                web
            }
            None => {
                let app = self.app;
                let web = Rc::new(WebView::new(hwnd, app.info().url, Box::new(move || web_changed(app))));
                set_web(app, Some(web.clone()));
                web
            }
        };
        let on = web.ready() && content.bottom > content.top;
        if on {
            web.set_bounds(content);
        }
        web.show(on);
    }

    fn visible(&mut self, cx: &Cx, shown: bool) {
        self.shown = shown;
        if shown {
            // A browser that failed to start is tried again on the next visit.
            if web(self.app).is_some_and(|w| w.error().is_some()) {
                set_web(self.app, None);
            }
            // Moved to its new pane now, not at the next paint: a window docking back is destroyed before that paint.
            if let (Some(web), Some(hwnd)) = (web(self.app), cx.hwnd()) {
                web.set_parent(hwnd);
            }
            CURRENT.with(|c| c.borrow_mut()[self.app.index()] = Some((self.serial, cx.screen().downgrade())));
            cx.relayout();
        } else if self.is_current()
            && let Some(web) = web(self.app)
        {
            web.show(false);
        }
    }

    fn refresh(&mut self, _cx: &Cx) {
        if let Some(web) = web(self.app) {
            web.reload();
        }
    }
}

// TODO(wave3): app::webview. A stand-in for the WebView2 browser (C webview.h) until agent `project` ports it: it
// never becomes ready and reports, as a browser that could not start does, why, so the screen offers the system browser.
mod webview {
    use windows::Win32::Foundation::{HWND, RECT};

    pub struct WebView {
        error: Option<String>,
    }

    impl WebView {
        /// C `webview_new`: `changed` hears the browser's state change, on the UI thread, later.
        pub fn new(_parent: HWND, _url: &str, changed: Box<dyn Fn()>) -> WebView {
            crate::store::defer(changed);
            WebView { error: Some("The embedded browser is not available in this build.".to_string()) }
        }
        pub fn set_bounds(&self, _rc: &RECT) {}
        pub fn show(&self, _shown: bool) {}
        pub fn set_parent(&self, _parent: HWND) {}
        pub fn reload(&self) {}
        pub fn ready(&self) -> bool {
            false
        }
        pub fn error(&self) -> Option<&str> {
            self.error.as_deref()
        }
    }
}

#[cfg(test)]
mod tests {
    //! No C suite covers app/screen_web_app.c; these check its page, header and browser lifecycle with the stand-in
    //! browser. ACT_BROWSER is not exercised: it opens the system browser.
    use super::*;
    use crate::screens;
    use crate::testing::{ScreenFixture, draw, find};

    fn header(s: &ScreenRef) -> HeaderInfo {
        let mut info = HeaderInfo::default();
        s.with(|s, cx| s.header(cx, &mut info)).unwrap();
        info
    }

    #[test]
    fn open_kind_is_whatsapp() {
        let s = screens::open(ScreenKind::WebApp);
        assert!(s.has_id("whatsapp"));
        assert!(s.flags().detachable);
        assert!(s.with_as(|w: &mut WebAppScreen, _| w.app == WebApp::WhatsApp).unwrap());
    }

    #[test]
    fn opening_page_and_header() {
        let mut f = ScreenFixture::new(Vec::new());
        let s = new(WebApp::WhatsApp);
        let _pane = f.mount(&s);
        let doc = draw(&s);
        assert!(find(&doc, "Opening WhatsApp\u{2026}").is_some());
        assert!(find(&doc, "Open in your browser instead \u{2197}").is_none());
        let info = header(&s);
        assert_eq!(info.title, "WhatsApp");
        assert_eq!(info.subtitle, "web.whatsapp.com");
        assert_eq!(info.buttons.len(), 2);
        assert_eq!((info.buttons[0].glyph, info.buttons[0].action, info.buttons[0].enabled), ('\u{E72C}', ACT_RELOAD, false));
        assert_eq!(info.buttons[0].tip.as_deref(), Some("Reload WhatsApp"));
        assert_eq!((info.buttons[1].glyph, info.buttons[1].action, info.buttons[1].enabled), ('\u{E774}', ACT_BROWSER, true));
        assert_eq!(info.buttons[1].tip.as_deref(), Some("Open in your browser"));
    }

    #[test]
    fn browser_is_made_on_place_and_failure_offers_the_system_browser() {
        let mut f = ScreenFixture::new(Vec::new());
        let s = new(WebApp::WhatsApp);
        let _pane = f.mount(&s);
        let content = RECT { left: 0, top: 0, right: 800, bottom: 600 };
        // Not shown: nothing is made.
        s.with(|s, cx| s.place(cx, &content, 0));
        assert!(web(WebApp::WhatsApp).is_none());
        s.with(|s, cx| s.visible(cx, true));
        s.with(|s, cx| s.place(cx, &content, 0));
        let first = web(WebApp::WhatsApp).expect("the browser is made");
        let doc = draw(&s);
        let link = find(&doc, "Open in your browser instead \u{2197}").expect("the browser link");
        assert_eq!(doc.item(link).unwrap().action, ACT_BROWSER);
        assert!(doc.item(link).unwrap().hand);
        assert!(find(&doc, "The embedded browser is not available in this build.").is_some());
        // A browser that failed is tried again on the next visit.
        s.with(|s, cx| s.visible(cx, false));
        s.with(|s, cx| s.visible(cx, true));
        assert!(web(WebApp::WhatsApp).is_none());
        s.with(|s, cx| s.place(cx, &content, 0));
        assert!(!Rc::ptr_eq(&first, &web(WebApp::WhatsApp).unwrap()));
    }

    #[test]
    fn a_newer_screen_takes_the_browser_over() {
        let mut f = ScreenFixture::new(Vec::new());
        let a = new(WebApp::WhatsApp);
        let b = new(WebApp::WhatsApp);
        let _pa = f.mount(&a);
        let _pb = f.mount(&b);
        a.with(|s, cx| s.visible(cx, true));
        b.with(|s, cx| s.visible(cx, true));
        let content = RECT { left: 0, top: 0, right: 800, bottom: 600 };
        // Only the current screen places the browser.
        a.with(|s, cx| s.place(cx, &content, 0));
        assert!(web(WebApp::WhatsApp).is_none());
        // Destroying the older screen leaves the current one in charge.
        a.destroy();
        assert!(b.with_as(|s: &mut WebAppScreen, _| s.is_current()).unwrap());
        b.destroy();
        assert!(current_serial(WebApp::WhatsApp).is_none());
    }
}
