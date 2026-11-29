//! Port of app/forge_site.c (and forge_site_editor.c, forge_site_overview.c, forge_site_internal.h): one Forge site
//! inside a project's Forge tab, embedded by its host screen (project_forge). The host forwards its layout, header,
//! place, refresh, actions, commands, keys and leave guard; the site's items and header buttons use
//! [`FORGE_SITE_ACTIONS`] actions from `action_base` up, and its editors are children of the host's pane with control
//! ids from [`internal::ID_EDITOR`] up. Dropping the [`ForgeSite`] is C `forge_site_free`: its requests are cancelled
//! and its editors (the .env among them) emptied and destroyed.
//!
//! Its completions and editor keys reach it through the host's queue (`ScreenRef::call`), so they never run while one
//! of the host's callbacks is running, and not at all once the host is destroyed or the site dropped.

pub mod editor;
pub mod internal;
pub mod overview;

use crate::app;
use crate::common::doc_tab;
use crate::doc::Doc;
use crate::screens::{HeaderButton, HeaderInfo, ScreenRef};
use crate::store::{self, Request};
use crate::theme::{DT_END_ELLIPSIS, DT_LEFT, DT_SINGLELINE, FontId, open_web_url, px, theme};
use briareus_core::json::Json;
use briareus_core::ssh_settings::wipe_string;
use internal::*;
use std::cell::RefCell;
use std::collections::hash_map::RandomState;
use std::hash::BuildHasher;
use std::rc::Rc;
use windows::Win32::Foundation::RECT;
use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows::Win32::UI::WindowsAndMessaging::{DestroyWindow, SetWindowTextW};
use windows::core::w;

/// How many actions a site takes from its `action_base` up (C `FORGE_SITE_ACTIONS`).
pub const FORGE_SITE_ACTIONS: i32 = 8;

const EN_SETFOCUS: i32 = 0x0100;
const EN_KILLFOCUS: i32 = 0x0200;
const EN_CHANGE: i32 = 0x0300;

/// One Forge site (C `ForgeSite *`).
pub struct ForgeSite {
    inner: Rc<RefCell<SiteState>>,
}

impl SiteState {
    fn site_name(&self) -> &str {
        self.site.get("name").str_nonempty().unwrap_or("Forge site")
    }

    fn site_args(&self) -> Json {
        let mut a = Json::object();
        a.set_num("account", self.account);
        a.set_num("server", self.server_id);
        a.set_num("site", self.site_id);
        a
    }

    /// C `forge_site_refresh_view`.
    pub(crate) fn refresh_view(&self) {
        if let Some(pane) = self.pane() {
            pane.relayout();
            pane.header_changed();
        }
    }

    /// A completion that comes back to this site through its host's queue; skipped once either is gone.
    fn deliver(&self, f: impl FnOnce(&mut SiteState, Request) + 'static) -> impl FnOnce(Request) + 'static {
        let (site, host) = (self.me.clone(), self.host.clone());
        move |req: Request| {
            let Some(host) = host.upgrade() else { return };
            host.call(move |_, cx| {
                if cx.screen().is_live()
                    && let Some(site) = site.upgrade()
                {
                    f(&mut site.borrow_mut(), req);
                }
            });
        }
    }

    // MARK: - Loading

    fn site_done(&mut self, req: Request) {
        let site = if req.ok { req.result.as_ref().map(|r| r.get("site").clone()) } else { None }.unwrap_or_default();
        if !site.is_object() {
            store::request_error_into(&mut self.site_error, &req);
        } else {
            self.site_error = None;
            self.site = site;
        }
        self.refresh_view();
    }

    fn site_load(&mut self) {
        if store::is_pending(&self.req_site) || !store::supports("forge_site") {
            return;
        }
        let done = self.deliver(|v, req| v.site_done(req));
        self.req_site = Some(store::call("forge_site", self.site_args(), 0, done));
    }

    fn text_done(&mut self, ed: usize, req: Request) {
        if !req.ok {
            store::request_error_into(&mut self.error[ed], &req);
            self.refresh_view();
            return;
        }
        let result = req.result.unwrap_or_default();
        self.error[ed] = None;
        wipe_string(&mut self.saved[ed]);
        self.saved[ed] = result.get("content").str().unwrap_or("").to_string();
        if ed == ED_SCRIPT {
            self.auto_source = result.get("autoSource").bool_is(true);
            self.saved_auto_source = self.auto_source;
        }
        self.loaded[ed] = true;
        self.fill_editor(ed);
        self.refresh_view();
        if ed == ED_ENV {
            scrub_content(result);
        }
    }

    fn text_load(&mut self, ed: usize) {
        let op = if ed == ED_SCRIPT { "forge_deploy_script" } else { "forge_env" };
        if store::is_pending(&self.req_load[ed]) || !store::supports(op) {
            return;
        }
        self.error[ed] = None;
        let done = self.deliver(move |v, req| v.text_done(ed, req));
        self.req_load[ed] = Some(store::call(op, self.site_args(), 0, done));
        self.refresh_view();
    }

    /// What the open tab needs, read once: the script on its first showing, the .env only once asked for.
    fn tab_load(&mut self) {
        if self.tab == TAB_SCRIPT && !self.loaded[ED_SCRIPT] {
            self.text_load(ED_SCRIPT);
        }
        if self.tab == TAB_ENV && self.env_wanted && !self.loaded[ED_ENV] {
            self.text_load(ED_ENV);
        }
    }

    // MARK: - Saving

    fn save_done(&mut self, ed: usize, mut req: Request) {
        if !req.ok {
            store::request_error_into(&mut self.error[ed], &req);
            self.refresh_view();
            scrub_content(std::mem::take(&mut req.args));
            return;
        }
        self.error[ed] = None;
        let result = req.result.take().unwrap_or_default();
        // What was sent is what Forge now holds; the script's answer is Forge's own word on it.
        let content = if ed == ED_SCRIPT { result.get("content").str() } else { None };
        let sent = req.args.get("content").str();
        wipe_string(&mut self.saved[ed]);
        self.saved[ed] = content.or(sent).unwrap_or("").to_string();
        if ed == ED_SCRIPT {
            // C `json_bool_is(autoSource, v->auto_source)`, read as intended: Forge's word when it gives one, else what
            // was sent (the C expression turns an echoed `false` into true).
            self.auto_source = result.get("autoSource").as_bool().unwrap_or(self.auto_source);
            self.saved_auto_source = self.auto_source;
        }
        self.fill_editor(ed);
        self.notice[ed] = Some(
            if ed == ED_SCRIPT {
                "Deploy script saved to Forge."
            } else {
                "Forge accepted the .env and writes it to the server shortly. Clear the config cache and restart the queue workers for running code to pick it up."
            }
            .to_string(),
        );
        self.refresh_view();
        scrub_content(std::mem::take(&mut req.args));
    }

    pub(crate) fn open_editor(&self) -> Option<usize> {
        match self.tab {
            TAB_SCRIPT => Some(ED_SCRIPT),
            TAB_ENV => Some(ED_ENV),
            _ => None,
        }
    }

    /// C `forge_site_layout`.
    fn layout(&mut self, doc: &mut Doc, x: i32, w: i32) {
        self.laid = [false; ED_COUNT];
        let t = theme();
        let state = self.site.get("status").str_nonempty().map(str::to_string);
        doc.text(x, w, self.site_name(), FontId::Title3, t.ink, DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS);
        if let Some(state) = state {
            doc.space(px(2));
            doc.text(x, w, &state, FontId::Footnote, t.muted, DT_LEFT | DT_SINGLELINE);
        }
        doc.space(px(6));
        let (h, mut tx, mut ty) = (px(40), x, doc.y);
        let action = self.base + A_TAB;
        doc_tab(doc, &mut tx, &mut ty, x, x + w, h, '\u{E946}', "Overview", None, self.tab == TAB_OVERVIEW, action, TAB_OVERVIEW as isize);
        if store::supports("forge_deploy_script") {
            let title = if self.changed[ED_SCRIPT] { "Deploy script \u{2022}" } else { "Deploy script" };
            doc_tab(doc, &mut tx, &mut ty, x, x + w, h, '\u{E756}', title, None, self.tab == TAB_SCRIPT, action, TAB_SCRIPT as isize);
        }
        if store::supports("forge_env") {
            let title = if self.changed[ED_ENV] { "Environment \u{2022}" } else { "Environment" };
            doc_tab(doc, &mut tx, &mut ty, x, x + w, h, '\u{E72E}', title, None, self.tab == TAB_ENV, action, TAB_ENV as isize);
        }
        doc.y = ty + h;
        doc.rule(x, w);
        doc.space(px(14));
        match self.tab {
            TAB_SCRIPT => self.layout_script(doc, x, w),
            TAB_ENV => self.layout_env(doc, x, w),
            _ => {
                // A wide pane would spread each label and its value apart; the overview stops at a reading width.
                let ow = w.min(px(820));
                self.layout_overview(doc, x, ow);
            }
        }
    }

    /// C `forge_site_header`.
    fn header(&self, info: &mut HeaderInfo) {
        let Some(ed) = self.open_editor().filter(|&ed| self.loaded[ed]) else { return };
        let saving = store::is_pending(&self.req_save[ed]);
        info.buttons.push(HeaderButton {
            label: if saving { "Saving\u{2026}" } else if ed == ED_ENV { "Save .env" } else { "Save" }.to_string(),
            glyph: '\u{E74E}',
            action: self.base + A_SAVE,
            prominent: true,
            tip: Some(if ed == ED_ENV { "Replace the site's .env on Forge (Ctrl+S)" } else { "Save the deploy script to Forge (Ctrl+S)" }.to_string()),
            enabled: !saving && self.changed[ed] && store::supports(if ed == ED_SCRIPT { "set_forge_deploy_script" } else { "set_forge_env" }),
            ..Default::default()
        });
    }

    fn release(&mut self) {
        self.filling = true;
        for ed in 0..ED_COUNT {
            if let Some(e) = self.edits[ed].take() {
                // SAFETY: our own child Edit; the .env leaves its memory with the view. Its subclass frees its data on
                // WM_NCDESTROY.
                unsafe {
                    let _ = SetWindowTextW(e, w!(""));
                    let _ = DestroyWindow(e);
                }
            }
            wipe_string(&mut self.saved[ed]);
        }
    }
}

impl Drop for SiteState {
    /// C `release` (and the request cancels of `forge_site_free`, which dropping the slots does).
    fn drop(&mut self) {
        self.release();
    }
}

/// Erases a text payload's `content` (a deploy script or .env) before it is dropped.
fn scrub_content(mut j: Json) {
    if let Some(Json::String(text)) = j.get_mut("content") {
        wipe_string(text);
    }
}

/// C `forge_site_save`: sends the open tab's editor, confirming a .env first. Never called while the site is borrowed.
pub(crate) fn save(site: &Rc<RefCell<SiteState>>) {
    let (ed, op, title) = {
        let v = site.borrow();
        let Some(ed) = v.open_editor() else { return };
        if !v.loaded[ed] || store::is_pending(&v.req_save[ed]) || !v.editor_changed(ed) {
            return;
        }
        let op = if ed == ED_SCRIPT { "set_forge_deploy_script" } else { "set_forge_env" };
        if !store::supports(op) {
            return;
        }
        (ed, op, format!("Replace the .env of {}?", v.site_name()))
    };
    if ed == ED_ENV {
        let ok = app::confirm(
            &title,
            "Forge writes this file to the server in place of the current one. Running code keeps the old values until the config cache is cleared and the queue workers restart.",
            Some("Replace .env"),
            true,
        );
        // C keeps the view alive through the confirmation; here a host torn down meanwhile drops it afterwards.
        if !ok || site.borrow().host().is_none() {
            return;
        }
    }
    let mut v = site.borrow_mut();
    let Some(e) = v.edits[ed] else { return };
    let mut args = v.site_args();
    let mut text = editor::editor_text(e);
    args.set("content", text.as_str());
    wipe_string(&mut text);
    if ed == ED_SCRIPT {
        args.set_bool("autoSource", v.auto_source);
    }
    let done = v.deliver(move |v, req| v.save_done(ed, req));
    v.req_save[ed] = Some(store::call(op, args, 0, done));
    v.refresh_view();
}

impl ForgeSite {
    /// The site's state, for the host's tests.
    pub fn state(&self) -> std::cell::RefMut<'_, SiteState> {
        self.inner.borrow_mut()
    }

    /// C `forge_site_layout`.
    pub fn layout(&self, doc: &mut Doc, x: i32, w: i32) {
        self.inner.borrow_mut().layout(doc, x, w);
    }

    /// C `forge_site_header`: the open editor's Save.
    pub fn header(&self, info: &mut HeaderInfo) {
        self.inner.borrow().header(info);
    }

    /// C `forge_site_place`; `content` `None` hides the editors.
    pub fn place(&self, content: Option<&RECT>, scroll_y: i32, shown: bool) {
        self.inner.borrow_mut().place(content, scroll_y, shown);
    }

    /// F5 (C `forge_site_refresh`): the overview reads the site again; an editor reads its text again, after asking to
    /// drop its changes.
    pub fn refresh(&self) {
        let ed = {
            let mut v = self.inner.borrow_mut();
            let Some(ed) = v.open_editor() else {
                v.req_site = None;
                v.site_load();
                v.refresh_view();
                return;
            };
            if ed == ED_ENV && !v.env_wanted {
                return;
            }
            ed
        };
        let changed = self.inner.borrow().changed[ed];
        if changed && !app::confirm("Discard unsaved changes?", "Reading it from Forge again drops the changes made here.", Some("Discard"), true) {
            return;
        }
        let mut v = self.inner.borrow_mut();
        if v.host().is_none() {
            return;
        }
        v.req_load[ed] = None;
        v.loaded[ed] = false;
        v.changed[ed] = false;
        v.notice[ed] = None;
        v.text_load(ed);
    }

    /// C `forge_site_action`: true when `action` is one of the site's.
    pub fn action(&self, action: i32, arg: isize) -> bool {
        let base = self.inner.borrow().base;
        if action < base || action >= base + FORGE_SITE_ACTIONS {
            return false;
        }
        match action - base {
            A_TAB => {
                let mut v = self.inner.borrow_mut();
                v.tab = arg.max(0) as usize;
                v.tab_load();
                v.refresh_view();
            }
            A_SAVE => save(&self.inner),
            A_REVEAL => {
                let mut v = self.inner.borrow_mut();
                v.env_wanted = true;
                v.tab_load();
            }
            A_AUTO_SOURCE => {
                let mut v = self.inner.borrow_mut();
                v.auto_source = !v.auto_source;
                v.changed[ED_SCRIPT] = v.editor_changed(ED_SCRIPT);
                v.refresh_view();
            }
            A_FOCUS => {
                let edit = usize::try_from(arg).ok().filter(|&ed| ed < ED_COUNT).and_then(|ed| self.inner.borrow().edits[ed]);
                if let Some(e) = edit {
                    // SAFETY: focuses our own child Edit.
                    unsafe {
                        let _ = SetFocus(Some(e));
                    }
                }
            }
            A_OPEN_SITE => {
                let url = self.inner.borrow().site_url();
                if let Some(url) = url {
                    open_web_url(&url);
                }
            }
            _ => {}
        }
        true
    }

    /// C `forge_site_command`: a notification from one of the editors; true when it was one of the site's.
    pub fn command(&self, id: i32, code: i32) -> bool {
        let Some(ed) = usize::try_from(id - ID_EDITOR).ok().filter(|&ed| ed < ED_COUNT) else { return false };
        if code == EN_CHANGE {
            self.inner.borrow_mut().note_change(ed);
        } else if code == EN_SETFOCUS || code == EN_KILLFOCUS {
            if let Some(pane) = self.inner.borrow().pane() {
                pane.repaint();
            }
        }
        true
    }

    /// C `forge_site_key`: Ctrl+S on an editor's tab.
    pub fn key(&self, vk: u32, ctrl: bool) -> bool {
        if !ctrl || vk != u32::from(b'S') || self.inner.borrow().open_editor().is_none() {
            return false;
        }
        save(&self.inner);
        true
    }

    /// C `forge_site_can_leave`: asks before unsaved editor changes are dropped.
    pub fn can_leave(&self) -> bool {
        let message = {
            let v = self.inner.borrow();
            let (script, env) = (v.changed[ED_SCRIPT], v.changed[ED_ENV]);
            if !script && !env {
                return true;
            }
            format!(
                "The changes to {}{}{} of {} have not been saved to Forge.",
                if script { "the deploy script" } else { "" },
                if script && env { " and " } else { "" },
                if env { "the .env" } else { "" },
                v.site_name()
            )
        };
        // C refuses while its own confirmation is up (`modal`); a host asked from inside its running callback is never
        // asked again.
        let leave = app::confirm("Discard unsaved changes?", &message, Some("Discard"), true);
        let mut v = self.inner.borrow_mut();
        // The host was torn down while the confirmation was up (C `retired`): it drops the site once this returns.
        if v.host().is_none() {
            return true;
        }
        if leave {
            v.changed = [false; ED_COUNT];
        }
        leave
    }
}

/// C `forge_site_new`: `account` is the Forge account's id, `server` the ForgeServer the site is on, `site` the
/// ForgeSite as listed. The editors are made on the host's pane, so call it once the host has one.
pub fn forge_site_new(host: &ScreenRef, action_base: i32, account: f64, server: &Json, site: &Json) -> ForgeSite {
    let hasher = RandomState::new();
    let empty = hasher.hash_one("");
    let inner = Rc::new_cyclic(|me| {
        RefCell::new(SiteState {
            me: me.clone(),
            host: host.downgrade(),
            base: action_base,
            account,
            server_id: server.get("id").num().unwrap_or(0.0),
            site_id: site.get("id").num().unwrap_or(0.0),
            server: server.clone(),
            site: site.clone(),
            tab: TAB_OVERVIEW,
            shown: false,
            site_error: None,
            req_site: None,
            saved: Default::default(),
            loaded: [false; ED_COUNT],
            auto_source: false,
            saved_auto_source: false,
            error: Default::default(),
            notice: Default::default(),
            req_load: Default::default(),
            req_save: Default::default(),
            env_wanted: false,
            edits: [None; ED_COUNT],
            rects: [RECT::default(); ED_COUNT],
            laid: [false; ED_COUNT],
            clipped: [false; ED_COUNT],
            filling: false,
            changed: [false; ED_COUNT],
            known: [empty; ED_COUNT],
            hasher,
        })
    });
    {
        let mut v = inner.borrow_mut();
        v.ensure_editors();
        v.site_load();
    }
    ForgeSite { inner }
}
