//! Port of app/screen_new_session*.c and app/screen_new_session_internal.h: the dashboard's opening view, "Welcome
//! back", and the composer that starts a session, with its row of chips for the workspace, project, branch, provider,
//! model and effort.
//!
//! - `mod.rs`: screen_new_session.c (the layout, starting, the lifecycle, the saved prompts).
//! - `choices.rs`: screen_new_session_choices.c (what the chips offer, and their menus).
//! - `footer.rs`: screen_new_session_footer.c (the composer's text, voice, the chips and the box).

mod choices;
mod footer;

use super::conversation::{self, ComposerHooks, create_composer, focus_control, is_window, set_text, control_text};
use super::{Cx, HeaderInfo, Screen, ScreenKind, ScreenRef, WeakScreen};
use crate::app;
use crate::attach_list::AttachList;
use crate::canvas::{Canvas, text_width};
use crate::doc::{ButtonStyle, Doc, Item};
use crate::saved_prompts::{PromptOwner, PromptPicker};
use crate::store::{self, Request, Slot, with_store};
use crate::theme::{DT_CENTER, DT_LEFT, DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK, FontId, px, theme};
use crate::voice::{VoiceNote, VoiceState};
use briareus_core::json::Json;
use briareus_core::models::{Project, RuntimeCatalog, RuntimeChoice, Session, projects_parse, sessions_parse};
use briareus_core::saved_prompt::saved_prompt_insert;
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::UI::WindowsAndMessaging::{DestroyWindow, KillTimer, SW_HIDE, SW_SHOW, ShowWindow};

pub const KIND: ScreenKind = ScreenKind::NewSession;

pub const ID_COMPOSER: i32 = 401;
pub const TIMER_VOICE: usize = 3;
const ACT_CHECK_START: i32 = 1000;
const ACT_OPEN_RECENT: i32 = 1001;

pub const CHIP_WORKSPACE: usize = 0;
pub const CHIP_PROJECT: usize = 1;
pub const CHIP_BRANCH: usize = 2;
pub const CHIP_PROVIDER: usize = 3;
pub const CHIP_MODEL: usize = 4;
pub const CHIP_EFFORT: usize = 5;
pub const CHIP_COUNT: usize = 6;

/// Where the session works (C `WorkspaceMode`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkspaceMode {
    Worktree = 1,
    Local = 2,
    Orchestrator = 3,
}

/// The opening view (C `NewSessionScreen`).
pub struct NewSessionScreen {
    pub projects: Vec<Project>,
    pub chosen: usize,
    /// The repo of the project the screen was opened for; `None`: none in particular.
    pub asked: Option<String>,
    pub catalog: Option<RuntimeCatalog>,
    /// The pick; none starts on the project default.
    pub runtime: Option<RuntimeChoice>,
    /// The pick came from the chips rather than from the last pick or the first available provider.
    pub hand_picked: bool,
    pub branches: Vec<String>,
    pub default_branch: Option<String>,
    /// `None`: a new branch off the default.
    pub branch: Option<String>,
    pub workspace: WorkspaceMode,
    req_runtimes: Slot,
    req_branches: Slot,
    pub req_start: Slot,
    req_projects: Slot,
    req_check: Slot,
    recent_starts: Option<Vec<Session>>,
    /// The arguments of the start under way, as the C kept them on its request.
    pub start_args: Option<Json>,
    pub busy: bool,
    pub uncertain: bool,
    pub error: Option<String>,
    pub composer: Option<HWND>,
    pub composer_lines: i32,
    pub composer_rc: RECT,
    pub focused: bool,
    pub voice: Option<VoiceNote>,
    pub files: AttachList,
    pub prompts: Option<PromptPicker>,
    pub window_shown: bool,
    // The footer's hit rects, from the last paint.
    pub chip_rc: [RECT; CHIP_COUNT],
    pub mic_rc: RECT,
    pub send_rc: RECT,
    pub box_rc: RECT,
    pub attach_rc: RECT,
    pub prompts_rc: RECT,
    me: WeakScreen,
}

/// Opened before the sidebar has its list: what was saved serves until the server answers.
fn saved_projects() -> Vec<Project> {
    with_store(|s| s.cache.clone()).and_then(|c| c.value("projects")).and_then(|v| projects_parse(&v)).unwrap_or_default()
}

/// C `new_session_screen_new`.
pub fn new(project: Option<&Project>, projects: &[Project]) -> ScreenRef {
    let mut list = projects.to_vec();
    let mut chosen = 0;
    if let Some(p) = project {
        if let Some(i) = projects.iter().rposition(|x| x.repo == p.repo) {
            chosen = i;
        }
        if projects.is_empty() {
            list.push(p.clone());
        }
    }
    if list.is_empty() {
        list = saved_projects();
    }
    let s = NewSessionScreen {
        projects: list,
        chosen,
        asked: project.map(|p| p.repo.clone()),
        catalog: None,
        runtime: None,
        hand_picked: false,
        branches: Vec::new(),
        default_branch: None,
        branch: None,
        workspace: WorkspaceMode::Worktree,
        req_runtimes: None,
        req_branches: None,
        req_start: None,
        req_projects: None,
        req_check: None,
        recent_starts: None,
        start_args: None,
        busy: false,
        uncertain: false,
        error: None,
        composer: None,
        composer_lines: 1,
        composer_rc: RECT::default(),
        focused: false,
        voice: None,
        files: AttachList::new(WeakScreen::default(), "start_session"),
        prompts: None,
        window_shown: false,
        chip_rc: Default::default(),
        mic_rc: RECT::default(),
        send_rc: RECT::default(),
        box_rc: RECT::default(),
        attach_rc: RECT::default(),
        prompts_rc: RECT::default(),
        me: WeakScreen::default(),
    };
    let screen = ScreenRef::new(Some("new-session"), s);
    screen.with_as(|s: &mut NewSessionScreen, cx| s.init(cx));
    screen
}

/// The new session as the picker's owner.
fn as_owner(s: &mut dyn Screen) -> Option<&mut dyn PromptOwner> {
    s.as_any_mut().downcast_mut::<NewSessionScreen>().map(|s| s as &mut dyn PromptOwner)
}

impl PromptOwner for NewSessionScreen {
    fn prompt_current(&self, repo: Option<&str>, _identity: &str) -> bool {
        !self.busy && is_window(self.composer) && self.prompt_repo().as_deref() == repo
    }
    fn prompt_draft(&self) -> String {
        self.composer_text()
    }
    fn prompt_insert(&mut self, body: &str) {
        let joined = saved_prompt_insert(Some(&self.composer_text()), Some(body));
        set_text(self.composer, &joined);
        if let Some(p) = self.me.upgrade().and_then(|s| s.pane()) {
            p.footer_changed();
        }
        focus_control(self.composer);
    }
}

impl NewSessionScreen {
    fn init(&mut self, cx: &Cx) {
        self.me = cx.screen().downgrade();
        self.files = AttachList::new(self.me.clone(), "start_session");
        let repo = self.project().map(|p| p.repo.clone());
        self.files.scope(repo.as_deref());
        if store::can_transcribe() {
            let weak = self.me.clone();
            self.voice = Some(VoiceNote::new(move || {
                if let Some(s) = weak.upgrade() {
                    s.call(|s, cx| {
                        if let Some(s) = s.as_any_mut().downcast_mut::<NewSessionScreen>() {
                            s.voice_changed(cx);
                        }
                    });
                }
            }));
        }
    }

    /// C `screen_new_session_project`.
    pub fn project(&self) -> Option<&Project> {
        if self.projects.is_empty() {
            return None;
        }
        self.projects.get(if self.chosen < self.projects.len() { self.chosen } else { 0 })
    }

    fn prompt_repo(&self) -> Option<String> {
        self.project().map(|p| p.repo.clone())
    }

    /// The branch chip's "no pick" row: a worktree branches off the default, the local checkout stays on what it has
    /// out (C `screen_new_session_no_branch_label`).
    pub fn no_branch_label(&self) -> String {
        if self.workspace == WorkspaceMode::Local {
            "Current branch".to_string()
        } else {
            format!("New branch off {}", self.default_branch.as_deref().unwrap_or("main"))
        }
    }

    pub fn composer_text(&self) -> String {
        control_text(self.composer)
    }
    pub fn set_composer_text(&mut self, cx: &Cx, text: &str) {
        set_text(self.composer, text);
        if let Some(p) = cx.pane() {
            p.footer_changed();
        }
    }
    pub fn composer_empty(&self) -> bool {
        self.composer_text().trim().is_empty()
    }

    /// A session starts on a prompt, on files, or on both; never while a file is still uploading
    /// (C `screen_new_session_can_start`).
    pub fn can_start(&self) -> bool {
        !self.busy && !self.uncertain && self.project().is_some() && (!self.composer_empty() || self.files.count() > 0) && !self.files.uploading()
    }

    // MARK: - Starting

    fn start_done(&mut self, cx: &Cx, req: Request) {
        self.busy = false;
        self.req_start = None;
        let started = if req.ok { req.result.as_ref().and_then(|r| Session::parse(r.get("session"))) } else { None };
        if let Some(started) = started {
            self.set_composer_text(cx, "");
            self.files.sent(req.args.get("attachments"));
            app::show_detail(conversation::new(&started));
            return;
        }
        self.error = Some(req.error_or_unexpected());
        if req.ok || req.outcome_unknown() {
            self.uncertain = true;
        }
        cx.relayout();
        if let Some(p) = cx.pane() {
            p.footer_changed();
        }
    }

    /// C `screen_new_session_start`.
    pub fn start(&mut self, cx: &Cx) {
        if !self.can_start() || !store::supports("start_session") {
            return;
        }
        let Some(p) = self.project().cloned() else { return };
        let mut args = Json::object();
        args.set_str("repo", Some(&p.repo));
        if !self.composer_empty() {
            args.set_str("prompt", Some(&self.composer_text()));
        }
        if let Some(ids) = self.files.ids() {
            args.set("attachments", ids);
        }
        if self.workspace == WorkspaceMode::Orchestrator {
            args.set_bool("orchestrator", true);
        } else {
            if let Some(branch) = &self.branch {
                args.set_str("branch", Some(branch));
            }
            if self.workspace == WorkspaceMode::Local {
                args.set_bool("local", true);
            }
        }
        if let Some(rt) = &self.runtime {
            args.merge(&rt.arguments());
        }
        self.busy = true;
        self.error = None;
        self.start_args = Some(args.clone());
        self.recent_starts = None;
        cx.relayout();
        let done = cx.deliver(|s: &mut NewSessionScreen, cx: &Cx, req: Request| s.start_done(cx, req));
        self.req_start = Some(store::call("start_session", args, 0, done));
        if let Some(p) = cx.pane() {
            p.footer_changed();
        }
    }

    fn check_start(&mut self, cx: &Cx) {
        if !self.uncertain || store::is_pending(&self.req_check) || !store::supports("sessions") {
            return;
        }
        let Some(repo) = self.start_args.as_ref().and_then(|args| args.get("repo").dup_nonempty()) else { return };
        let done = cx.deliver(move |s: &mut NewSessionScreen, cx: &Cx, req: Request| {
            s.req_check = None;
            if let Some(mut sessions) = req.result.as_ref().filter(|_| req.ok).and_then(sessions_parse) {
                sessions.retain(|session| session.repo() == Some(repo.as_str()));
                sessions.sort_by(|a, b| b.raw.get("createdAt").str().cmp(&a.raw.get("createdAt").str()));
                sessions.truncate(5);
                s.recent_starts = Some(sessions);
                s.uncertain = false;
                s.error = None;
            } else {
                s.error = Some(req.error_or_unexpected());
            }
            cx.relayout();
            if let Some(pane) = cx.pane() {
                pane.footer_changed();
            }
        });
        self.req_check = Some(store::call("sessions", Json::object(), 0, done));
        cx.relayout();
    }

    fn projects_done(&mut self, cx: &Cx, req: Request) {
        self.req_projects = None;
        let Some(items) = req.result.as_ref().filter(|_| req.ok).and_then(projects_parse) else { return };
        // The project already picked stays picked.
        let keep = self.project().map(|p| p.repo.clone()).or_else(|| self.asked.clone()).unwrap_or_default();
        let chosen = items.iter().rposition(|p| p.repo == keep).unwrap_or(0);
        self.projects = items;
        self.chosen = chosen;
        self.load_choices(cx);
        cx.relayout();
        if let Some(p) = cx.pane() {
            p.footer_changed();
        }
    }

    /// C `screen_new_session_sync_prompts`.
    pub fn sync_prompts(&mut self, _cx: &Cx) {
        if !self.window_shown || !store::connected() {
            return;
        }
        let repo = self.prompt_repo();
        if self.prompts.as_ref().is_some_and(|p| p.bound_to(repo.as_deref())) {
            return;
        }
        if let Some(p) = self.prompts.take() {
            p.free();
        }
        let Some(me) = self.me.upgrade() else { return };
        let p = PromptPicker::new(&me, as_owner, repo.as_deref(), "new-session");
        p.visible(true);
        self.prompts = Some(p);
    }

    fn create_composer(&mut self, parent: HWND) {
        let hooks = ComposerHooks {
            screen: self.me.clone(),
            files: self.files.clone(),
            enter: |s, cx| {
                if let Some(s) = s.as_any_mut().downcast_mut::<NewSessionScreen>() {
                    s.start(cx);
                }
            },
            focus: |s, cx, gained| {
                if let Some(s) = s.as_any_mut().downcast_mut::<NewSessionScreen>() {
                    s.focused = gained;
                }
                if let Some(p) = cx.pane() {
                    p.footer_changed();
                }
            },
        };
        self.composer = create_composer(parent, ID_COMPOSER, "Describe what to build\u{2026}", hooks);
    }
}

impl Screen for NewSessionScreen {
    fn destroy(&mut self, cx: &Cx) {
        self.req_runtimes = None;
        self.req_branches = None;
        self.req_start = None;
        self.req_projects = None;
        self.req_check = None;
        if let Some(hwnd) = cx.hwnd() {
            // SAFETY: the pane's own timer.
            unsafe {
                let _ = KillTimer(Some(hwnd), TIMER_VOICE);
            }
        }
        self.voice = None;
        if let Some(p) = self.prompts.take() {
            p.free();
        }
        self.files.free();
        if let Some(c) = self.composer.take() {
            // SAFETY: the control this screen made.
            unsafe {
                let _ = DestroyWindow(c);
            }
        }
    }

    fn layout(&mut self, cx: &Cx, doc: &mut Doc) {
        let t = theme();
        let w = doc.width;
        let rc = cx.pane().map(|p| p.content_rect()).unwrap_or_default();
        // `#welcome`: `mx-auto mt-[14vh] max-w-[640px] text-center`.
        let col = w.min(px(640));
        let x = (w - col) / 2;
        doc.space((rc.bottom - rc.top) * 14 / 100);
        doc.text(x, col, "Welcome back", FontId::LargeTitle, t.ink, DT_CENTER | DT_SINGLELINE);
        doc.space(px(6));
        let title = self.project().map(|p| p.title().to_string());
        let (before, name, after) = match self.workspace {
            WorkspaceMode::Orchestrator => ("Start an orchestrator for ", title.unwrap_or_else(|| "the project".into()), " to plan and coordinate worker sessions."),
            WorkspaceMode::Local => ("Start a session in ", title.unwrap_or_else(|| "the project".into()), "'s own local checkout and database."),
            WorkspaceMode::Worktree => ("Start a session in a fresh ", title.unwrap_or_else(|| "project".into()), " checkout with its own database."),
        };
        let total = text_width(before, FontId::Body) + text_width(&name, FontId::Body) + text_width(after, FontId::Body);
        let text = format!("{before}{name}{after}");
        let (b, n, a) = (before.to_string(), name, after.to_string());
        let paint = move |_: &Doc, _: &Item, cv: &mut Canvas, rc: &RECT| {
            let t = theme();
            let (bw, nw, aw) = (text_width(&b, FontId::Body), text_width(&n, FontId::Body), text_width(&a, FontId::Body));
            let (w, lh) = (rc.right - rc.left, px(24));
            let flags = DT_LEFT | DT_VCENTER | DT_SINGLELINE;
            if bw + nw + aw <= w {
                let x = rc.left + (w - bw - nw - aw) / 2;
                cv.draw_text(&b, &mut RECT { left: x, top: rc.top, right: x + bw, bottom: rc.top + lh }, FontId::Body, t.muted, flags);
                cv.draw_text(&n, &mut RECT { left: x + bw, top: rc.top, right: x + bw + nw, bottom: rc.top + lh }, FontId::Body, t.accent, flags);
                cv.draw_text(&a, &mut RECT { left: x + bw + nw, top: rc.top, right: x + bw + nw + aw, bottom: rc.top + lh }, FontId::Body, t.muted, flags);
            } else {
                let x = (rc.left + (w - bw - nw) / 2).max(rc.left);
                cv.draw_text(&b, &mut RECT { left: x, top: rc.top, right: x + bw, bottom: rc.top + lh }, FontId::Body, t.muted, flags);
                cv.draw_text(&n, &mut RECT { left: x + bw, top: rc.top, right: x + bw + nw, bottom: rc.top + lh }, FontId::Body, t.accent, flags);
                cv.draw_text(&a, &mut RECT { left: rc.left, top: rc.top + lh, right: rc.right, bottom: rc.top + lh * 2 }, FontId::Body, t.muted, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            }
        };
        let i = doc.custom(x, col, if total <= col { px(24) } else { px(48) }, Box::new(paint), 0, 0);
        if let Some(item) = doc.item_mut(i) {
            item.text = Some(text);
        }
        doc.text(x, col, "Pick a provider and model below, then describe what to build.", FontId::Body, t.muted, DT_CENTER | DT_WORDBREAK);
        if self.uncertain {
            doc.space(px(16));
            doc.notice(x, col, "The session may have started. Refresh the project’s conversations before trying again.");
            let pending = store::is_pending(&self.req_check);
            let label = if pending { "Checking conversations…" } else { "Refresh and check outcome" };
            doc.button(x, 0, label, ButtonStyle::Bordered, ACT_CHECK_START, 0, !pending && store::supports("sessions"));
        }
        if let Some(sessions) = &self.recent_starts {
            doc.space(px(16));
            let text = if sessions.is_empty() { "The project has no conversations." } else { "Check the project’s recent conversations before trying again." };
            doc.text(x, col, text, FontId::Footnote, t.muted, DT_WORDBREAK);
            for (i, session) in sessions.iter().enumerate() {
                doc.button(x, col, session.display_title(), ButtonStyle::Bordered, ACT_OPEN_RECENT, i as isize, true);
            }
        }
        if self.projects.is_empty() {
            doc.space(px(16));
            doc.text(x, col, "No projects yet, so there is nothing to build. Add one in Settings \u{2192} Projects.", FontId::Footnote, t.muted, DT_CENTER | DT_WORDBREAK);
        }
    }

    fn action(&mut self, cx: &Cx, action: i32, arg: isize, _pt: POINT) {
        match action {
            ACT_CHECK_START => self.check_start(cx),
            ACT_OPEN_RECENT => {
                if let Some(session) = self.recent_starts.as_ref().and_then(|sessions| sessions.get(arg as usize)) {
                    app::show_detail(conversation::new(session));
                }
            }
            _ => {}
        }
    }

    fn refresh(&mut self, cx: &Cx) {
        self.check_start(cx);
    }

    // Reconnecting should leave the outcome check for the person who started the session.
    fn connection_changed(&mut self, _cx: &Cx, _offline: bool) {}

    fn header(&mut self, _cx: &Cx, _info: &mut HeaderInfo) {}

    fn timer(&mut self, cx: &Cx, id: usize) {
        if id == TIMER_VOICE {
            if let Some(v) = &self.voice {
                v.tick();
            }
            if let Some(p) = cx.pane() {
                p.footer_changed();
            }
        }
    }

    fn footer_height(&mut self, _cx: &Cx, width: i32) -> i32 {
        self.footer_height_for(width)
    }
    fn footer_layout(&mut self, cx: &Cx, rc: &RECT) {
        self.footer_layout_at(cx, rc);
    }
    fn footer_paint(&mut self, _cx: &Cx, cv: &mut Canvas, rc: &RECT) {
        self.footer_paint_at(Some(cv), rc);
    }
    fn footer_click(&mut self, cx: &Cx, pt: POINT) {
        self.footer_click_at(cx, pt);
    }
    fn command(&mut self, cx: &Cx, id: i32, code: i32, control: HWND) {
        self.command_at(cx, id, code, control);
    }

    fn visible(&mut self, cx: &Cx, shown: bool) {
        if shown {
            if self.composer.is_none()
                && let Some(hwnd) = cx.hwnd()
            {
                self.create_composer(hwnd);
            }
            if let Some(c) = self.composer {
                // SAFETY: this screen's control.
                unsafe {
                    let _ = ShowWindow(c, SW_SHOW);
                }
            }
            if self.projects.is_empty() && !store::is_pending(&self.req_projects) {
                let done = cx.deliver(|s: &mut NewSessionScreen, cx: &Cx, req: Request| s.projects_done(cx, req));
                self.req_projects = Some(store::call("projects", Json::object(), 0, done));
            }
            if !self.projects.is_empty() && self.catalog.is_none() && !store::is_pending(&self.req_runtimes) {
                self.load_choices(cx);
            }
        } else {
            if let Some(c) = self.composer {
                // SAFETY: this screen's control.
                unsafe {
                    let _ = ShowWindow(c, SW_HIDE);
                }
            }
            if let Some(hwnd) = cx.hwnd() {
                // SAFETY: the pane's own timer.
                unsafe {
                    let _ = KillTimer(Some(hwnd), TIMER_VOICE);
                }
            }
            if let Some(v) = &self.voice {
                v.drop_note();
            }
        }
    }

    fn window_visible(&mut self, cx: &Cx, shown: bool) {
        self.window_shown = shown;
        if let Some(p) = &self.prompts {
            p.visible(shown);
        }
        self.sync_prompts(cx);
    }

    fn activated(&mut self, _cx: &Cx, active: bool) {
        if !active
            && let Some(v) = &self.voice
            && v.state() == VoiceState::Recording
        {
            v.stop();
        }
    }

    /// ＋ New session again while this one shows: it moves to the project the sidebar has open, the prompt kept.
    fn adopt(&mut self, cx: &Cx, fresh: &mut dyn Screen) {
        let Some(fresh) = fresh.as_any_mut().downcast_mut::<NewSessionScreen>() else { return };
        let Some(asked) = fresh.asked.clone() else { return };
        if self.busy || (self.uncertain && store::supports("sessions")) {
            return;
        }
        self.asked = Some(asked.clone());
        if self.project().is_some_and(|p| p.repo == asked) {
            return;
        }
        let i = match self.projects.iter().position(|p| p.repo == asked) {
            Some(i) => i,
            None => {
                let Some(wanted) = fresh.project().filter(|p| p.repo == asked).cloned() else { return };
                self.projects.push(wanted);
                self.projects.len() - 1
            }
        };
        self.chosen = i;
        self.error = None;
        self.uncertain = false;
        self.load_choices(cx);
        cx.relayout();
        if let Some(p) = cx.pane() {
            p.footer_changed();
        }
    }
}
