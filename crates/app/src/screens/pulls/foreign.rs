//! Minimal private stand-ins for the components other wave-3 families own, as screens.h declares them, so the board
//! and the pull request screen can host them before they are ported. Each is offered nowhere and draws nothing; the
//! hosts call them exactly where the C calls the real ones.
//!
//! TODO(wave3): project (crate::project::{ssh, sftp, run, db, forge, board, files}, crate::screens::files for
//! PullFiles, app/webview.c for WebView, app/project_run_address.c for RunAddress) and remote (project_ssh,
//! project_sftp). Replace each stub with the real module once it lands.

#![allow(dead_code)]

use crate::doc::Doc;
use crate::screens::{DragPhase, HeaderInfo, WeakScreen};
use briareus_core::board::{IssueSummary, PullSummary};
use briareus_core::models::Project;
use windows::Win32::Foundation::{HWND, POINT, RECT};

macro_rules! tab_stub {
    ($name:ident, $doc:literal) => {
        #[doc = $doc]
        #[derive(Default)]
        pub(crate) struct $name;
        impl $name {
            pub fn new(_repo: &str, _host: WeakScreen, _action_base: i32) -> Self {
                $name
            }
            pub fn load(&mut self) {}
            pub fn refresh(&mut self) {}
            pub fn layout(&mut self, _doc: &mut Doc, _w: i32) {}
            pub fn header(&mut self, _info: &mut HeaderInfo) {}
            pub fn place(&mut self, _content: Option<&RECT>, _scroll_y: i32, _shown: bool) {}
            pub fn action(&mut self, _action: i32, _arg: isize, _pt: POINT) -> bool {
                false
            }
        }
    };
}

tab_stub!(ProjectSsh, "TODO(wave3): remote (C `ProjectSsh`, project_ssh*.c).");
tab_stub!(ProjectSftp, "TODO(wave3): remote (C `ProjectSftp`, project_sftp*.c).");
tab_stub!(ProjectDb, "TODO(wave3): project (C `ProjectDb`, project_db*.c).");
tab_stub!(ProjectForge, "TODO(wave3): project (C `ProjectForge`, project_forge*.c).");

/// C `project_ssh_offered`. TODO(wave3): remote.
pub(crate) fn project_ssh_offered() -> bool {
    false
}
/// C `project_sftp_offered`. TODO(wave3): remote.
pub(crate) fn project_sftp_offered() -> bool {
    false
}
/// C `project_db_offered`. TODO(wave3): project.
pub(crate) fn project_db_offered() -> bool {
    false
}
/// C `project_forge_offered`. TODO(wave3): project.
pub(crate) fn project_forge_offered() -> bool {
    false
}
/// C `project_run_offered`. TODO(wave3): project.
pub(crate) fn project_run_offered() -> bool {
    false
}
/// C `project_files_offered`. TODO(wave3): project.
pub(crate) fn project_files_offered() -> bool {
    crate::project::files::offered()
}
/// C `board_tab_offered`. TODO(wave3): project.
pub(crate) fn board_tab_offered(_project: &Project) -> bool {
    false
}
/// C `project_ssh_session_count`. TODO(wave3): remote.
pub(crate) fn project_ssh_session_count(_repo: &str) -> usize {
    0
}
/// C `project_sftp_session_count`. TODO(wave3): remote.
pub(crate) fn project_sftp_session_count(_repo: &str) -> usize {
    0
}

impl ProjectSftp {
    pub fn context(&mut self, _action: i32, _arg: isize, _pt: POINT) -> bool {
        false
    }
}
impl ProjectForge {
    pub fn command(&mut self, _id: i32, _code: i32) -> bool {
        false
    }
    pub fn key(&mut self, _vk: u32, _ctrl: bool) -> bool {
        false
    }
    pub fn can_leave(&mut self) -> bool {
        true
    }
}

/// TODO(wave3): project (C `ProjectRun`, project_run*.c).
#[derive(Default)]
pub(crate) struct ProjectRun;
impl ProjectRun {
    pub fn new(_repo: &str, _host: WeakScreen, _action_base: i32, _timer: usize) -> Self {
        ProjectRun
    }
    pub fn open(&mut self) {}
    pub fn layout(&mut self, _doc: &mut Doc, _w: i32) {}
    pub fn header(&mut self, _info: &mut HeaderInfo) {}
    pub fn place(&mut self, _content: Option<&RECT>, _scroll_y: i32, _shown: bool) {}
    pub fn refresh(&mut self) {}
    pub fn timer(&mut self, _id: usize) -> bool {
        false
    }
    pub fn action(&mut self, _action: i32, _arg: isize, _pt: POINT) -> bool {
        false
    }
}

/// TODO(wave3): project (C `BoardTab`, project_board*.c).
#[derive(Default)]
pub(crate) struct BoardTab;
impl BoardTab {
    pub fn new(_project: &Project, _host: WeakScreen, _action_base: i32) -> Self {
        BoardTab
    }
    pub fn open(&mut self) {}
    pub fn set_pulls(&mut self, _issues: &[IssueSummary], _pulls: &[PullSummary]) {}
    pub fn refresh(&mut self) {}
    pub fn layout(&mut self, _doc: &mut Doc, _w: i32) {}
    pub fn header(&mut self, _info: &mut HeaderInfo) {}
    pub fn action(&mut self, _action: i32, _arg: isize, _pt: POINT) -> bool {
        false
    }
    pub fn drag(&mut self, _action: i32, _arg: isize, _pt: POINT, _phase: DragPhase) {}
}

/// TODO(wave3): project (C `ProjectFiles`, project_files*.c).
#[derive(Default)]
pub(crate) struct ProjectFiles;
impl ProjectFiles {
    pub fn new(_repo: &str, _host: WeakScreen, _action_base: i32, _timer: usize) -> Self {
        ProjectFiles
    }
    pub fn open(&mut self) {}
    pub fn refresh(&mut self) {}
    pub fn layout(&mut self, _doc: &mut Doc, _w: i32) {}
    pub fn header(&mut self, _info: &mut HeaderInfo) {}
    pub fn place(&mut self, _content: Option<&RECT>, _scroll_y: i32, _shown: bool) {}
    pub fn action(&mut self, _action: i32, _arg: isize, _pt: POINT) -> bool {
        false
    }
    pub fn context(&mut self, _action: i32, _arg: isize, _pt: POINT) -> bool {
        false
    }
    pub fn command(&mut self, _id: i32, _code: i32) -> bool {
        false
    }
    pub fn key(&mut self, _vk: u32, _ctrl: bool, _shift: bool) -> bool {
        false
    }
    pub fn timer(&mut self, _id: usize) -> bool {
        false
    }
}

/// The Files changed tab's actions (C `PULL_FILES_ACTIONS`).
pub(crate) const PULL_FILES_ACTIONS: i32 = 8;

/// TODO(wave3): project (C `PullFiles`, screen_files*.c): a pull request's changed files laid out inside a host.
#[derive(Default)]
pub(crate) struct PullFiles {
    started: bool,
}
impl PullFiles {
    pub fn new(_project: &Project, _number: i32, _host: WeakScreen, _action_base: i32, _page_timer: usize) -> Self {
        PullFiles::default()
    }
    pub fn load(&mut self) {
        self.started = true;
    }
    pub fn cancel(&mut self) {}
    pub fn refresh(&mut self) {
        self.started = true;
    }
    pub fn started(&self) -> bool {
        self.started
    }
    pub fn layout(&mut self, _doc: &mut Doc, _x: i32, _w: i32) {}
    pub fn action(&mut self, _action: i32, _arg: isize) -> bool {
        false
    }
    pub fn timer(&mut self, _id: usize) -> bool {
        false
    }
}

/// C `pull_files_screen_new`. TODO(wave3): project.
pub(crate) fn pull_files_screen_new(_project: &Project, _number: i32) -> crate::screens::ScreenRef {
    crate::screens::placeholder(crate::screens::ScreenKind::Files, None)
}

/// The access a preview host asks for (C `WebViewAccess`).
#[derive(Clone, Debug, Default)]
pub(crate) struct WebViewAccess {
    pub client_id: Option<String>,
    pub client_secret: Option<String>,
    pub host_suffix: Option<String>,
}

/// TODO(wave3): project (C `WebView`, app/webview.c): an embedded browser. Never created here: `create` answers `None`,
/// as it does where WebView2 is missing.
pub(crate) struct WebView;
impl WebView {
    pub fn create(_parent: HWND, _access: Option<&WebViewAccess>, _changed: Option<std::rc::Rc<dyn Fn()>>) -> Option<WebView> {
        None
    }
    pub fn navigate(&mut self, _url: &str) {}
    pub fn reload(&mut self) {}
    pub fn back(&mut self) {}
    pub fn forward(&mut self) {}
    pub fn can_back(&self) -> bool {
        false
    }
    pub fn can_forward(&self) -> bool {
        false
    }
    pub fn url(&self) -> Option<String> {
        None
    }
    /// C `webview_ready`: the page is up.
    pub fn ready(&self) -> bool {
        false
    }
    /// C `webview_error`: why the browser or its page could not open.
    pub fn error(&self) -> Option<String> {
        None
    }
    /// C `webview_set_bounds` and `webview_show`: shown over `rc` (pane client coordinates), hidden for `None`.
    pub fn place(&mut self, _rc: Option<&RECT>) {}
}

/// The address bar's editable address (C `RunAddress`). TODO(wave3): project (project_run_address.c).
#[derive(Default)]
pub(crate) struct RunAddress {
    pub edit: Option<HWND>,
    pub rc: RECT,
    pub url: Option<String>,
    pub clipped: bool,
}

/// C `run_browser_bar`: back, forward, reload, the address and open in the browser; advances. TODO(wave3): project.
/// The stand-in lays the four buttons out with their tips and actions as the C does, and leaves the address field out.
pub(crate) fn run_browser_bar(doc: &mut Doc, w: i32, web: Option<&WebView>, url: Option<&str>, actions: [i32; 4], address: &mut RunAddress) {
    use crate::theme::{FontId, px, theme};
    let ready = web.is_some_and(WebView::ready);
    let page_url = web.and_then(WebView::url);
    let url = page_url.as_deref().or(url);
    let (nh, ib, gap, ny) = (px(32), px(28), px(2), doc.y);
    let by = ny + (nh - ib) / 2;
    let icon = |doc: &mut Doc, x: i32, glyph: char, tip: &str, action: i32, enabled: bool| {
        let keep = doc.y;
        doc.y = by;
        let paint: crate::doc::ItemPaint = Box::new(move |doc, item, cv, rc| {
            let t = theme();
            let hovered = enabled && doc.item_hovered(item);
            if hovered {
                cv.fill_round_rect(rc, px(6), t.raise, t.raise);
            }
            cv.draw_glyph(glyph, rc, FontId::IconSmall, if !enabled { t.line_strong } else if hovered { t.ink } else { t.muted });
        });
        let i = doc.custom(x, ib, ib, paint, if enabled { action } else { 0 }, 0);
        doc.items[i].hover_fill = false;
        doc.items[i].tip = Some(tip.to_string());
        doc.y = keep;
    };
    let can_back = ready && web.is_some_and(WebView::can_back);
    let can_forward = ready && web.is_some_and(WebView::can_forward);
    icon(doc, 0, '\u{E72B}', "Back", actions[0], can_back);
    icon(doc, ib + gap, '\u{E72A}', "Forward", actions[1], can_forward);
    icon(doc, 2 * (ib + gap), '\u{E72C}', "Reload the page", actions[2], ready);
    let (fx, fr) = (3 * (ib + gap) + px(6), w - ib - px(6));
    address.rc = RECT { left: fx + px(34), top: ny + px(6), right: fr - px(10), bottom: ny + nh - px(6) };
    icon(doc, w - ib, '\u{E8A7}', "Open in your browser", actions[3], url.is_some());
    doc.y = ny + nh + px(8);
}

/// C `run_address_place`. TODO(wave3): project.
pub(crate) fn run_address_place(_address: &mut RunAddress, _host: &crate::screens::Cx, _web: Option<&WebView>, _url: Option<&str>, _content: Option<&RECT>, _scroll_y: i32, _shown: bool) {}

/// C `run_address_free`. TODO(wave3): project.
pub(crate) fn run_address_free(address: &mut RunAddress) {
    *address = RunAddress::default();
}
