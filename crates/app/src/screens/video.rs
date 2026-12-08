//! One video from a conversation, played in a local WebView2 page with controls fitted to the pane.
//! Hiding the screen pauses playback and keeps its position. Leaving the screen closes the browser.

use super::{Cx, HeaderButton, HeaderInfo, Screen, ScreenFlags, ScreenKind, ScreenRef};
use crate::doc::Doc;
use crate::theme::{DT_SINGLELINE, DT_WORDBREAK, FontId, open_web_url, px, theme};
use crate::webview::WebView;
use briareus_core::remote_image::{remote_image_host, remote_image_name};
use windows::Win32::Foundation::{POINT, RECT};

pub const KIND: ScreenKind = ScreenKind::Video;

pub const ACT_RELOAD: i32 = 1000;
pub const ACT_BROWSER: i32 = 1001;

/// The video page.
pub struct VideoScreen {
    pub url: String,
    pub name: String,
    /// Made when the visible screen is placed in the pane's window.
    web: Option<WebView>,
    shown: bool,
}

/// The video at `url`, an HTTPS address the conversation linked to.
pub fn new(url: &str) -> ScreenRef {
    let s = VideoScreen { url: url.to_string(), name: remote_image_name(url), web: None, shown: false };
    ScreenRef::new(Some(&format!("video:{url}")), s)
}

fn video_html(url: &str) -> String {
    let url = url.replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('\'', "&#39;");
    format!(
        r#"<!doctype html><html><body style="margin:0;height:100vh;background:black">
<video src="{url}" controls autoplay style="display:block;width:100%;height:100%;object-fit:contain"></video>
</body></html>"#
    )
}

fn button(info: &mut HeaderInfo, glyph: u32, label: &str, action: i32, enabled: bool) {
    info.buttons.push(HeaderButton {
        glyph: char::from_u32(glyph).unwrap_or(' '),
        action,
        enabled,
        label: label.to_string(),
        ..Default::default()
    });
}

impl Screen for VideoScreen {
    fn flags(&self) -> ScreenFlags {
        ScreenFlags { effective_visibility: true, ..Default::default() }
    }

    fn destroy(&mut self, _cx: &Cx) {
        // Leaving the screen closes the browser.
        self.web = None;
    }

    fn layout(&mut self, _cx: &Cx, doc: &mut Doc) {
        if self.web.as_ref().is_some_and(WebView::ready) {
            return;
        }
        let t = theme();
        let w = doc.width;
        let error = self.web.as_ref().and_then(|w| w.error().map(str::to_string));
        doc.space(px(18));
        doc.text(px(4), w - px(8), error.as_deref().unwrap_or("Opening the video\u{2026}"), FontId::Body, if error.is_some() { t.danger } else { t.muted }, DT_WORDBREAK);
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
        info.title = self.name.clone();
        info.subtitle = remote_image_host(&self.url).unwrap_or_default();
        button(info, 0xE72C, "Reload", ACT_RELOAD, self.web.as_ref().is_some_and(WebView::ready));
        button(info, 0xE8A7, "Open in browser", ACT_BROWSER, true);
    }

    fn action(&mut self, _cx: &Cx, action: i32, _arg: isize, _pt: POINT) {
        match action {
            ACT_RELOAD => {
                if let Some(web) = &self.web {
                    web.reload();
                }
            }
            ACT_BROWSER => open_web_url(&self.url),
            _ => {}
        }
    }

    /// The browser fills the pane under its header, edge to edge.
    fn place(&mut self, cx: &Cx, content: &RECT, _scroll_y: i32) {
        if !self.shown {
            return;
        }
        let Some(hwnd) = cx.hwnd() else { return };
        let web = self.web.get_or_insert_with(|| {
            let weak = cx.screen().downgrade();
            WebView::new_html(
                hwnd,
                &video_html(&self.url),
                Box::new(move || {
                    let Some(pane) = weak.upgrade().and_then(|s| s.pane()) else { return };
                    pane.relayout();
                    pane.header_changed();
                }),
            )
        });
        web.set_parent(hwnd);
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
            if self.web.as_ref().is_some_and(|w| w.error().is_some()) {
                self.web = None;
            }
            // Docking destroys the old window before the next paint.
            if let (Some(web), Some(hwnd)) = (&self.web, cx.hwnd()) {
                web.set_parent(hwnd);
            }
            cx.relayout();
        } else if let Some(web) = &self.web {
            // Pause before hiding so the same player keeps its position.
            web.execute_script("document.querySelector('video')?.pause()");
            web.show(false);
            // A move into a hidden pane must also reparent before the old window closes.
            if let Some(hwnd) = cx.hwnd() {
                web.set_parent(hwnd);
            }
        }
    }

    fn refresh(&mut self, _cx: &Cx) {
        if let Some(web) = &self.web {
            web.reload();
        }
    }
}

#[cfg(test)]
mod tests {
    //! The browser as tests have it: it never starts, as without the runtime. ACT_BROWSER is not exercised: it opens
    //! the system browser.
    use super::*;
    use crate::testing::{ScreenFixture, draw, find};

    fn header(s: &ScreenRef) -> HeaderInfo {
        let mut info = HeaderInfo::default();
        s.with(|s, cx| s.header(cx, &mut info)).unwrap();
        info
    }

    #[test]
    fn the_video_source_is_html_escaped() {
        let html = video_html(r#"https://files.example/run.mp4?a=1&b="<>'"#);
        assert!(html.contains(r#"src="https://files.example/run.mp4?a=1&amp;b=&quot;&lt;&gt;&#39;" controls autoplay"#));
    }

    #[test]
    fn opening_page_and_header() {
        let mut f = ScreenFixture::new(Vec::new());
        let s = new("https://files.example/session-files/ab/verificacion%20final.mp4");
        let _pane = f.mount(&s);
        assert!(s.has_id("video:https://files.example/session-files/ab/verificacion%20final.mp4"));
        let doc = draw(&s);
        assert!(find(&doc, "Opening the video\u{2026}").is_some());
        let info = header(&s);
        assert_eq!(info.title, "verificacion final.mp4");
        assert_eq!(info.subtitle, "files.example");
        assert_eq!(info.buttons.len(), 2);
        assert_eq!((info.buttons[0].action, info.buttons[0].enabled), (ACT_RELOAD, false));
        assert_eq!((info.buttons[1].action, info.buttons[1].enabled), (ACT_BROWSER, true));
    }

    #[test]
    fn the_browser_is_made_when_shown_and_a_failure_offers_the_system_browser() {
        let mut f = ScreenFixture::new(Vec::new());
        let s = new("https://files.example/run.mp4");
        let _pane = f.mount(&s);
        assert!(s.flags().effective_visibility);
        let content = RECT { left: 0, top: 0, right: 800, bottom: 600 };
        let made = |s: &ScreenRef| s.with_as(|v: &mut VideoScreen, _| v.web.is_some()).unwrap();
        // Not shown: nothing is made.
        s.with(|s, cx| s.place(cx, &content, 0));
        assert!(!made(&s));
        s.with(|s, cx| s.visible(cx, true));
        s.with(|s, cx| s.place(cx, &content, 0));
        assert!(made(&s));
        let doc = draw(&s);
        let link = find(&doc, "Open in your browser instead \u{2197}").expect("the browser link");
        assert_eq!(doc.item(link).unwrap().action, ACT_BROWSER);
        assert!(find(&doc, "The Microsoft Edge WebView2 Runtime is not installed.").is_some());
        // Hiding keeps the browser; showing drops a failed browser so placement can retry.
        s.with(|s, cx| s.visible(cx, false));
        assert!(made(&s));
        s.with(|s, cx| s.visible(cx, true));
        assert!(!made(&s));
        s.with(|s, cx| s.place(cx, &content, 0));
        assert!(made(&s));
        s.with(|s, cx| s.destroy(cx));
        assert!(!made(&s));
    }
}
