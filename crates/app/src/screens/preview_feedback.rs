//! Capture the preview page in the shared browser and send feedback about a point in that image.

use super::{Cx, HeaderInfo, Screen, ScreenRef, preview::session_args};
use crate::dialogs;
use crate::doc::{ButtonStyle, Doc};
use crate::picture::{Decoded, picture_decode, picture_fit};
use crate::store::{self, Request, Slot};
use crate::theme::{DT_WORDBREAK, FontId, px, theme};
use briareus_core::browser::{BrowserRect, browser_page_point};
use briareus_core::preview::preview_page;
use std::rc::Rc;
use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::Graphics::Gdi::ScreenToClient;

pub(crate) const ACT_MARK: i32 = 1000;
pub(crate) const ACT_SEND: i32 = 1001;

pub(crate) fn offered() -> bool {
    store::supports_attachments_on("sessionsPreviewFeedback")
        && store::supports("sessionsPreview")
        && store::supports("sessionsBrowserScreenshot")
}

pub(crate) fn new(id: &str, url: &str) -> ScreenRef {
    ScreenRef::new(None, Feedback {
        id: id.to_string(), url: url.to_string(), request: None, image: None, bytes: Vec::new(),
        rect: BrowserRect::default(), point: None, note: String::new(), error: None, sent: false,
    })
}

struct Feedback {
    id: String,
    url: String,
    request: Slot,
    image: Option<Rc<Decoded>>,
    bytes: Vec<u8>,
    rect: BrowserRect,
    point: Option<(i32, i32)>,
    note: String,
    error: Option<String>,
    sent: bool,
}

impl Feedback {
    fn preview_done(&mut self, cx: &Cx, req: Request) {
        self.request = None;
        if !req.ok {
            self.error = Some(req.error_text());
        } else if req.result.as_ref().is_some_and(|record| preview_page(record, &self.url)) {
            self.request = Some(store::call(
                "sessionsBrowserScreenshot", session_args(&self.id), 0, cx.deliver(Self::capture_done),
            ));
        } else {
            self.error = Some("Open this session’s preview in the shared browser to send feedback.".into());
        }
        cx.relayout();
    }

    fn capture_done(&mut self, cx: &Cx, req: Request) {
        self.request = None;
        if !req.ok {
            self.error = Some(req.error_text());
        } else {
            let bytes = req.bytes.unwrap_or_default();
            let decoded = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") && bytes.len() <= 25 * 1024 * 1024 {
                picture_decode(&bytes, 1280, 900).filter(|image| image.full_w <= 8192 && image.full_h <= 8192)
            } else {
                None
            };
            if let Some(image) = decoded {
                self.image = Some(Rc::new(image));
                self.bytes = bytes;
            } else {
                self.error = Some("The browser screenshot could not be used for feedback.".into());
            }
        }
        cx.relayout();
    }

    fn upload_done(&mut self, cx: &Cx, req: Request) {
        self.request = None;
        if let (Some(upload), Some(image), Some((x, y))) = (req.text.as_deref(), &self.image, self.point) {
            let mut args = session_args(&self.id);
            args.set_str("url", Some(&self.url));
            args.set_str("text", Some(self.note.trim()));
            args.set_str("uploadId", Some(upload));
            for (field, value) in [("width", image.full_w), ("height", image.full_h), ("x", x), ("y", y)] {
                args.set_num(field, f64::from(value));
            }
            self.request = Some(store::call("sessionsPreviewFeedback", args, 0, cx.deliver(
                |s: &mut Feedback, cx, req: Request| {
                    s.request = None;
                    s.sent = req.ok;
                    if !req.ok {
                        store::request_write_error_into(&mut s.error, &req);
                    }
                    cx.relayout();
                },
            )));
        } else {
            self.error = Some(req.error_text());
        }
        cx.relayout();
    }
}

impl Screen for Feedback {
    fn visible(&mut self, cx: &Cx, shown: bool) {
        if shown && offered() && self.image.is_none() && self.request.is_none() && self.error.is_none() {
            self.request = Some(store::call("sessionsPreview", session_args(&self.id), 0, cx.deliver(Self::preview_done)));
        }
    }

    fn destroy(&mut self, _cx: &Cx) {
        self.request = None;
    }

    fn header(&mut self, _cx: &Cx, info: &mut HeaderInfo) {
        info.title = "Preview feedback".into();
        info.subtitle = self.url.clone();
    }

    fn layout(&mut self, _cx: &Cx, doc: &mut Doc) {
        let w = doc.width;
        if self.sent {
            doc.text(0, w, "Preview feedback sent", FontId::Body, theme().success, DT_WORDBREAK);
            return;
        }
        if let Some(error) = &self.error {
            doc.notice(0, w, error);
        }
        let Some(image) = &self.image else {
            if self.request.is_some() {
                doc.loading(0, w, Some("Capturing the preview…"));
            }
            return;
        };
        doc.text(0, w, "Click the screenshot to mark a point.", FontId::Body, theme().ink, DT_WORDBREAK);
        doc.space(px(8));
        let (width, height) = picture_fit(image.picture.width, image.picture.height, w, px(550));
        self.rect = BrowserRect { left: 0, top: doc.y, right: width, bottom: doc.y + height };
        let point = self.point;
        let image = image.clone();
        let item = doc.custom(0, width, height, Box::new(move |_, _, cv, rect| {
            cv.draw_picture(&image.picture, rect);
            if let Some((x, y)) = point {
                let x = rect.left + x * (rect.right - rect.left) / image.full_w;
                let y = rect.top + y * (rect.bottom - rect.top) / image.full_h;
                let dot = RECT { left: x - px(5), top: y - px(5), right: x + px(5), bottom: y + px(5) };
                cv.fill_round_rect(&dot, px(5), theme().accent, theme().ink);
            }
        }), ACT_MARK, 0);
        doc.items[item].hand = true;
        doc.space(px(8));
        if offered() {
            let label = if self.request.is_some() { "Sending…" } else { "Write feedback" };
            doc.button(0, 0, label, ButtonStyle::Prominent, ACT_SEND, 0, self.point.is_some() && self.request.is_none());
        }
    }

    fn action(&mut self, cx: &Cx, action: i32, _arg: isize, mut pt: POINT) {
        if !offered() || self.request.is_some() || self.sent {
            return;
        }
        let Some(pane) = cx.pane() else { return };
        match action {
            ACT_MARK => {
                let Some(image) = &self.image else { return };
                // SAFETY: converts a screen point to this pane's client coordinates.
                if unsafe { ScreenToClient(pane.hwnd(), &mut pt) }.as_bool() {
                    let point = pane.to_content(pt.x, pt.y);
                    self.point = browser_page_point(&self.rect, image.full_w, image.full_h, point.x, point.y)
                        .map(|(x, y)| (x.floor() as i32, y.floor() as i32));
                    cx.relayout();
                }
            }
            ACT_SEND if self.point.is_some() => {
                let Some(text) = dialogs::dialog_text(
                    pane.hwnd(), "Preview feedback", "What should change at the marked point?", "Send", Some(&self.note),
                ) else { return };
                self.note = text;
                if self.note.trim().is_empty() || self.note.trim().encode_utf16().count() > 12000 {
                    self.error = Some("Write a comment of 1–12000 characters.".into());
                } else {
                    self.error = None;
                    self.request = Some(store::upload("preview-feedback.png", self.bytes.clone(), cx.deliver(Self::upload_done)));
                }
                cx.relayout();
            }
            _ => {}
        }
    }
}
