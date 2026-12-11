//! Port of app/attach_list.c, app/attach_queue.c, app/attach_list.h and app/attach_list_internal.h: the files for a
//! composer's next message or first prompt, as the dashboard's `.attach-list`. Each is taken from a paste, a drop or
//! the 📎 button's dialog, uploaded in turn, and shown as a chip with ✕ above the text until it is sent.
//!
//! The queue lives on the UI thread; workers own only the active source and an atomic cancellation flag. One file is
//! read and uploaded at a time. A change of scope (the project), of account or of endpoint clears the selection.

use crate::app;
use crate::attach::{AttachFile, Attacher, attach_file_read, clipboard_has_files, clipboard_has_text, format_file_size};
use crate::canvas::{Canvas, text_width};
use crate::screens::WeakScreen;
use crate::store::{self, Request, RequestOptions, Slot, with_store};
use crate::theme::{DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_SINGLELINE, DT_VCENTER, FontId, px, theme};
use briareus_core::api::ApiClient;
use briareus_core::json::Json;
use std::cell::RefCell;
use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::UI::Shell::HDROP;

/// The dashboard's "At most 10 files per message" (C `ATTACHMENTS_MAX`).
pub const ATTACHMENTS_MAX: usize = 10;

/// One chip (C `Attachment`).
struct Attachment {
    name: String,
    size: usize,
    id: Option<String>,
    remove_rc: RECT,
    source: AttachFile,
    cancelled: Arc<AtomicBool>,
    req: Slot,
}
type Item = Rc<RefCell<Attachment>>;

struct ListState {
    owner: WeakScreen,
    call: String,
    scope: Option<String>,
    items: Vec<Item>,
    attacher: Option<Rc<Attacher>>,
    active: Option<Item>,
    client: Option<Arc<ApiClient>>,
    device: Json,
    generation: usize,
    retired: bool,
}

/// A composer's files (C `AttachList`). A cheap handle: clones are the same list. [`AttachList::free`] retires it.
#[derive(Clone)]
pub struct AttachList(Rc<RefCell<ListState>>);

thread_local! {
    static LISTS: RefCell<Vec<Weak<RefCell<ListState>>>> = const { RefCell::new(Vec::new()) };
    /// Tests capture the feedback instead of a modal message box.
    static ALERT_HOOK: RefCell<Option<AlertHook>> = const { RefCell::new(None) };
    /// Tests answer the 📎 dialog: the buffer GetOpenFileNameW would fill, or `None` for a cancel.
    static PICKER_HOOK: RefCell<Option<PickerHook>> = const { RefCell::new(None) };
}

type PickerHook = Rc<dyn Fn() -> Option<Vec<u16>>>;
type AlertHook = Rc<dyn Fn(&str, &str)>;

/// Replaces `app::alert` for this thread's lists (tests).
#[cfg(test)]
pub(crate) fn set_alert_hook(hook: Option<AlertHook>) {
    ALERT_HOOK.with(|h| *h.borrow_mut() = hook);
}
/// Replaces the open dialog for this thread's lists (tests).
#[cfg(test)]
pub(crate) fn set_picker_hook(hook: Option<PickerHook>) {
    PICKER_HOOK.with(|h| *h.borrow_mut() = hook);
}

fn alert(title: &str, message: &str) {
    if let Some(hook) = ALERT_HOOK.with(|h| h.borrow().clone()) {
        hook(title, message);
    } else {
        app::alert(title, message);
    }
}

fn unsupported() {
    alert("Attachments", "This server does not take files with a message. Update Briareus to a version whose client API accepts uploads.");
}

/// The store calls this before dropping a connection, including signout and credential invalidation
/// (C `attach_lists_disconnect`).
pub fn attach_lists_disconnect() {
    let lists: Vec<AttachList> = LISTS.with(|l| l.borrow().iter().filter_map(Weak::upgrade).map(AttachList).collect());
    for l in lists {
        l.clear();
    }
}

fn chip_label(a: &Attachment) -> String {
    if a.size == 0 {
        return format!("\u{2026} {}", a.name);
    }
    format!("{} {} \u{B7} {}", if a.id.is_some() { "\u{1F4CE}" } else { "\u{2026}" }, a.name, format_file_size(a.size))
}

/// The 📎 button in a composer's row of buttons, at `rc` (C `attach_button_paint`).
pub fn attach_button_paint(cv: &mut Canvas, rc: &RECT, enabled: bool) {
    let t = theme();
    let mut r = *rc;
    cv.fill_round_rect(&r, px(8), t.raise, t.line);
    cv.draw_text("\u{1F4CE}", &mut r, FontId::EmojiLarge, if enabled { t.muted } else { t.line }, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
}

impl AttachList {
    /// `call` is what the files go with (`message` or `start_session`); the owner's pane hears of every change
    /// (C `attach_list_new`).
    pub fn new(owner: WeakScreen, call: &str) -> AttachList {
        let l = AttachList(Rc::new(RefCell::new(ListState {
            owner,
            call: call.to_string(),
            scope: None,
            items: Vec::new(),
            attacher: None,
            active: None,
            client: None,
            device: Json::Null,
            generation: 0,
            retired: false,
        })));
        LISTS.with(|lists| {
            let mut lists = lists.borrow_mut();
            lists.retain(|w| w.strong_count() > 0);
            lists.push(Rc::downgrade(&l.0));
        });
        l
    }

    /// Cancels the uploads under way and forgets the files (C `attach_list_free`).
    pub fn free(&self) {
        LISTS.with(|lists| lists.borrow_mut().retain(|w| w.upgrade().is_some_and(|s| !Rc::ptr_eq(&s, &self.0))));
        self.0.borrow_mut().retired = true;
        self.clear();
    }

    fn weak(&self) -> Weak<RefCell<ListState>> {
        Rc::downgrade(&self.0)
    }

    /// C `attach_list_changed`: the owner's pane redraws its footer.
    fn changed(&self) {
        let (retired, owner) = {
            let s = self.0.borrow();
            (s.retired, s.owner.clone())
        };
        if retired {
            return;
        }
        if let Some(pane) = owner.upgrade().and_then(|s| s.pane()) {
            pane.footer_changed();
        }
    }

    fn call(&self) -> String {
        self.0.borrow().call.clone()
    }

    /// Whether the server takes files with the list's call from this token (C `attach_list_supported`).
    pub fn supported(&self) -> bool {
        store::supports_attachments_on(&self.call())
    }

    fn account_current(&self) -> bool {
        let (client, device, call) = {
            let s = self.0.borrow();
            (s.client.clone(), s.device.clone(), s.call.clone())
        };
        let same = with_store(|st| {
            st.has_device
                && match (&st.client, &client) {
                    (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                    _ => false,
                }
                && st.device.to_json().equal(&device)
        });
        same && store::supports_attachments_on(&call)
    }

    /// C `attach_list_sync`.
    fn sync(&self) {
        if !self.account_current() {
            self.clear();
        }
    }

    fn clear(&self) {
        let attacher = {
            let mut s = self.0.borrow_mut();
            s.generation += 1;
            s.attacher.take()
        };
        drop(attacher);
        loop {
            let n = self.0.borrow().items.len();
            if n == 0 {
                break;
            }
            self.remove(n - 1);
        }
    }

    /// Changing the composer's scope clears its selection, including pending metadata (C `attach_list_scope`).
    pub fn scope(&self, scope: Option<&str>) {
        if self.0.borrow().scope.as_deref() == scope {
            return;
        }
        self.clear();
        self.0.borrow_mut().scope = scope.map(str::to_string);
    }

    /// Removes the chip at `index`, cancelling its queued read or its upload (C `attach_list_remove`).
    pub fn remove(&self, index: usize) {
        let removed = {
            let mut s = self.0.borrow_mut();
            if index >= s.items.len() {
                return;
            }
            s.items.remove(index)
        };
        let req = {
            let mut a = removed.borrow_mut();
            a.cancelled.store(true, Ordering::SeqCst);
            a.req.take()
        };
        drop(req);
        self.changed();
    }

    pub fn count(&self) -> usize {
        self.sync();
        self.0.borrow().items.len()
    }

    pub fn uploading(&self) -> bool {
        self.sync();
        let s = self.0.borrow();
        s.attacher.as_ref().is_some_and(|a| a.pending()) || s.items.iter().any(|i| i.borrow().id.is_none())
    }

    /// The uploaded files' ids, as the call's `attachments`; `None` when there are none (C `attach_list_ids`).
    pub fn ids(&self) -> Option<Json> {
        if self.count() == 0 || self.uploading() {
            return None;
        }
        let mut ids = Json::array();
        for i in &self.0.borrow().items {
            ids.push(Json::string_or_null(i.borrow().id.as_deref()));
        }
        Some(ids)
    }

    /// Drops the files whose ids went with a call that succeeded; one attached since stays (C `attach_list_sent`).
    pub fn sent(&self, ids: &Json) {
        for k in 0..ids.count() {
            let id = ids.at(k).str();
            let found = self.0.borrow().items.iter().position(|i| i.borrow().id.as_deref() == id && id.is_some());
            if let Some(j) = found {
                self.remove(j);
            }
        }
        self.changed();
    }

    /// The upload's id, for a test's look at the queue.
    #[cfg(test)]
    pub(crate) fn item_size(&self, index: usize) -> usize {
        self.0.borrow().items[index].borrow().size
    }

    // MARK: - The queue

    fn attacher(&self) -> Rc<Attacher> {
        self.sync();
        if let Some(a) = self.0.borrow().attacher.clone() {
            return a;
        }
        let (client, device) = with_store(|s| (s.client.clone(), s.device.to_json()));
        let weak = self.weak();
        let attacher = Rc::new(Attacher::new(move |files, error| {
            if let Some(l) = weak.upgrade() {
                AttachList(l).arrived(files, error);
            }
        }));
        let mut s = self.0.borrow_mut();
        s.client = client;
        s.device = device;
        s.attacher = Some(attacher.clone());
        attacher
    }

    fn arrived(&self, files: Vec<AttachFile>, error: Option<String>) {
        if !self.account_current() {
            self.sync();
            return;
        }
        let mut refused = error.unwrap_or_default();
        let count = files.len();
        let mut taken = 0;
        for source in files {
            if self.0.borrow().items.len() >= ATTACHMENTS_MAX {
                break;
            }
            let a = Attachment {
                name: source.name.clone(),
                size: source.len,
                id: None,
                remove_rc: RECT::default(),
                source,
                cancelled: Arc::new(AtomicBool::new(false)),
                req: None,
            };
            self.0.borrow_mut().items.push(Rc::new(RefCell::new(a)));
            taken += 1;
        }
        if taken < count {
            if !refused.is_empty() {
                refused.push('\n');
            }
            refused.push_str(&format!("At most {ATTACHMENTS_MAX} files go with one message."));
        }
        // Modal feedback may retire the owner or change its scope; the handle keeps the queue meanwhile.
        let keep = self.clone();
        keep.changed();
        if !refused.is_empty() {
            alert("Attachments", &refused);
        }
        keep.advance();
    }

    fn active_current(&self) -> bool {
        if self.0.borrow().retired {
            return false;
        }
        self.sync();
        self.0.borrow().active.as_ref().is_some_and(|a| !a.borrow().cancelled.load(Ordering::SeqCst))
    }

    fn finish(&self) {
        self.0.borrow_mut().active = None;
        self.changed();
        self.advance();
    }

    fn advance(&self) {
        {
            let s = self.0.borrow();
            if s.retired || s.active.is_some() {
                return;
            }
        }
        self.sync();
        let next = self.0.borrow().items.iter().find(|i| i.borrow().id.is_none()).cloned();
        let Some(item) = next else { return };
        self.0.borrow_mut().active = Some(item.clone());
        let (mut source, cancelled) = {
            let mut a = item.borrow_mut();
            (std::mem::take(&mut a.source), a.cancelled.clone())
        };
        let name = source.name.clone();
        let weak = self.weak();
        let started = store::async_try_run(
            move || {
                // SAFETY: balanced below on this worker thread.
                let co = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
                let error = attach_file_read(&mut source, &cancelled);
                if co.is_ok() {
                    // SAFETY: undoes the CoInitializeEx above.
                    unsafe { CoUninitialize() };
                }
                (source, error)
            },
            move |(source, error): (AttachFile, Option<String>)| {
                if let Some(l) = weak.upgrade() {
                    AttachList(l).read_done(source, error);
                }
            },
        );
        if !started {
            let source = AttachFile { name, ..Default::default() };
            self.read_done(source, Some("The file worker could not be started.".to_string()));
        }
    }

    fn read_done(&self, source: AttachFile, error: Option<String>) {
        let Some(active) = self.0.borrow().active.clone() else { return };
        active.borrow_mut().source = source;
        if !self.active_current() {
            self.finish();
            return;
        }
        let bytes = active.borrow_mut().source.bytes.take();
        let Some(bytes) = bytes else {
            let index = self.0.borrow().items.iter().position(|i| Rc::ptr_eq(i, &active));
            if let Some(i) = index {
                self.remove(i);
            }
            self.finish();
            if let Some(error) = error {
                alert("Attachments", &error);
            }
            return;
        };
        let name = {
            let mut a = active.borrow_mut();
            a.size = a.source.len;
            a.name.clone()
        };
        let weak = self.weak();
        // The finalizer runs after a cancel too: the serial turn lasts until its worker has stopped.
        let completed: store::Finalizer = Box::new(move |r: &Request| {
            if let Some(l) = weak.upgrade() {
                AttachList(l).uploaded(r);
            }
        });
        let handle = store::upload_with(&name, bytes, RequestOptions { completed: Some(completed), ..Default::default() }, |_| {});
        active.borrow_mut().req = Some(handle);
        self.changed();
    }

    fn uploaded(&self, r: &Request) {
        let current_client = {
            let client = self.0.borrow().client.clone();
            with_store(|s| match (&s.client, &client) {
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                _ => false,
            })
        };
        if current_client
            && let Some(e) = r.error.as_ref().filter(|e| e.unauthorized())
        {
            r.auth_checked.set(true);
            store::invalidate_credentials(e);
        }
        let mut error = None;
        if self.active_current() {
            let active = self.0.borrow().active.clone();
            if let Some(active) = active {
                if r.ok {
                    active.borrow_mut().id = r.text.clone();
                } else {
                    error = Some(format!("{} could not be attached: {}", active.borrow().name, r.error_text()));
                    let index = self.0.borrow().items.iter().position(|i| Rc::ptr_eq(i, &active));
                    if let Some(i) = index {
                        self.remove(i);
                    }
                }
            }
        }
        self.finish();
        if let Some(error) = error {
            alert("Attachment", &error);
        }
    }

    // MARK: - Taking files

    fn owner_hwnd(&self) -> Option<HWND> {
        let owner = self.0.borrow().owner.clone();
        owner.upgrade().and_then(|s| s.pane()).map(|p| p.hwnd())
    }

    /// A paste that holds files or an image: true when it was taken as attachments and the text, if any, is not to be
    /// pasted (C `attach_list_paste`).
    pub fn paste(&self) -> bool {
        if !clipboard_has_files() {
            return false;
        }
        if !self.supported() {
            if clipboard_has_text() {
                return false;
            }
            unsupported();
            return true;
        }
        let a = self.attacher();
        let hwnd = self.owner_hwnd();
        self.changed();
        a.from_clipboard(hwnd)
    }

    /// The files of a drop; takes the handle (C `attach_list_drop`).
    pub fn drop_files(&self, drop: HDROP) {
        if !self.supported() {
            // SAFETY: the shell's drop handle, released once.
            unsafe { windows::Win32::UI::Shell::DragFinish(drop) };
            unsupported();
            return;
        }
        let a = self.attacher();
        self.changed();
        a.from_drop(drop);
    }

    /// Paths for background metadata checks, as the picker, a drop and a paste take them (C `attach_list_paths`).
    pub fn paths(&self, paths: &[PathBuf]) {
        if !self.supported() {
            return;
        }
        let a = self.attacher();
        self.changed();
        a.from_paths(paths);
    }

    /// The 📎 button: the open dialog, several files at once (C `attach_list_pick`).
    pub fn pick(&self) {
        let keep = self.clone();
        keep.pick_files();
    }

    fn pick_files(&self) {
        if !self.supported() {
            unsupported();
            return;
        }
        drop(self.attacher());
        let generation = self.0.borrow().generation;
        let owner = self.owner_hwnd().unwrap_or_default();
        app::modal_begin(owner);
        let answer = match PICKER_HOOK.with(|h| h.borrow().clone()) {
            Some(hook) => hook().ok_or(false),
            None => open_dialog(owner, true),
        };
        app::modal_end();
        let buffer = match answer {
            Ok(buffer) => buffer,
            Err(too_small) => {
                if too_small {
                    alert("Attachments", "Too many files at once. Pick fewer.");
                }
                return;
            }
        };
        if !self.0.borrow().retired {
            self.sync();
        }
        {
            let s = self.0.borrow();
            if s.retired || s.generation != generation {
                return;
            }
        }
        self.paths(&picked_paths(&buffer));
    }

    // MARK: - Painting

    /// Places the chips in rows 4px apart, wrapping at `width`; their height with the 6px under them.
    fn layout(&self, width: i32) -> (i32, Vec<RECT>) {
        let s = self.0.borrow();
        if s.items.is_empty() {
            return (0, Vec::new());
        }
        let (mut x, mut y, h, gap) = (0, 0, px(24), px(4));
        let mut out = Vec::with_capacity(s.items.len());
        for item in &s.items {
            let label = chip_label(&item.borrow());
            let w = (px(8) + text_width(&label, FontId::Caption) + px(6) + px(16) + px(6)).min(px(280));
            if x > 0 && x + w > width {
                x = 0;
                y += h + gap;
            }
            out.push(RECT { left: x, top: y, right: x + w, bottom: y + h });
            x += w + gap;
        }
        (y + h + px(6), out)
    }

    /// The chips' height at `width`, with the gap under them; 0 with no files (C `attach_list_height`).
    pub fn height(&self, width: i32) -> i32 {
        self.layout(width).0
    }

    /// Paints the chips from (`left`, `top`) and keeps their ✕ for [`AttachList::click`] (C `attach_list_paint`).
    pub fn paint(&self, cv: &mut Canvas, left: i32, top: i32, width: i32) {
        let (_, rects) = self.layout(width);
        let t = theme();
        let items = self.0.borrow().items.clone();
        for (item, rc) in items.iter().zip(rects) {
            let r = RECT { left: left + rc.left, top: top + rc.top, right: left + rc.right, bottom: top + rc.bottom };
            cv.fill_round_rect(&r, px(6), t.field, t.line);
            let mut a = item.borrow_mut();
            let label = chip_label(&a);
            let mut tr = RECT { left: r.left + px(8), right: r.right - px(6) - px(16), ..r };
            cv.draw_text(&label, &mut tr, FontId::Caption, if a.id.is_some() { t.ink } else { t.muted }, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
            let mut x = RECT { left: r.right - px(6) - px(16), right: r.right - px(6), ..r };
            a.remove_rc = x;
            cv.draw_text("\u{2715}", &mut x, FontId::Caption, t.muted, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        }
    }

    /// True when the point was a chip's ✕, and that file is gone (C `attach_list_click`).
    pub fn click(&self, pt: POINT) -> bool {
        let hit = self.0.borrow().items.iter().position(|i| {
            let r = i.borrow().remove_rc;
            pt.x >= r.left && pt.x < r.right && pt.y >= r.top && pt.y < r.bottom
        });
        if let Some(i) = hit {
            self.remove(i);
            return true;
        }
        false
    }
}

/// The files the dialog named: one full path, or the folder followed by each name, NUL-separated.
fn picked_paths(buffer: &[u16]) -> Vec<PathBuf> {
    let parts: Vec<&[u16]> = buffer.split(|c| *c == 0).take_while(|p| !p.is_empty()).collect();
    let Some((dir, names)) = parts.split_first() else { return Vec::new() };
    let dir = PathBuf::from(OsString::from_wide(dir));
    if names.is_empty() {
        return vec![dir];
    }
    names.iter().map(|n| dir.join(OsString::from_wide(n))).collect()
}

/// Lets the operator select one file to publish as a session download.
pub(crate) fn pick_session_file(owner: HWND) -> Option<PathBuf> {
    app::modal_begin(owner);
    let answer = match PICKER_HOOK.with(|h| h.borrow().clone()) {
        Some(hook) => hook(),
        None => open_dialog(owner, false).ok(),
    };
    app::modal_end();
    picked_paths(&answer?).into_iter().next()
}

/// GetOpenFileNameW: the filled buffer, or `Err(too_small)` when nothing was picked.
fn open_dialog(owner: HWND, multiple: bool) -> Result<Vec<u16>, bool> {
    use windows::Win32::UI::Controls::Dialogs::{
        CommDlgExtendedError, FNERR_BUFFERTOOSMALL, GetOpenFileNameW, OFN_ALLOWMULTISELECT, OFN_EXPLORER, OFN_FILEMUSTEXIST,
        OFN_HIDEREADONLY, OFN_NOCHANGEDIR, OFN_PATHMUSTEXIST, OPENFILENAMEW,
    };
    use windows::core::{PCWSTR, w};
    const CHARS: usize = 32768;
    let mut buf = vec![0u16; CHARS];
    let filter: Vec<u16> = "All files\0*.*\0Images\0*.png;*.jpg;*.jpeg;*.gif;*.webp;*.bmp\0\0".encode_utf16().collect();
    let flags = OFN_EXPLORER | OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_HIDEREADONLY | OFN_NOCHANGEDIR;
    let mut ofn = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner,
        lpstrFilter: PCWSTR(filter.as_ptr()),
        lpstrFile: windows::core::PWSTR(buf.as_mut_ptr()),
        nMaxFile: CHARS as u32,
        lpstrTitle: if multiple { w!("Attach files") } else { w!("Publish file") },
        Flags: if multiple { flags | OFN_ALLOWMULTISELECT } else { flags },
        ..Default::default()
    };
    // SAFETY: the structure points at buffers that outlive the modal call.
    let picked = unsafe { GetOpenFileNameW(&mut ofn) }.as_bool();
    if picked {
        return Ok(buf);
    }
    // SAFETY: plain query.
    Err(unsafe { CommDlgExtendedError() } == FNERR_BUFFERTOOSMALL)
}
