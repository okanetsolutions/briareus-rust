//! Port of app/screen_settings_project.c: the project form (C `FormScreen`), its saving, cloning and deleting, and the
//! screen callbacks. Its fields live in `project_fields`, its edits in `project_controls`, its Code review tab in
//! `project_review` and its layout and header in `project_view`.

use super::internal::*;
use super::project_fields::{is_multiline, line_count};
use super::rows::project_row_form_id;
use super::{external, form_id, loading, row_id, set_g_tab, settings_select_id};
use crate::app;
use crate::doc::Doc;
use crate::screens::{Cx, HeaderInfo, Screen, ScreenRef};
use crate::store::{self, Request, Slot};
use briareus_core::json::Json;
use briareus_core::models::RuntimeCatalog;
use std::cell::Cell;
use std::rc::Rc;
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows::Win32::UI::WindowsAndMessaging::{DestroyWindow, SW_HIDE, ShowWindow};

pub(crate) const EN_SETFOCUS: i32 = 0x0100;
pub(crate) const EN_KILLFOCUS: i32 = 0x0200;
pub(crate) const EN_CHANGE: i32 = 0x0300;

// MARK: - The project's GitHub account

// TODO(wave3): project::github (app/project_github.c, owned by the `project` agent; crate::project::github is a
// placeholder). Only what the form calls, with the account's identity and access check left out: `layout` draws
// nothing and `load`/`check` ask nothing until the real component replaces this.
pub(crate) const ACT_PROJECT_GITHUB_CHECK: i32 = 1190;
pub(crate) const ACT_PROJECT_GITHUB_RELOAD: i32 = 1191;

/// The project's GitHub account diagnostics (C `ProjectGithub`), for `repo`.
#[derive(Debug, Default)]
pub(crate) struct ProjectGithub {
    pub(crate) repo: Option<String>,
}

impl ProjectGithub {
    /// C `project_github_init`.
    pub(crate) fn init(repo: Option<&str>) -> ProjectGithub {
        ProjectGithub { repo: repo.map(str::to_string) }
    }
    /// C `project_github_clear`: its requests are cancelled.
    pub(crate) fn clear(&mut self) {
        *self = ProjectGithub::default();
    }
    /// C `project_github_load`.
    pub(crate) fn load(&mut self, _cx: &Cx, _retry: bool) {}
    /// C `project_github_check`.
    pub(crate) fn check(&mut self, _cx: &Cx) {}
    /// C `project_github_layout`.
    pub(crate) fn layout(&mut self, _cx: &Cx, _doc: &mut Doc, _x: i32, _w: i32) {}
}

/// C `project_github_offered`.
pub(crate) fn project_github_offered() -> bool {
    external::project_github_offered()
}

// MARK: - The form

/// One project's settings (C `FormScreen`).
pub struct FormScreen {
    /// What the form was filled from: the saved row, the defaults, or a clone's values.
    pub(crate) row: Json,
    pub(crate) github: ProjectGithub,
    /// Project summaries from GET /projects have no admin settings or id.
    pub(crate) read_only: bool,
    /// 0 until the project is saved.
    pub(crate) id: i32,
    pub(crate) edits: [Option<HWND>; F_COUNT],
    /// Each edit's place in content coordinates, from the last layout.
    pub(crate) rects: [RECT; F_COUNT],
    /// Laid out in the last layout: its tab is open.
    pub(crate) laid: [bool; F_COUNT],
    pub(crate) clipped: [bool; F_COUNT],
    /// A long box's lines, which it grows to show, as the dashboard's textareas do.
    pub(crate) lines: [i32; F_COUNT],
    pub(crate) bools: [bool; F_COUNT],
    /// A `Choice` field's value as it stands; "" for none.
    pub(crate) choices: [String; F_COUNT],
    pub(crate) picks: [RuntimePick; R_COUNT],
    pub(crate) catalog: Option<RuntimeCatalog>,
    pub(crate) req_save: Slot,
    pub(crate) req_delete: Slot,
    pub(crate) req_runtimes: Slot,
    // C `modal`/`retired` are not needed: a destroy asked for while the leave confirmation is up is deferred until
    // `can_leave` returns, and a second `can_leave` meanwhile finds the screen busy.
    pub(crate) dirty: bool,
    pub(crate) filling: bool,
    pub(crate) shown: bool,
    /// The open tab showed its unsaved-changes dot at the last layout.
    pub(crate) tab_dot: bool,
    /// The field with the focus, shared with the boxes' painters (which C read from the form as they painted).
    pub(crate) focused: Rc<Cell<Option<usize>>>,
    /// A field to focus once the controls exist.
    pub(crate) focus_first: Option<usize>,
    pub(crate) error: Option<String>,
}

impl FormScreen {
    fn form_set_id(&mut self, cx: &Cx, id: i32) {
        self.id = id;
        // The screen takes its saved identity (C renames `s->base.id`), and the sidebar's highlight follows it.
        let id = form_id(id);
        cx.screen().set_id(&id);
        settings_select_id(Some(&id));
    }

    fn save_done(&mut self, cx: &Cx, req: Request) {
        let row = if req.ok { req.result.as_ref().map(|r| r.get("project")).filter(|r| r.is_object()).cloned() } else { None };
        let Some(row) = row else {
            self.error = Some(req.error_or_unexpected());
            cx.relayout();
            cx.header_changed();
            scroll_to_top(cx);
            return;
        };
        // The server's word on what was saved: it may have tidied a value, and a new project now has an id.
        self.row = row;
        self.error = None;
        self.form_set_id(cx, row_id(&self.row));
        self.form_fill(Some(cx));
        self.github.clear();
        self.github = ProjectGithub::init(self.row.get("repo").str());
        cx.relayout();
        cx.header_changed();
        loading::settings_projects_changed(self.id);
    }

    /// Saves the form (C `screen_settings_form_save`).
    pub(crate) fn form_save(&mut self, cx: &Cx) {
        let operation = if self.id != 0 { "update_project" } else { "create_project" };
        if self.read_only || store::is_pending(&self.req_save) || store::is_pending(&self.req_delete) || !store::supports(operation) {
            return;
        }
        let mut body = match self.form_body() {
            Ok(body) => body,
            Err((why, tab)) => {
                // The tab holding the field at fault comes up with the reason above it.
                self.error = Some(why);
                set_g_tab(tab);
                cx.relayout();
                scroll_to_top(cx);
                return;
            }
        };
        if self.id != 0 {
            body.set_num("id", f64::from(self.id));
        }
        self.req_save = Some(store::call(
            operation,
            body,
            0,
            cx.deliver(|s: &mut FormScreen, cx: &Cx, req: Request| {
                s.req_save = None;
                s.save_done(cx, req);
            }),
        ));
        cx.header_changed();
    }

    fn delete_done(&mut self, cx: &Cx, req: Request) {
        if !req.ok {
            store::request_error_into(&mut self.error, &req);
            cx.relayout();
            cx.header_changed();
            scroll_to_top(cx);
            return;
        }
        // The list says the project is gone, and the sidebar opens the first one left in its place.
        self.dirty = false;
        app::clear_detail();
        loading::settings_projects_changed(0);
    }

    fn form_delete(&mut self, cx: &Cx) {
        if self.id == 0 || store::is_pending(&self.req_save) || store::is_pending(&self.req_delete) {
            return;
        }
        let name = self.row.get("repo").str_nonempty().unwrap_or("this project");
        let title = format!("Delete {name}?");
        if !app::confirm(&title, "Sessions already started against it keep their history, but no new one can be.", Some("Delete"), true) {
            return;
        }
        let mut args = Json::object();
        args.set_num("id", f64::from(self.id));
        self.req_delete = Some(store::call(
            "delete_project",
            args,
            0,
            cx.deliver(|s: &mut FormScreen, cx: &Cx, req: Request| {
                s.req_delete = None;
                s.delete_done(cx, req);
            }),
        ));
        cx.header_changed();
    }

    fn form_clone(&mut self, cx: &Cx) {
        if self.read_only {
            return;
        }
        let mut copy = match self.form_body() {
            Ok(copy) => copy,
            Err((why, tab)) => {
                self.error = Some(why);
                set_g_tab(tab);
                cx.relayout();
                scroll_to_top(cx);
                return;
            }
        };
        // The copy carries what the form holds now, saved or not; the repository is unique, so it starts without one.
        copy.set("repo", "");
        self.dirty = false;
        let clone = project_settings_screen_new(Some(&copy), None);
        clone.with_as(|c: &mut FormScreen, _| c.focus_first = Some(F_REPO));
        set_g_tab(T_PROJECT);
        app::show_detail(clone);
    }

    fn destroy_edits(&mut self) {
        for e in self.edits.iter_mut().filter_map(Option::take) {
            // SAFETY: our own child Edit; its subclass frees its data on WM_NCDESTROY.
            unsafe {
                let _ = DestroyWindow(e);
            }
        }
    }
}

fn scroll_to_top(cx: &Cx) {
    if let Some(p) = cx.pane() {
        p.scroll_to_top();
    }
}

impl Screen for FormScreen {
    fn destroy(&mut self, _cx: &Cx) {
        self.req_save = None;
        self.req_delete = None;
        self.req_runtimes = None;
        self.github.clear();
        self.destroy_edits();
    }

    fn layout(&mut self, cx: &Cx, doc: &mut Doc) {
        self.form_layout(cx, doc);
    }

    fn header(&mut self, _cx: &Cx, info: &mut HeaderInfo) {
        self.form_header(info);
    }

    fn place(&mut self, cx: &Cx, content: &RECT, scroll_y: i32) {
        self.form_place(cx, content, scroll_y);
    }

    fn action(&mut self, cx: &Cx, action: i32, arg: isize, pt: POINT) {
        match action {
            ACT_PROJECT_GITHUB_CHECK => self.github.check(cx),
            ACT_PROJECT_GITHUB_RELOAD => self.github.load(cx, true),
            ACT_SAVE => self.form_save(cx),
            ACT_CLONE => self.form_clone(cx),
            ACT_DELETE => self.form_delete(cx),
            ACT_TAB => {
                if arg < 0 || arg as usize >= T_COUNT {
                    return;
                }
                // The focus leaves with the boxes of the tab that closes.
                if self.focused.get().is_some()
                    && let Some(hwnd) = cx.hwnd()
                {
                    // SAFETY: focuses the pane's own window.
                    unsafe {
                        let _ = SetFocus(Some(hwnd));
                    }
                }
                set_g_tab(arg as usize);
                cx.relayout();
                scroll_to_top(cx);
            }
            ACT_TOGGLE => {
                if arg < 0 || arg as usize >= F_COUNT || !self.field_offered(arg as usize) {
                    return;
                }
                self.bools[arg as usize] = !self.bools[arg as usize];
                self.form_changed(cx);
                cx.relayout();
            }
            ACT_CHOOSE => {
                if arg < 0 || !self.choose((arg / CHOICE_STRIDE) as usize, (arg % CHOICE_STRIDE) as usize) {
                    return;
                }
                self.form_changed(cx);
                cx.relayout();
            }
            ACT_PICK => {
                if arg >= 0 && (arg as usize) < R_COUNT * 3 {
                    self.pick(cx, arg as usize / 3, arg as usize % 3, pt);
                }
            }
            ACT_FOCUS => {
                if arg >= 0
                    && (arg as usize) < F_COUNT
                    && let Some(e) = self.edits[arg as usize]
                {
                    // SAFETY: focuses our own child Edit.
                    unsafe {
                        let _ = SetFocus(Some(e));
                    }
                }
            }
            _ => {}
        }
    }

    fn command(&mut self, cx: &Cx, id: i32, code: i32, _control: HWND) {
        let f = id - ID_FIELD;
        if f < 0 || f as usize >= F_COUNT {
            return;
        }
        let f = f as usize;
        let Some(edit) = self.edits[f] else { return };
        match code {
            EN_CHANGE => {
                self.form_changed(cx);
                if is_multiline(f) {
                    let n = line_count(&edit_text(edit));
                    if n != self.lines[f] {
                        self.lines[f] = n;
                        cx.relayout();
                    }
                }
            }
            EN_SETFOCUS => {
                self.focused.set(Some(f));
                // Tabbing onto a box out of view brings it into view.
                if let Some(pane) = cx.pane() {
                    let content = pane.content_rect();
                    let (top, bottom, y) = (self.rects[f].top - crate::theme::px(40), self.rects[f].bottom + crate::theme::px(16), pane.scroll_y());
                    if top < y || bottom > y + (content.bottom - content.top) {
                        pane.scroll_to(top);
                    }
                    pane.repaint();
                }
            }
            EN_KILLFOCUS => {
                if self.focused.get() == Some(f) {
                    self.focused.set(None);
                }
                if let Some(pane) = cx.pane() {
                    pane.repaint();
                }
            }
            _ => {}
        }
    }

    fn key(&mut self, cx: &Cx, vk: u32, ctrl: bool, _shift: bool) -> bool {
        if ctrl && vk == u32::from(b'S') {
            self.form_save(cx);
            return true;
        }
        false
    }

    fn visible(&mut self, cx: &Cx, shown: bool) {
        self.shown = shown;
        if shown {
            self.github.load(cx, false);
            if self.read_only || !store::supports("settings_projects") {
                return;
            }
            self.form_ensure_controls(cx);
            // Asked once the screen is up: a screen made and then refused (its predecessor kept its changes) asks nothing.
            if self.catalog.is_none() && !store::is_pending(&self.req_runtimes) {
                self.load_runtimes(cx);
            }
            if let Some(f) = self.focus_first.take()
                && let Some(e) = self.edits[f]
            {
                // SAFETY: focuses our own child Edit.
                unsafe {
                    let _ = SetFocus(Some(e));
                }
            }
        } else {
            for e in self.edits.iter().flatten() {
                // SAFETY: hides our own child Edit.
                unsafe {
                    let _ = ShowWindow(*e, SW_HIDE);
                }
            }
        }
    }

    fn can_leave(&mut self, _cx: &Cx) -> bool {
        if !self.dirty {
            return true;
        }
        let name = self.row.get("label").str_nonempty().unwrap_or("this project");
        let message = if self.id != 0 {
            format!("The changes to {name} have not been saved.")
        } else {
            "The new project has not been saved.".to_string()
        };
        let leave = app::confirm("Discard unsaved changes?", &message, Some("Discard"), true);
        if leave {
            self.dirty = false;
        }
        leave
    }
}

/// One project's settings, the dashboard's project form. `row` is the server's Project (`None` with `defaults` for a
/// new one); a `Null` argument counts as none (C `project_settings_screen_new`).
pub fn project_settings_screen_new(row: Option<&Json>, defaults: Option<&Json>) -> ScreenRef {
    // A saved row, a clone's values without an id, or a new project from the server's defaults.
    let row = match (row.filter(|r| r.is_object()), defaults.filter(|d| d.is_object())) {
        (Some(r), _) => r.clone(),
        (None, Some(d)) => d.clone(),
        (None, None) => Json::object(),
    };
    let id = row_id(&row);
    let read_only = !store::supports("settings_projects");
    let screen_id = if read_only { project_row_form_id(&row) } else { form_id(id) };
    let github = ProjectGithub::init(if id != 0 || read_only { row.get("repo").str() } else { None });
    let mut s = FormScreen {
        row,
        github,
        read_only,
        id,
        edits: [None; F_COUNT],
        rects: [RECT::default(); F_COUNT],
        laid: [false; F_COUNT],
        clipped: [false; F_COUNT],
        lines: [0; F_COUNT],
        bools: [false; F_COUNT],
        choices: std::array::from_fn(|_| String::new()),
        picks: std::array::from_fn(|_| RuntimePick::default()),
        catalog: None,
        req_save: None,
        req_delete: None,
        req_runtimes: None,
        dirty: false,
        filling: false,
        shown: false,
        tab_dot: false,
        focused: Rc::new(Cell::new(None)),
        focus_first: None,
        error: None,
    };
    // A new project starts where its repository is typed.
    if id == 0 && !read_only {
        s.focus_first = Some(F_REPO);
        set_g_tab(T_PROJECT);
    }
    s.form_fill(None);
    ScreenRef::new(Some(&screen_id), s)
}
