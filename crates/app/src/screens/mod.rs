//! The screen interface (port of the `ScreenVTable` in app/pane.h and the constructors in app/screens.h) and the
//! registry of screen kinds.
//!
//! A screen is a type implementing [`Screen`]; every callback is optional except `layout`. It is shared as a
//! [`ScreenRef`] (an `Rc`), which a [`Pane`] holds in its stack. Callbacks get `&mut self` and a [`Cx`]: the screen's
//! own handle, through which it reaches its pane (`cx.pane()`), relays itself out (`cx.relayout()`), and wraps
//! completions that must come back to it (`cx.deliver(..)`).
//!
//! Re-entrancy: a callback may navigate (`app::show_detail`, `pane.pop()`), which can remove the very screen that is
//! running. Removal never drops a running screen: the pane's `Rc` goes, the caller's clone keeps it alive until the
//! callback returns, and its `destroy` hook is deferred until then. Calls into a screen that is already running (a
//! completion arriving inside a modal dialog it opened) are queued with [`ScreenRef::call`] and run when it returns.
//!
//! Each C screen family has its module here (`screens/<kind>.rs`); until it is ported it is a [`placeholder`] that
//! draws its name. `Placeholder` is also the empty detail pane (C `placeholder_screen_new`, id "placeholder").

use crate::canvas::Canvas;
use crate::doc::Doc;
use crate::pane::{Pane, WeakPane};
use crate::theme::{DT_LEFT, DT_WORDBREAK, FontId, theme};
use std::any::Any;
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::UI::Controls::DRAWITEMSTRUCT;

pub mod browser;
pub mod ci;
pub mod conversation;
pub mod dashboard;
pub mod files;
pub mod findings;
pub mod home_assistant;
pub mod image;
pub mod mail;
pub mod mail_wake;
pub mod mcp_settings;
pub mod new_session;
pub mod pairing;
pub mod panel;
pub mod projects;
pub mod provider_settings;
pub mod pulls;
pub mod security;
pub mod server_resources;
pub mod settings;
pub mod ssh_servers;
pub mod status;
pub mod video;
pub mod web_app;
pub mod webhook;
pub(crate) mod preview;
pub(crate) mod preview_feedback;

// MARK: - Header

/// The most buttons a header shows, including the dock or detach button.
pub const HEADER_BUTTONS: usize = 10;

/// A header button: a glyph alone, or a labelled pill when `label` is set and the header has room for the labels.
/// `prominent` fills it with the accent, as the dashboard's `.btn-primary` (Save).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HeaderButton {
    pub glyph: char,
    pub action: i32,
    pub enabled: bool,
    pub tip: Option<String>,
    /// Empty for a glyph-only button.
    pub label: String,
    pub destructive: bool,
    pub prominent: bool,
}

/// What a screen's header shows; `Screen::header` fills it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HeaderInfo {
    pub title: String,
    pub subtitle: String,
    /// A status (as `theme_status_color` knows them) draws a dot before the subtitle; empty for none.
    pub status: String,
    /// At most [`HEADER_BUTTONS`]; the pane ignores the rest.
    pub buttons: Vec<HeaderButton>,
    /// The larger 20px title, as a project's header shows its name; the rest keep the dashboard's 15px.
    pub large: bool,
    /// A Segoe Fluent Icons glyph drawn muted before the title (a project's folder); '\0' for none.
    pub icon: char,
    /// When nonzero, a ✎ after the title fires this action (the dashboard's Edit session title).
    pub title_action: i32,
}

/// Where a carried item is: moving, let go, or put back by Escape or a new layout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DragPhase {
    Move,
    Drop,
    Cancel,
}

/// The vtable's flags.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScreenFlags {
    /// The screen may move, as it is, out of the main window into a window of its own and back.
    pub detachable: bool,
    /// Ctrl+F searches this screen's rendered document, including from child controls.
    pub searchable: bool,
    /// Also deliver visible(false/true) when the top screen's pane or window hides/reappears.
    pub effective_visibility: bool,
}

// MARK: - The trait

/// Lets a `&mut dyn Screen` be downcast to its concrete type. Implemented for every `'static` type.
pub trait AsAny: Any {
    fn as_any(&self) -> &dyn Any;
    fn as_any_mut(&mut self) -> &mut dyn Any;
}
impl<T: Any> AsAny for T {
    fn as_any(&self) -> &dyn Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

/// C `ScreenVTable`. Points (`pt`) are screen coordinates for menus unless noted; `content`/`rc` are pane client
/// coordinates. Defaults do nothing, as a NULL vtable slot did.
#[allow(unused_variables)]
pub trait Screen: AsAny {
    /// The vtable's flags; read once, when the screen is wrapped in a [`ScreenRef`].
    fn flags(&self) -> ScreenFlags {
        ScreenFlags::default()
    }
    /// Before the screen is dropped, with its pane still reachable: cancel requests (dropping their handles does),
    /// kill timers, destroy child controls. Rust's `Drop` frees the rest.
    fn destroy(&mut self, cx: &Cx) {}
    /// Composes the current view into `doc`, already begun at the content width.
    fn layout(&mut self, cx: &Cx, doc: &mut Doc);
    fn header(&mut self, cx: &Cx, info: &mut HeaderInfo) {}
    /// A click on an item or header button.
    fn action(&mut self, cx: &Cx, action: i32, arg: isize, pt: POINT) {}
    /// A right click on an item (`action` 0 off any item, with the item index as `arg` when there is one).
    fn context(&mut self, cx: &Cx, action: i32, arg: isize, pt: POINT) {}
    /// A timer the screen set on its pane's window (`SetTimer(pane.hwnd(), id, ..)`).
    fn timer(&mut self, cx: &Cx, id: usize) {}
    fn footer_height(&mut self, cx: &Cx, width: i32) -> i32 {
        0
    }
    fn footer_layout(&mut self, cx: &Cx, rc: &RECT) {}
    fn footer_paint(&mut self, cx: &Cx, cv: &mut Canvas, rc: &RECT) {}
    /// `pt` in pane client coordinates.
    fn footer_click(&mut self, cx: &Cx, pt: POINT) {}
    /// A press in the footer that starts a drag (a slider's): true takes the mouse, and `footer_drag` follows it.
    fn footer_press(&mut self, cx: &Cx, pt: POINT) -> bool {
        false
    }
    fn footer_drag(&mut self, cx: &Cx, pt: POINT) {}
    /// The wheel over the footer, in WHEEL_DELTA units: true when handled.
    fn footer_wheel(&mut self, cx: &Cx, pt: POINT, delta: i32) -> bool {
        false
    }
    /// Moves content child controls after a layout or scroll.
    fn place(&mut self, cx: &Cx, content: &RECT, scroll_y: i32) {}
    /// The screen is (or stops being) the pane's top: start or stop polling, show or hide controls.
    fn visible(&mut self, cx: &Cx, shown: bool) {}
    /// WM_COMMAND from a child control.
    fn command(&mut self, cx: &Cx, id: i32, code: i32, control: HWND) {}
    /// Paints an owner-drawn native child control; true when handled.
    fn draw_control(&mut self, cx: &Cx, item: &DRAWITEMSTRUCT) -> bool {
        false
    }
    /// A key press while the pane has focus; true when handled. `vk` is the virtual key.
    fn key(&mut self, cx: &Cx, vk: u32, ctrl: bool, shift: bool) -> bool {
        false
    }
    /// The header's back button or a back key: true when the screen left a view of its own instead.
    fn back(&mut self, cx: &Cx) -> bool {
        false
    }
    /// F5 or the refresh button: read everything again.
    fn refresh(&mut self, cx: &Cx) {}
    /// The paired server became unreachable or answered again.
    fn connection_changed(&mut self, cx: &Cx, offline: bool) {
        if !offline {
            self.refresh(cx);
        }
    }
    fn scrolled(&mut self, cx: &Cx, at_bottom: bool) {}
    /// The application came to the foreground or left it.
    fn activated(&mut self, cx: &Cx, active: bool) {}
    /// Another screen is about to replace this one: false keeps it (unsaved changes).
    fn can_leave(&mut self, cx: &Cx) -> bool {
        true
    }
    /// An item laid out with `drag` set, carried by the mouse; `pt` in content coordinates.
    fn drag(&mut self, cx: &Cx, action: i32, arg: isize, pt: POINT, phase: DragPhase) {}
    /// The detail pane keeps this screen over a fresh one with the same id: take what the fresh one asks for
    /// (`fresh.as_any_mut().downcast_mut::<Self>()`).
    fn adopt(&mut self, cx: &Cx, fresh: &mut dyn Screen) {}
    /// Effective pane/window visibility, separate from navigation initialization and cleanup.
    fn window_visible(&mut self, cx: &Cx, shown: bool) {}
    /// Enter and leave a presentation of a shared screen.
    fn enter_view(&mut self, cx: &Cx) {}
    fn leave_view(&mut self, cx: &Cx) {}
    fn destroy_view(&mut self, cx: &Cx) {}
}

// MARK: - Handles

type Deferred = Box<dyn FnOnce(&mut dyn Screen, &Cx)>;

pub struct ScreenCell {
    id: Option<String>,
    flags: ScreenFlags,
    pane: RefCell<Option<WeakPane>>,
    shared: Rc<SharedScreen>,
    view: Option<i32>,
    destroyed: Cell<bool>,
    /// The id given by [`ScreenRef::set_id`], once a screen shows something else (a form saved under its new id).
    renamed: RefCell<Option<String>>,
}

struct SharedScreen {
    screen: RefCell<Box<dyn Screen>>,
    deferred: RefCell<Vec<(ScreenRef, Deferred)>>,
    views: RefCell<Vec<Weak<ScreenCell>>>,
}

/// A shared screen (C `Screen *`). Clones are the same screen; equality is identity.
#[derive(Clone)]
pub struct ScreenRef(Rc<ScreenCell>);

/// A screen handle that does not keep it alive, for completions and callbacks.
#[derive(Clone, Default)]
pub struct WeakScreen(Weak<ScreenCell>);

impl PartialEq for ScreenRef {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}
impl Eq for ScreenRef {}
impl std::fmt::Debug for ScreenRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScreenRef").field("id", &self.0.id).finish_non_exhaustive()
    }
}

impl ScreenRef {
    /// Wraps a screen. `id` is what it shows ("conversation:<id>"), so a repeated choice is not reopened.
    pub fn new(id: Option<&str>, screen: impl Screen) -> ScreenRef {
        Self::from_box(id, Box::new(screen))
    }
    pub fn from_box(id: Option<&str>, screen: Box<dyn Screen>) -> ScreenRef {
        let flags = screen.flags();
        let shared = Rc::new(SharedScreen {
            screen: RefCell::new(screen),
            deferred: RefCell::new(Vec::new()),
            views: RefCell::new(Vec::new()),
        });
        Self::presentation(id, flags, shared, None)
    }
    fn presentation(id: Option<&str>, flags: ScreenFlags, shared: Rc<SharedScreen>, view: Option<i32>) -> Self {
        let result = Self(Rc::new(ScreenCell {
            id: id.map(str::to_string),
            flags,
            pane: RefCell::new(None),
            shared,
            view,
            destroyed: Cell::new(false),
            renamed: RefCell::new(None),
        }));
        result.0.shared.views.borrow_mut().push(Rc::downgrade(&result.0));
        result
    }
    /// A separate pane and identity backed by the same screen state and callback queue.
    pub(crate) fn share(&self, id: &str, view: Option<i32>) -> Self {
        Self::presentation(Some(id), self.flags(), self.0.shared.clone(), view)
    }
    pub(crate) fn view(&self) -> Option<i32> {
        self.0.view
    }
    pub(crate) fn presentations(&self) -> Vec<Self> {
        self.0.shared.views.borrow().iter().filter_map(Weak::upgrade).map(Self).filter(Self::is_live).collect()
    }
    /// Keep callbacks bound to the state when their original presentation closes.
    pub(crate) fn callback_screen(&self) -> impl Fn() -> Option<ScreenRef> + use<> {
        let weak = self.downgrade();
        let shared = Rc::downgrade(&self.0.shared);
        move || {
            weak.upgrade().or_else(|| {
                shared.upgrade()?.views.borrow().iter().filter_map(Weak::upgrade).map(ScreenRef).find(ScreenRef::is_live)
            })
        }
    }

    pub fn id(&self) -> Option<&str> {
        self.0.id.as_deref()
    }
    /// Whether the id is `id`.
    pub fn has_id(&self, id: &str) -> bool {
        match &*self.0.renamed.borrow() {
            Some(renamed) => renamed == id,
            None => self.0.id.as_deref() == Some(id),
        }
    }
    /// The screen now shows what `id` names (C `free(s->base.id); s->base.id = ..`, as a settings form does once a new
    /// row is saved): [`has_id`](Self::has_id) and [`current_id`](Self::current_id) follow it; `id()` keeps the id the
    /// screen was made with.
    pub fn set_id(&self, id: &str) {
        *self.0.renamed.borrow_mut() = Some(id.to_string());
    }
    /// The id the screen has now: the one [`set_id`](Self::set_id) gave, else the one it was made with.
    pub fn current_id(&self) -> Option<String> {
        self.0.renamed.borrow().clone().or_else(|| self.0.id.clone())
    }
    pub fn flags(&self) -> ScreenFlags {
        self.0.flags
    }
    /// The pane showing the screen, while one does.
    pub fn pane(&self) -> Option<Pane> {
        self.0.pane.borrow().as_ref().and_then(WeakPane::upgrade)
    }
    /// Set by the pane that pushes it (and by test fixtures, as `s->pane = pane` did).
    pub fn set_pane(&self, pane: Option<&Pane>) {
        *self.0.pane.borrow_mut() = pane.map(Pane::downgrade);
    }
    pub fn downgrade(&self) -> WeakScreen {
        WeakScreen(Rc::downgrade(&self.0))
    }
    /// False once `destroy` was asked for.
    pub fn is_live(&self) -> bool {
        !self.0.destroyed.get()
    }
    /// Whether a callback of this screen is running now.
    pub fn is_busy(&self) -> bool {
        self.0.shared.screen.try_borrow_mut().is_err()
    }

    /// Runs `f` on the screen now; `None` (and `f` not run) while one of its callbacks is already running.
    pub fn with<R>(&self, f: impl FnOnce(&mut dyn Screen, &Cx) -> R) -> Option<R> {
        let mut screen = self.0.shared.screen.try_borrow_mut().ok()?;
        let cx = Cx { screen: self.clone() };
        screen.enter_view(&cx);
        let result = f(&mut **screen, &cx);
        screen.leave_view(&cx);
        drop(screen);
        self.run_deferred();
        Some(result)
    }
    /// `with` for the concrete type; `None` when busy or of another type.
    pub fn with_as<S: Screen, R>(&self, f: impl FnOnce(&mut S, &Cx) -> R) -> Option<R> {
        self.with(|s, cx| s.as_any_mut().downcast_mut::<S>().map(|s| f(s, cx))).flatten()
    }
    /// Runs `f` now, or once the callback running now returns.
    pub fn call(&self, f: impl FnOnce(&mut dyn Screen, &Cx) + 'static) {
        if self.is_busy() {
            self.0.shared.deferred.borrow_mut().push((self.clone(), Box::new(f)));
        } else {
            self.with(f);
        }
    }
    fn run_deferred(&self) {
        loop {
            let (target, next) = {
                let mut queue = self.0.shared.deferred.borrow_mut();
                if queue.is_empty() {
                    return;
                }
                queue.remove(0)
            };
            let Ok(mut screen) = self.0.shared.screen.try_borrow_mut() else {
                self.0.shared.deferred.borrow_mut().insert(0, (target, next));
                return;
            };
            let cx = Cx { screen: target };
            screen.enter_view(&cx);
            next(&mut **screen, &cx);
            screen.leave_view(&cx);
        }
    }
    /// The pane drops the screen: `destroy` runs now or once the running callback returns, then the screen forgets its
    /// pane. The screen itself is freed when the last `ScreenRef` goes.
    pub fn destroy(&self) {
        if self.0.destroyed.replace(true) {
            return;
        }
        self.call(|s, cx| {
            s.destroy_view(cx);
            {
                let mut views = cx.screen.0.shared.views.borrow_mut();
                views.retain(|view| view.strong_count() > 0 && !view.ptr_eq(&Rc::downgrade(&cx.screen.0)));
            }
            if cx.screen.0.shared.views.borrow().is_empty() {
                s.destroy(cx);
            }
            cx.screen().set_pane(None);
        });
    }
}

impl WeakScreen {
    /// The screen, unless it was freed or destroyed.
    pub fn upgrade(&self) -> Option<ScreenRef> {
        self.0.upgrade().map(ScreenRef).filter(ScreenRef::is_live)
    }
}

/// A screen's context in its callbacks: its own handle.
pub struct Cx {
    screen: ScreenRef,
}

impl Cx {
    pub fn screen(&self) -> &ScreenRef {
        &self.screen
    }
    pub fn id(&self) -> Option<&str> {
        self.screen.id()
    }
    pub fn pane(&self) -> Option<Pane> {
        self.screen.pane()
    }
    /// The pane's window, for timers and child controls.
    pub fn hwnd(&self) -> Option<HWND> {
        self.pane().map(|p| p.hwnd())
    }
    /// `pane_relayout(s->pane)`, when the screen is in a pane.
    pub fn relayout(&self) {
        for screen in self.screen.presentations() {
            if let Some(p) = screen.pane() {
                p.relayout();
            }
        }
    }
    /// `pane_header_changed(s->pane)`.
    pub fn header_changed(&self) {
        for screen in self.screen.presentations() {
            if let Some(p) = screen.pane() {
                p.header_changed();
            }
        }
    }
    /// A completion that comes back to this screen as `f(screen, cx, value)`: skipped once the screen was destroyed,
    /// queued while one of its callbacks runs. Pass it to `store::call`, `store::async_run`, dialogs' callbacks.
    pub fn deliver<S: Screen, T: 'static, F>(&self, f: F) -> impl FnOnce(T) + 'static + use<S, T, F>
    where
        F: FnOnce(&mut S, &Cx, T) + 'static,
    {
        let target = self.screen.callback_screen();
        move |value: T| {
            if let Some(screen) = target() {
                screen.call(move |s, cx| {
                    if (cx.screen().is_live() || !cx.screen().presentations().is_empty())
                        && let Some(s) = s.as_any_mut().downcast_mut::<S>()
                    {
                        f(s, cx, value);
                    }
                });
            }
        }
    }
}

// MARK: - Registry

/// Every screen family of the C app (`screen_<kind>*.c`), by its module here.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ScreenKind {
    Placeholder,
    Pairing,
    Projects,
    Browser,
    Ci,
    Conversation,
    Dashboard,
    Files,
    Findings,
    HomeAssistant,
    Image,
    Mail,
    MailWake,
    McpSettings,
    NewSession,
    Panel,
    ProviderSettings,
    Pulls,
    Security,
    ServerResources,
    Settings,
    SettingsForge,
    SettingsGithub,
    SettingsProject,
    SettingsSsh,
    SshServers,
    Status,
    Video,
    WebApp,
    Webhook,
}

impl ScreenKind {
    pub const ALL: [ScreenKind; 30] = [
        ScreenKind::Placeholder,
        ScreenKind::Pairing,
        ScreenKind::Projects,
        ScreenKind::Browser,
        ScreenKind::Ci,
        ScreenKind::Conversation,
        ScreenKind::Dashboard,
        ScreenKind::Files,
        ScreenKind::Findings,
        ScreenKind::HomeAssistant,
        ScreenKind::Image,
        ScreenKind::Mail,
        ScreenKind::MailWake,
        ScreenKind::McpSettings,
        ScreenKind::NewSession,
        ScreenKind::Panel,
        ScreenKind::ProviderSettings,
        ScreenKind::Pulls,
        ScreenKind::Security,
        ScreenKind::ServerResources,
        ScreenKind::Settings,
        ScreenKind::SettingsForge,
        ScreenKind::SettingsGithub,
        ScreenKind::SettingsProject,
        ScreenKind::SettingsSsh,
        ScreenKind::SshServers,
        ScreenKind::Status,
        ScreenKind::Video,
        ScreenKind::WebApp,
        ScreenKind::Webhook,
    ];
    /// The title a placeholder draws.
    pub fn title(self) -> &'static str {
        match self {
            ScreenKind::Placeholder => "Briareus",
            ScreenKind::Pairing => "Pairing",
            ScreenKind::Projects => "Projects",
            ScreenKind::Browser => "Browser",
            ScreenKind::Ci => "CI/CD",
            ScreenKind::Conversation => "Conversation",
            ScreenKind::Dashboard => "Dashboard",
            ScreenKind::Files => "Files",
            ScreenKind::Findings => "Findings",
            ScreenKind::HomeAssistant => "Smart home",
            ScreenKind::Image => "Image",
            ScreenKind::Mail => "Mail",
            ScreenKind::MailWake => "Mail wake",
            ScreenKind::McpSettings => "MCP settings",
            ScreenKind::NewSession => "New session",
            ScreenKind::Panel => "Pull request panel",
            ScreenKind::ProviderSettings => "Provider settings",
            ScreenKind::Pulls => "Pull requests",
            ScreenKind::Security => "Security",
            ScreenKind::ServerResources => "Server resources",
            ScreenKind::Settings => "Settings",
            ScreenKind::SettingsForge => "Forge settings",
            ScreenKind::SettingsGithub => "GitHub settings",
            ScreenKind::SettingsProject => "Project settings",
            ScreenKind::SettingsSsh => "SSH server settings",
            ScreenKind::SshServers => "SSH servers",
            ScreenKind::Status => "Status",
            ScreenKind::Video => "Video",
            ScreenKind::WebApp => "WhatsApp",
            ScreenKind::Webhook => "Webhook",
        }
    }
}

/// A screen not ported yet: its title in the header and its name on the page.
pub struct Placeholder {
    pub kind: ScreenKind,
}

impl Screen for Placeholder {
    fn layout(&mut self, _cx: &Cx, doc: &mut Doc) {
        if self.kind == ScreenKind::Placeholder {
            return;
        }
        let w = doc.width;
        doc.space(crate::theme::px(24));
        doc.text(0, w, self.kind.title(), FontId::Title3, theme().muted, DT_LEFT | DT_WORDBREAK);
    }
    fn header(&mut self, _cx: &Cx, info: &mut HeaderInfo) {
        if self.kind != ScreenKind::Placeholder {
            info.title = self.kind.title().to_string();
        }
    }
}

/// A placeholder screen of `kind`, with `id` (the kind's own id when `None`).
pub fn placeholder(kind: ScreenKind, id: Option<&str>) -> ScreenRef {
    let fallback = format!("{kind:?}").to_ascii_lowercase();
    ScreenRef::new(Some(id.unwrap_or(&fallback)), Placeholder { kind })
}

/// The empty detail pane (C `placeholder_screen_new`, id "placeholder").
pub fn placeholder_screen_new() -> ScreenRef {
    ScreenRef::new(Some("placeholder"), Placeholder { kind: ScreenKind::Placeholder })
}

/// The constructor of each kind with no arguments: what `app` and tests open. A form's row and defaults may be
/// absent, as in the C (a new row). The kinds whose C constructor needs a session, project, pull request or URL
/// (Browser, Conversation, Files, Image, MailWake, NewSession, Panel, Pulls, Video, Webhook) have no such
/// constructor and open as a placeholder of their kind; callers make them with their own `new(..)`.
pub fn open(kind: ScreenKind) -> ScreenRef {
    match kind {
        ScreenKind::Placeholder => placeholder_screen_new(),
        ScreenKind::Pairing => pairing::new(),
        ScreenKind::Projects => projects::new(),
        ScreenKind::Mail => mail::new(),
        ScreenKind::Settings => settings::new(),
        ScreenKind::SshServers => ssh_servers::new(),
        ScreenKind::HomeAssistant => home_assistant::new(),
        ScreenKind::ProviderSettings => provider_settings::new(None, None),
        ScreenKind::McpSettings => mcp_settings::new(None, None),
        ScreenKind::SettingsProject => settings::project::project_settings_screen_new(None, None),
        ScreenKind::SettingsGithub => settings::github::github_settings_screen_new(None, None),
        ScreenKind::SettingsSsh => settings::ssh::ssh_settings_screen_new(None, None),
        ScreenKind::SettingsForge => settings::forge::forge_settings_screen_new(None, None),
        ScreenKind::Security => security::new(),
        ScreenKind::ServerResources => server_resources::new(),
        ScreenKind::WebApp => web_app::new(web_app::WebApp::WhatsApp),
        ScreenKind::Ci => ci::new(),
        ScreenKind::Dashboard => dashboard::new(),
        ScreenKind::Findings => findings::new(),
        ScreenKind::Status => status::new(),
        other => placeholder(other, None),
    }
}
