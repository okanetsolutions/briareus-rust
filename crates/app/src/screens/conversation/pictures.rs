//! Port of app/screen_conversation_pictures.c: a picture under the reply that links to it, its preview once fetched,
//! and until then a line saying what it waits for.

use super::{ACT_PICTURE_ALLOW, ACT_PICTURE_OPEN, ACT_PICTURE_RETRY, ACT_VIDEO_OPEN, ConversationScreen};
use crate::canvas::{Canvas, text_width};
use crate::doc::{ACTION_NONE, Doc, Item};
use crate::image_cache::{self, ImageInfo, ImageState};
use crate::picture::picture_fit;
use crate::screens::Cx;
use crate::theme::{DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_SINGLELINE, DT_VCENTER, FontId, px, theme};
use briareus_core::markdown::MdImage;
use briareus_core::remote_image::{remote_image_host, remote_image_name, remote_video_url};
use std::cell::RefCell;
use std::rc::Rc;
use windows::Win32::Foundation::RECT;

/// The words that stand for the picture, or its file's name when the reply gave none of its own.
fn tile_label(image: &MdImage) -> String {
    let alt = image.alt.trim();
    if !alt.is_empty() && alt != image.url {
        return alt.to_string();
    }
    remote_image_name(&image.url)
}

fn tile_note(info: &ImageInfo, url: &str) -> Option<String> {
    match info.state {
        ImageState::Loading => Some("Loading\u{2026}".to_string()),
        ImageState::Failed => Some(format!("Click to try again \u{B7} {}", info.error.as_deref().unwrap_or("The picture could not be loaded."))),
        ImageState::Ready => None,
        ImageState::Ask if info.host_allowed => Some("Click to show this picture".to_string()),
        ImageState::Ask => Some(format!("Click to always show pictures from {}", remote_image_host(url).as_deref().unwrap_or("this address"))),
    }
}

fn tile_action(info: &ImageInfo) -> i32 {
    match info.state {
        ImageState::Ask => ACT_PICTURE_ALLOW,
        ImageState::Failed => ACT_PICTURE_RETRY,
        ImageState::Ready => ACT_PICTURE_OPEN,
        ImageState::Loading => ACTION_NONE,
    }
}

/// A reply's video: a tile that plays it in the app. Nothing is fetched until it is played. The item's arg indexes
/// `urls`.
fn layout_video(doc: &mut Doc, x: i32, w: i32, image: &MdImage, urls: &Rc<RefCell<Vec<String>>>) {
    let url = image.url.clone();
    let label = tile_label(image);
    let note = format!("Click to play \u{B7} {}", remote_image_host(&url).unwrap_or_default());
    let arg = {
        let mut urls = urls.borrow_mut();
        urls.push(url.clone());
        urls.len() as isize - 1
    };
    doc.space(px(8));
    let tw = w.min(px(520));
    let (l, n) = (label.clone(), note.clone());
    let paint = move |doc: &Doc, item: &Item, cv: &mut Canvas, rc: &RECT| {
        let t = theme();
        cv.fill_round_rect(rc, px(8), t.raise, if doc.item_hovered(item) { t.accent } else { t.line });
        let mut glyph = RECT { left: rc.left + px(10), right: rc.left + px(30), ..*rc };
        cv.draw_text("\u{25B6}", &mut glyph, FontId::FootnoteSemibold, t.accent, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        let room = rc.right - px(12) - glyph.right - px(6);
        let name_w = text_width(&l, FontId::FootnoteSemibold).min(room / 2);
        let mut name = RECT { left: glyph.right + px(6), right: glyph.right + px(6) + name_w, ..*rc };
        cv.draw_text(&l, &mut name, FontId::FootnoteSemibold, t.ink, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
        let mut note = RECT { left: name.right + px(10), right: rc.right - px(12), ..*rc };
        cv.draw_text(&n, &mut note, FontId::Footnote, t.accent, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
    };
    let i = doc.custom(x, tw, px(36), Box::new(paint), ACT_VIDEO_OPEN, arg);
    if let Some(it) = doc.item_mut(i) {
        it.tip = Some(url.clone());
        it.text = Some(format!("{label} {note}"));
        it.hover_fill = false;
    }
    doc.space(px(2));
}

/// A reply's picture, as the document's `picture` layout: its preview, which opens it, or what it waits for
/// (C `screen_conversation_layout_picture`); for a link to a video, a tile that plays it. The item's arg indexes
/// `urls`.
pub(crate) fn layout_picture(doc: &mut Doc, x: i32, w: i32, image: &MdImage, urls: &Rc<RefCell<Vec<String>>>) {
    if remote_video_url(&image.url) {
        if crate::screens::video::qa_file(&image.url).is_none() || crate::screens::video::qa_offered() {
            layout_video(doc, x, w, image, urls);
        }
        return;
    }
    let info = image_cache::get(&image.url);
    let url = image.url.clone();
    let label = tile_label(image);
    let note = tile_note(&info, &url).unwrap_or_default();
    let arg = {
        let mut urls = urls.borrow_mut();
        urls.push(url.clone());
        urls.len() as isize - 1
    };
    doc.space(px(8));
    let item = if info.state == ImageState::Ready {
        let room = if w > px(40) { w - 2 } else { px(40) };
        let (tw, th) = picture_fit(info.preview_w, info.preview_h, room, 0);
        let shown = url.clone();
        let paint = move |doc: &Doc, item: &Item, cv: &mut Canvas, rc: &RECT| {
            let t = theme();
            cv.fill_round_rect(rc, px(8), t.sunken, if doc.item_hovered(item) { t.accent } else { t.line });
            // Drawing it is what keeps it: a preview that gave way to others comes back once it is in view again.
            let Some(preview) = image_cache::shown(&shown) else { return };
            let inner = RECT { left: rc.left + 1, top: rc.top + 1, right: rc.right - 1, bottom: rc.bottom - 1 };
            cv.clip_round(&inner, px(7));
            cv.draw_picture(&preview, &inner);
            cv.unclip();
        };
        let i = doc.custom(x, tw + 2, th + 2, Box::new(paint), tile_action(&info), arg);
        if let Some(it) = doc.item_mut(i) {
            it.tip = Some(format!("{label} \u{B7} {} \u{D7} {}", info.width, info.height));
        }
        i
    } else {
        let tw = w.min(px(520));
        let (l, n) = (label.clone(), note.clone());
        let paint = move |doc: &Doc, item: &Item, cv: &mut Canvas, rc: &RECT| {
            let t = theme();
            let hovered = item.action != 0 && doc.item_hovered(item);
            cv.fill_round_rect(rc, px(8), t.raise, if hovered { t.accent } else { t.line });
            let mut glyph = RECT { left: rc.left + px(10), right: rc.left + px(30), ..*rc };
            cv.draw_text("\u{1F5BC}", &mut glyph, FontId::Emoji, t.muted, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            let room = rc.right - px(12) - glyph.right - px(6);
            let name_w = text_width(&l, FontId::FootnoteSemibold).min(room / 2);
            let mut name = RECT { left: glyph.right + px(6), right: glyph.right + px(6) + name_w, ..*rc };
            cv.draw_text(&l, &mut name, FontId::FootnoteSemibold, t.ink, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
            let mut note = RECT { left: name.right + px(10), right: rc.right - px(12), ..*rc };
            cv.draw_text(&n, &mut note, FontId::Footnote, if item.action != 0 { t.accent } else { t.muted }, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
        };
        let i = doc.custom(x, tw, px(36), Box::new(paint), tile_action(&info), arg);
        if let Some(it) = doc.item_mut(i) {
            it.tip = Some(match &info.error {
                Some(e) => format!("{e}\n{url}"),
                None => url.clone(),
            });
            it.text = Some(format!("{label} {note}"));
        }
        i
    };
    if let Some(it) = doc.item_mut(item) {
        it.hover_fill = false;
    }
    doc.space(px(2));
}

impl ConversationScreen {
    /// True when the action was a picture's or a video's (C `screen_conversation_picture_action`).
    pub(crate) fn picture_action(&mut self, cx: &Cx, action: i32, arg: isize) -> bool {
        if ![ACT_PICTURE_OPEN, ACT_PICTURE_ALLOW, ACT_PICTURE_RETRY, ACT_VIDEO_OPEN].contains(&action) {
            return false;
        }
        let Some(url) = self.picture_url(arg) else { return true };
        if action == ACT_VIDEO_OPEN {
            let video = if let Some(file) = crate::screens::video::qa_file(&url) {
                if !crate::screens::video::qa_offered() {
                    return true;
                }
                crate::screens::video::new_recording(&file)
            } else {
                crate::screens::video::new(&url)
            };
            if let Some(pane) = cx.pane() {
                // Back from the video, the conversation is where it was left, as from a picture.
                self.return_scroll = if self.at_bottom { -1 } else { pane.scroll_y() };
                pane.push(video);
            }
        } else if action == ACT_PICTURE_ALLOW {
            image_cache::allow(&url);
        } else if action == ACT_PICTURE_RETRY {
            image_cache::retry(&url);
        } else if let Some(pane) = cx.pane()
            && image_cache::get(&url).preview.is_some()
        {
            // Back from the picture, the conversation is where it was left rather than at its end.
            self.return_scroll = if self.at_bottom { -1 } else { pane.scroll_y() };
            pane.push(crate::screens::image::new(&url));
        }
        true
    }
}
