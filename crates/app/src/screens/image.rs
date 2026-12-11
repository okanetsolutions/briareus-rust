//! Port of app/screen_image.c: one picture from a conversation, opened on its own: fitted to the pane, or at a zoom,
//! where the pane scrolls it.

use super::{Cx, HeaderButton, HeaderInfo, Screen, ScreenKind, ScreenRef};
use crate::app;
use crate::attach::format_file_size;
use crate::doc::Doc;
use crate::image_cache;
use crate::picture::{Decoded, picture_decode};
use crate::store;
use crate::theme::{Picture, open_web_url, px, theme};
use briareus_core::remote_image::remote_image_name;
use std::rc::Rc;
use windows::Win32::Foundation::{POINT, RECT};

pub const KIND: ScreenKind = ScreenKind::Image;

pub const ACT_ZOOM_OUT: i32 = 1000;
pub const ACT_ZOOM_IN: i32 = 1001;
pub const ACT_SIZE: i32 = 1002;
pub const ACT_SAVE: i32 = 1003;
pub const ACT_BROWSER: i32 = 1004;

const ZOOM_STEP: f64 = 1.25;
const ZOOM_MIN: f64 = 0.05;
const ZOOM_MAX: f64 = 8.0;

const VK_ADD: u32 = 0x6B;
const VK_SUBTRACT: u32 = 0x6D;
const VK_OEM_PLUS: u32 = 0xBB;
const VK_OEM_MINUS: u32 = 0xBD;
const VK_NUMPAD0: u32 = 0x60;
const VK_NUMPAD1: u32 = 0x61;

/// The picture page (C `ImageScreen`).
pub struct ImageScreen {
    pub url: String,
    pub name: String,
    /// The file as downloaded, for saving; with the worker while it decodes.
    bytes: Option<Vec<u8>>,
    /// At most PICTURE_MAX_PIXELS of it.
    picture: Option<Rc<Picture>>,
    /// The file's own size.
    width: i32,
    height: i32,
    error: Option<String>,
    /// Of the file's own pixels; 0 fits the pane.
    zoom: f64,
}

/// The margin around the picture.
fn margin() -> i32 {
    px(16)
}

/// C `image_screen_new`: the picture at `url`, from the image cache.
pub fn new(url: &str) -> ScreenRef {
    let mut s = ImageScreen {
        url: url.to_string(),
        name: remote_image_name(url),
        bytes: None,
        picture: None,
        width: 0,
        height: 0,
        error: None,
        zoom: 0.0,
    };
    let bytes = image_cache::bytes(url);
    if bytes.is_none() {
        s.error = Some("This picture is no longer loaded. Go back and open it again.".to_string());
    }
    let screen = ScreenRef::new(Some(&format!("image:{url}")), s);
    if let Some(bytes) = bytes {
        let weak = screen.downgrade();
        store::async_run(
            move || {
                let decoded = picture_decode(&bytes, 0, 0);
                (bytes, decoded)
            },
            move |(bytes, decoded): (Vec<u8>, Option<Decoded>)| {
                let Some(screen) = weak.upgrade() else { return };
                screen.call(move |s, cx| {
                    if let Some(s) = s.as_any_mut().downcast_mut::<ImageScreen>() {
                        s.decoded(cx, bytes, decoded);
                    }
                });
            },
        );
    }
    screen
}

impl ImageScreen {
    fn decoded(&mut self, cx: &Cx, bytes: Vec<u8>, decoded: Option<Decoded>) {
        self.bytes = Some(bytes);
        match decoded {
            Some(d) => {
                self.width = d.full_w;
                self.height = d.full_h;
                self.picture = Some(Rc::new(d.picture));
            }
            None => self.error = Some("Windows could not read this picture.".to_string()),
        }
        cx.relayout();
        cx.header_changed();
    }

    /// The zoom at which the whole picture is in view, never above its own size.
    fn fit_zoom(&self, cx: &Cx, width: i32) -> f64 {
        let view = cx.pane().map(|p| p.content_rect()).unwrap_or_default();
        let room_w = width - 2 * margin();
        let room_h = view.bottom - view.top - 2 * margin();
        let mut zoom = 1.0;
        if room_w > 0 && self.width as f64 * zoom > room_w as f64 {
            zoom = room_w as f64 / self.width as f64;
        }
        if room_h > 0 && self.height as f64 * zoom > room_h as f64 {
            zoom = room_h as f64 / self.height as f64;
        }
        zoom
    }
    fn shown_zoom(&self, cx: &Cx, width: i32) -> f64 {
        if self.zoom > 0.0 { self.zoom } else { self.fit_zoom(cx, width) }
    }
    fn pane_width(cx: &Cx) -> i32 {
        cx.pane().map_or(0, |p| p.content_width())
    }

    fn set_zoom(&mut self, cx: &Cx, zoom: f64) {
        let mut zoom = zoom;
        if zoom > 0.0 && zoom < ZOOM_MIN {
            zoom = ZOOM_MIN;
        }
        if zoom > ZOOM_MAX {
            zoom = ZOOM_MAX;
        }
        self.zoom = zoom;
        cx.relayout();
        cx.header_changed();
    }

    fn save(&self) {
        let Some(bytes) = self.bytes.clone() else { return };
        // The dialog runs its own message loop, in which the screen may go: it works on copies.
        let name: String = self.name.chars().map(|c| if "<>:\"/\\|?*".contains(c) || (c as u32) < 32 { '_' } else { c }).collect();
        let Some(path) = save_dialog(&name, "Save picture") else { return };
        if std::fs::write(&path, &bytes).is_err() {
            let _ = std::fs::remove_file(&path);
            app::alert("Save picture", "The picture could not be written there.");
        }
    }
}

/// GetSaveFileNameW in Downloads, suggesting `name`; the chosen path.
pub(super) fn save_dialog(name: &str, title: &str) -> Option<std::path::PathBuf> {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Controls::Dialogs::{
        GetSaveFileNameW, OFN_EXPLORER, OFN_HIDEREADONLY, OFN_NOCHANGEDIR, OFN_OVERWRITEPROMPT, OFN_PATHMUSTEXIST, OPENFILENAMEW,
    };
    use windows::Win32::UI::Shell::{FOLDERID_Downloads, KF_FLAG_DEFAULT, SHGetKnownFolderPath};
    use windows::core::{PCWSTR, PWSTR};
    const CHARS: usize = 520;
    let mut file = vec![0u16; CHARS];
    for (i, c) in name.encode_utf16().take(CHARS - 1).enumerate() {
        file[i] = c;
    }
    // SAFETY: a CoTaskMem string freed below.
    let downloads = unsafe { SHGetKnownFolderPath(&FOLDERID_Downloads, KF_FLAG_DEFAULT, None) }.ok();
    let filter: Vec<u16> = "All files\0*.*\0\0".encode_utf16().collect();
    let owner = app::dialog_owner();
    let title: Vec<u16> = title.encode_utf16().chain(Some(0)).collect();
    let mut ofn = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner,
        lpstrFilter: PCWSTR(filter.as_ptr()),
        lpstrFile: PWSTR(file.as_mut_ptr()),
        nMaxFile: CHARS as u32,
        lpstrInitialDir: downloads.map_or(PCWSTR::null(), |d| PCWSTR(d.0)),
        lpstrTitle: PCWSTR(title.as_ptr()),
        Flags: OFN_EXPLORER | OFN_OVERWRITEPROMPT | OFN_PATHMUSTEXIST | OFN_HIDEREADONLY | OFN_NOCHANGEDIR,
        ..Default::default()
    };
    app::modal_begin(owner);
    // SAFETY: the structure points at buffers that outlive the modal call.
    let picked = unsafe { GetSaveFileNameW(&mut ofn) }.as_bool();
    app::modal_end();
    if let Some(d) = downloads {
        // SAFETY: the shell's string, freed once.
        unsafe { CoTaskMemFree(Some(d.0 as *const _)) };
    }
    if !picked {
        return None;
    }
    let len = file.iter().position(|c| *c == 0).unwrap_or(file.len());
    Some(std::path::PathBuf::from(OsString::from_wide(&file[..len])))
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

impl Screen for ImageScreen {
    fn layout(&mut self, cx: &Cx, doc: &mut Doc) {
        let m = margin();
        if let Some(error) = &self.error {
            doc.space(m);
            doc.notice_box(m, doc.width - 2 * m, error);
            return;
        }
        let Some(picture) = self.picture.clone() else {
            doc.space(px(40));
            let w = doc.width;
            doc.loading(0, w, Some("Opening the picture\u{2026}"));
            return;
        };
        let zoom = self.shown_zoom(cx, doc.width);
        let w = ((self.width as f64 * zoom + 0.5) as i32).max(1);
        let h = ((self.height as f64 * zoom + 0.5) as i32).max(1);
        // A picture smaller than the pane sits in its middle; a larger one starts at the margin and scrolls.
        let view = cx.pane().map(|p| p.content_rect()).unwrap_or_default();
        let x = if w < doc.width - 2 * m { (doc.width - w) / 2 } else { m };
        let room_h = view.bottom - view.top;
        doc.space(if h < room_h - 2 * m { (room_h - h) / 2 } else { m });
        let paint = move |_doc: &Doc, _item: &crate::doc::Item, cv: &mut crate::canvas::Canvas, rc: &RECT| {
            // What shows through a picture with transparency.
            cv.fill_rect(rc, theme().sunken);
            cv.draw_picture(&picture, rc);
        };
        let item = doc.custom(x, w, h, Box::new(paint), ACT_SIZE, 0);
        if let Some(it) = doc.item_mut(item) {
            it.hover_fill = false;
        }
        if x + w + m > doc.content_width {
            doc.content_width = x + w + m;
        }
        doc.space(m);
    }

    fn header(&mut self, cx: &Cx, info: &mut HeaderInfo) {
        info.title = self.name.clone();
        let shown = self.picture.is_some();
        if shown {
            let percent = (self.shown_zoom(cx, Self::pane_width(cx)) * 100.0 + 0.5) as i32;
            let size = format_file_size(self.bytes.as_ref().map_or(0, Vec::len));
            info.subtitle = format!("{} \u{D7} {} \u{B7} {size} \u{B7} {percent}%", self.width, self.height);
        }
        button(info, 0xE71F, "\u{2212}", ACT_ZOOM_OUT, shown);
        button(info, 0xE8A3, "+", ACT_ZOOM_IN, shown);
        button(info, 0xE9A6, if self.zoom > 0.0 { "Fit" } else { "Actual size" }, ACT_SIZE, shown);
        button(info, 0xE896, "Save", ACT_SAVE, self.bytes.is_some());
        button(info, 0xE8A7, "Open in browser", ACT_BROWSER, true);
    }

    fn action(&mut self, cx: &Cx, action: i32, _arg: isize, _pt: POINT) {
        let zoom = self.shown_zoom(cx, Self::pane_width(cx));
        match action {
            ACT_ZOOM_OUT => self.set_zoom(cx, zoom / ZOOM_STEP),
            ACT_ZOOM_IN => self.set_zoom(cx, zoom * ZOOM_STEP),
            ACT_SIZE => self.set_zoom(cx, if self.zoom > 0.0 { 0.0 } else { 1.0 }),
            ACT_SAVE => self.save(),
            ACT_BROWSER => open_web_url(&self.url),
            _ => {}
        }
    }

    fn key(&mut self, cx: &Cx, vk: u32, ctrl: bool, _shift: bool) -> bool {
        let none = POINT::default();
        if ctrl && vk == u32::from(b'S') {
            self.action(cx, ACT_SAVE, 0, none);
            return true;
        }
        if vk == VK_ADD || vk == VK_OEM_PLUS {
            self.action(cx, ACT_ZOOM_IN, 0, none);
            return true;
        }
        if vk == VK_SUBTRACT || vk == VK_OEM_MINUS {
            self.action(cx, ACT_ZOOM_OUT, 0, none);
            return true;
        }
        if vk == u32::from(b'0') || vk == VK_NUMPAD0 {
            self.set_zoom(cx, 0.0);
            return true;
        }
        if vk == u32::from(b'1') || vk == VK_NUMPAD1 {
            self.set_zoom(cx, 1.0);
            return true;
        }
        false
    }
}
