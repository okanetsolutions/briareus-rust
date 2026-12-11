//! Admin-only Settings pages backed by the server's advertised routes.

use super::internal::{edit_text, note, set_edit_text};
use super::repos::{ForgeCheck, paint_forge_check};
use crate::app;
use crate::doc::{ButtonSpec, ButtonStyle, Doc};
use crate::screens::{Cx, HeaderInfo, Screen, ScreenRef};
use crate::store::{self, Request, RequestHandle, Slot, with_store};
use crate::theme::{DT_WORDBREAK, FontId, font, px, theme, theme_apply_control};
use briareus_core::json::Json;
use briareus_core::server_admin::{self, CiRates, Maintenance, PromptTemplates, ShareKind, ShareResource, User, Workspace};
use std::collections::BTreeSet;
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::EM_SETLIMITTEXT;
use windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, ES_AUTOHSCROLL, ES_AUTOVSCROLL, ES_MULTILINE, ES_WANTRETURN, SW_HIDE, SendMessageW, ShowWindow,
    WINDOW_EX_STYLE, WINDOW_STYLE, WM_SETFONT, WS_BORDER, WS_CHILD, WS_TABSTOP, WS_VSCROLL,
};
use windows::core::w;

pub(super) const ACT_OPEN_ADMIN: i32 = 1020;
const ACT_SELECT: i32 = 1000;
const ACT_USER: i32 = 1001;
const ACT_SAVE: i32 = 1002;
const ACT_MAINTENANCE: i32 = 1003;
const ACT_CLEAN: i32 = 1004;
const ACT_RESET: i32 = 1005;
const ACT_REFRESH: i32 = 1006;

#[derive(Clone, Copy)]
pub(crate) enum Section {
    Sharing,
    Maintenance,
    Templates,
    CiRates,
    Workspaces,
}

impl Section {
    pub(crate) const ALL: [Self; 5] = [Self::Sharing, Self::Maintenance, Self::Templates, Self::CiRates, Self::Workspaces];

    pub(crate) fn title(self) -> &'static str {
        match self {
            Self::Sharing => "Sharing",
            Self::Maintenance => "Maintenance",
            Self::Templates => "Prompt templates",
            Self::CiRates => "CI rates",
            Self::Workspaces => "Workspaces",
        }
    }

    pub(super) fn id(self) -> &'static str {
        match self {
            Self::Sharing => "settings-admin:sharing",
            Self::Maintenance => "settings-admin:maintenance",
            Self::Templates => "settings-admin:templates",
            Self::CiRates => "settings-admin:ci-rates",
            Self::Workspaces => "settings-admin:workspaces",
        }
    }

    fn read_call(self) -> &'static str {
        match self {
            Self::Sharing => "settings_shares",
            Self::Maintenance => "maintenance",
            Self::Templates => "settings_templates",
            Self::CiRates => "settings_ci_rates",
            Self::Workspaces => "settings_workspaces",
        }
    }

    pub(super) fn offered(self) -> bool {
        admin_supports(self.read_call()) && (!matches!(self, Self::Sharing)
            || (store::supports("settings_users")
                && SHARE_KINDS.iter().any(|kind| store::supports(kind.list_call()))))
    }
}

pub(super) fn admin_supports(call: &str) -> bool {
    with_store(|s| s.has_device && s.device.permission == "admin") && store::supports(call)
}

const SHARE_KINDS: [ShareKind; 2] = [ShareKind::Project, ShareKind::SshServer];

#[derive(Default)]
struct Sharing {
    resources: Vec<ShareResource>,
    users: Option<Vec<User>>,
    selected: Option<usize>,
    shared: Option<Vec<i32>>,
    saved_shared: Vec<i32>,
}

impl Sharing {
    fn set_saved_shared(&mut self, shared: Option<Vec<i32>>) {
        self.saved_shared = shared.as_ref().cloned().unwrap_or_default();
        self.shared = shared;
    }

    fn dirty(&self) -> bool {
        self.shared.as_ref().is_some_and(|users| {
            users.len() != self.saved_shared.len() || users.iter().any(|id| !self.saved_shared.contains(id))
        })
    }
}

enum Page {
    Sharing(Sharing),
    Maintenance(Option<Maintenance>),
    Templates(Option<PromptTemplates>),
    CiRates(Option<CiRates>),
    Workspaces(Option<Vec<Workspace>>),
}

pub(crate) struct ServerAdmin {
    section: Section,
    page: Page,
    reads: Vec<(&'static str, RequestHandle)>,
    write: Slot,
    loaded: bool,
    shown: bool,
    error: Option<String>,
    notice: Option<String>,
    template: usize,
    runner_groups: Vec<String>,
    edits: Vec<Edit>,
}

struct Edit {
    hwnd: HWND,
    rect: RECT,
    saved_text: String,
}

impl Edit {
    fn new(cx: &Cx, text: &str, multiline: bool) -> Option<Self> {
        let owner = cx.hwnd()?;
        let style = if multiline {
            WS_VSCROLL | WINDOW_STYLE((ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN) as u32)
        } else {
            WINDOW_STYLE(ES_AUTOHSCROLL as u32)
        };
        // SAFETY: a child Edit owned by this form. No subclass or window data is attached.
        let hwnd = unsafe {
            let module = GetModuleHandleW(None).ok().map(Into::into);
            let edit = CreateWindowExW(WINDOW_EX_STYLE(0), w!("EDIT"), w!(""), WS_CHILD | WS_TABSTOP | WS_BORDER | style,
                0, 0, 10, 10, Some(owner), None, module, None).ok()?;
            SendMessageW(edit, WM_SETFONT, Some(WPARAM(font(FontId::Body).0 as usize)), Some(LPARAM(1)));
            if multiline {
                SendMessageW(edit, EM_SETLIMITTEXT, Some(WPARAM(0)), Some(LPARAM(0)));
            }
            theme_apply_control(edit);
            edit
        };
        set_edit_text(hwnd, text);
        Some(Self { hwnd, rect: RECT::default(), saved_text: edit_text(hwnd) })
    }

    fn layout(&mut self, doc: &mut Doc, height: i32) {
        self.rect = RECT { left: 0, top: doc.y, right: doc.width, bottom: doc.y + height };
        doc.space(height + px(12));
    }
}

impl Drop for Edit {
    fn drop(&mut self) {
        // SAFETY: this is the Edit created by this form.
        unsafe { let _ = DestroyWindow(self.hwnd); }
    }
}

impl ServerAdmin {
    fn busy(&self) -> bool {
        !self.reads.is_empty() || store::is_pending(&self.write)
    }

    fn read(&mut self, cx: &Cx, call: &'static str, args: Json) {
        self.reads.push((call, store::call(call, args, 0, cx.deliver(move |s: &mut Self, cx, req: Request| {
            s.reads.retain(|(name, _)| *name != call);
            if !req.ok {
                store::request_error_into(&mut s.error, &req);
            } else if req.result.as_ref().is_none_or(|result| !s.apply_read(call, result)) {
                s.error = Some(req.error_or_unexpected());
            }
            if s.reads.is_empty() {
                s.fill_edits(cx);
            }
            cx.relayout();
        }))));
    }

    fn load(&mut self, cx: &Cx) {
        if !self.section.offered() || self.busy() {
            return;
        }
        self.loaded = true;
        self.error = None;
        match &mut self.page {
            Page::Sharing(_) => {
                self.page = Page::Sharing(Sharing::default());
                self.read(cx, "settings_users", Json::object());
                for kind in SHARE_KINDS {
                    if store::supports(kind.list_call()) {
                        self.read(cx, kind.list_call(), Json::object());
                    }
                }
            }
            Page::CiRates(rates) => {
                *rates = None;
                self.runner_groups.clear();
                self.edits.clear();
                self.read(cx, "settings_ci_rates", Json::object());
                if store::supports("ci_stats") {
                    self.read(cx, "ci_stats", Json::object());
                }
            }
            Page::Templates(templates) => {
                *templates = None;
                self.template = 0;
                self.edits.clear();
                self.read(cx, "settings_templates", Json::object());
            }
            _ => self.read(cx, self.section.read_call(), Json::object()),
        }
        cx.relayout();
    }

    fn apply_read(&mut self, call: &str, result: &Json) -> bool {
        match &mut self.page {
            Page::Sharing(sharing) => match call {
                "settings_users" => {
                    sharing.users = server_admin::users(result);
                    sharing.users.is_some()
                }
                "settings_shares" => {
                    let shared = sharing.selected.and_then(|i| sharing.resources.get(i)).and_then(|row| row.shared_users(result));
                    sharing.set_saved_shared(shared);
                    sharing.shared.is_some()
                }
                _ => {
                    let kind = if call == ShareKind::Project.list_call() { ShareKind::Project } else { ShareKind::SshServer };
                    let Some(rows) = server_admin::share_resources(kind, result) else { return false };
                    sharing.resources.extend(rows);
                    sharing.resources.sort_by_key(|row| (row.kind != ShareKind::Project, row.label.to_lowercase()));
                    true
                }
            },
            Page::Maintenance(state) => {
                *state = Maintenance::parse(result);
                state.is_some()
            }
            Page::Templates(templates) => {
                *templates = PromptTemplates::parse(result);
                templates.is_some()
            }
            Page::CiRates(rates) => {
                if call == "ci_stats" {
                    let Some(groups) = server_admin::runner_groups(result) else { return false };
                    self.runner_groups = groups;
                    true
                } else {
                    *rates = CiRates::parse(result);
                    rates.is_some()
                }
            }
            Page::Workspaces(slots) => {
                *slots = server_admin::workspaces(result);
                slots.is_some()
            }
        }
    }

    fn fill_edits(&mut self, cx: &Cx) {
        self.edits.clear();
        let texts: Vec<(String, bool)> = match &self.page {
            Page::Templates(Some(templates)) => templates.catalog.get(self.template).map(|row| (templates.text(row).to_string(), true)).into_iter().collect(),
            Page::CiRates(Some(rates)) => {
                let names: BTreeSet<_> = self.runner_groups.iter().map(String::as_str).chain(rates.groups.entries().map(|(name, _)| name)).collect();
                self.runner_groups = names.into_iter().map(str::to_string).collect();
                self.runner_groups.iter().map(|name| (rates.groups.get(name).num().map(|n| n.to_string()).unwrap_or_default(), false)).collect()
            }
            _ => return,
        };
        for (text, multiline) in texts {
            let Some(edit) = Edit::new(cx, &text, multiline) else {
                self.edits.clear();
                self.error = Some("Could not open the settings fields.".to_string());
                return;
            };
            self.edits.push(edit);
        }
    }

    #[cfg(test)]
    pub(crate) fn edit(&self, index: usize) -> HWND {
        self.edits[index].hwnd
    }

    fn select(&mut self, cx: &Cx, index: usize) {
        let valid = match &self.page {
            Page::Sharing(sharing) => index < sharing.resources.len(),
            Page::Templates(Some(templates)) => index != self.template && index < templates.catalog.len(),
            _ => false,
        };
        if !valid || !self.can_leave(cx) || !cx.screen().is_live() {
            return;
        }
        match &mut self.page {
            Page::Sharing(sharing) => {
                let args = sharing.resources[index].args();
                sharing.selected = Some(index);
                sharing.set_saved_shared(None);
                self.error = None;
                self.notice = None;
                self.read(cx, "settings_shares", args);
            }
            Page::Templates(_) => {
                self.template = index;
                self.notice = None;
                self.fill_edits(cx);
            }
            _ => {}
        }
        cx.relayout();
    }

    fn dirty(&self) -> bool {
        match &self.page {
            Page::Sharing(sharing) => sharing.dirty(),
            _ => self.edits.iter().any(|edit| edit_text(edit.hwnd) != edit.saved_text),
        }
    }

    fn save(&mut self, cx: &Cx) {
        let mut body = Json::object();
        let operation = match &self.page {
            Page::Sharing(sharing) => {
                let Some(resource) = sharing.selected.and_then(|i| sharing.resources.get(i)) else { return };
                let (Some(ids), Some(_)) = (&sharing.shared, &sharing.users) else { return };
                body = resource.args();
                body.set("userIds", Json::Array(ids.iter().map(|&id| Json::Number(f64::from(id))).collect()));
                "set_settings_shares"
            }
            Page::Templates(Some(templates)) => {
                let (Some(template), Some(edit)) = (templates.catalog.get(self.template), self.edits.first()) else { return };
                let mut values = templates.values.clone();
                let text = edit_text(edit.hwnd);
                if text != templates.text(template) {
                    values.set(&template.id, text);
                }
                body.set("values", values);
                "set_settings_templates"
            }
            Page::CiRates(Some(rates)) if self.runner_groups.len() == self.edits.len() && !self.edits.is_empty() => {
                let mut groups = Json::object();
                for (name, edit) in self.runner_groups.iter().zip(&self.edits) {
                    let text = edit_text(edit.hwnd);
                    let text = text.trim();
                    if text.is_empty() {
                        continue;
                    }
                    let Ok(rate) = text.parse::<f64>() else {
                        self.invalid_rate(cx, name.clone());
                        return;
                    };
                    if !rate.is_finite() || rate < 0.0 {
                        self.invalid_rate(cx, name.clone());
                        return;
                    }
                    groups.set_num(name, rate);
                }
                body.set("currency", rates.currency.as_str());
                body.set("groups", groups);
                "set_settings_ci_rates"
            }
            _ => return,
        };
        if admin_supports(operation) {
            self.write(cx, operation, body);
        }
    }

    fn invalid_rate(&mut self, cx: &Cx, name: String) {
        self.notice = None;
        self.error = Some(format!("Enter a non-negative hourly rate for {name}, or leave it blank."));
        cx.relayout();
    }

    fn maintenance(&mut self, cx: &Cx) {
        let Page::Maintenance(Some(state)) = &self.page else { return };
        if !admin_supports("set_maintenance") {
            return;
        }
        let draining = !state.draining;
        let (title, message, button) = if draining {
            ("Drain work?", "The server will stop accepting new work while active work finishes.", "Drain")
        } else {
            ("Resume work?", "The server will start accepting new work again.", "Resume")
        };
        if app::confirm(title, message, Some(button), draining) {
            let mut body = Json::object();
            body.set_bool("draining", draining);
            self.write(cx, "set_maintenance", body);
        }
    }

    fn workspace_action(&mut self, cx: &Cx, index: usize, clean: bool) {
        let Page::Workspaces(Some(slots)) = &self.page else { return };
        let Some(slot) = slots.get(index).filter(|slot| slot.claimed_by.is_none()) else { return };
        let (operation, button, message) = if clean {
            ("clean_settings_workspace", "Clean", "This removes the installed dependencies and resets setup for this workspace.")
        } else {
            ("reset_settings_workspace_setup", "Reset setup", "The next session will run every install step again.")
        };
        if admin_supports(operation) && app::confirm(&format!("{button} {}?", slot.slot), message, Some(button), true) {
            let mut args = Json::object();
            args.set("slot", slot.slot.as_str());
            self.write(cx, operation, args);
        }
    }

    fn write(&mut self, cx: &Cx, operation: &'static str, args: Json) {
        self.error = None;
        self.notice = None;
        for edit in &self.edits {
            // SAFETY: this is a child edit of the form, locked until its save completes.
            unsafe { let _ = EnableWindow(edit.hwnd, false); }
        }
        let slot = args.get("slot").dup_str();
        self.write = Some(store::call(operation, args, 0, cx.deliver(move |s: &mut Self, cx, req: Request| {
            s.write = None;
            for edit in &s.edits {
                // SAFETY: these edits are still owned by this screen.
                unsafe { let _ = EnableWindow(edit.hwnd, true); }
            }
            if !req.ok {
                store::request_write_error_into(&mut s.error, &req);
            } else if req.result.as_ref().is_some_and(|result| s.apply_write(cx, slot.as_deref(), result)) {
                s.notice = Some(match operation {
                    "clean_settings_workspace" => "Workspace cleaned.",
                    "reset_settings_workspace_setup" => "Workspace setup reset.",
                    "set_maintenance" => "Maintenance state saved.",
                    _ => "Saved.",
                }.to_string());
            } else {
                s.error = Some(req.error_or_unexpected());
            }
            cx.relayout();
        })));
        cx.relayout();
    }

    fn apply_write(&mut self, cx: &Cx, slot: Option<&str>, result: &Json) -> bool {
        match &mut self.page {
            Page::Sharing(sharing) => {
                let Some(resource) = sharing.selected.and_then(|i| sharing.resources.get(i)) else { return false };
                let Some(ids) = resource.saved_users(result) else { return false };
                sharing.set_saved_shared(Some(ids));
            }
            Page::Templates(Some(templates)) => {
                let Some(values) = server_admin::saved_templates(result) else { return false };
                templates.values = values;
                self.fill_edits(cx);
            }
            Page::CiRates(rates) => {
                let Some(saved) = CiRates::parse(result) else { return false };
                *rates = Some(saved);
                self.fill_edits(cx);
            }
            Page::Maintenance(state) => {
                let Some(saved) = Maintenance::parse(result) else { return false };
                *state = Some(saved);
            }
            Page::Workspaces(_) => {
                if slot.is_none() || slot != server_admin::workspace_action_slot(result) {
                    return false;
                }
                self.read(cx, "settings_workspaces", Json::object());
            }
            Page::Templates(None) => return false,
        }
        true
    }
}

fn choices<'a>(doc: &mut Doc, labels: impl Iterator<Item = &'a str>, selected: Option<usize>, enabled: bool) {
    let buttons: Vec<_> = labels.enumerate().map(|(i, label)| ButtonSpec {
        text: label.to_string(),
        style: if Some(i) == selected { ButtonStyle::Prominent } else { ButtonStyle::Bordered },
        action: ACT_SELECT,
        arg: i as isize,
        enabled,
        ..Default::default()
    }).collect();
    doc.button_row(0, doc.width, &buttons);
    doc.space(px(12));
}

fn save_button(doc: &mut Doc, operation: &str, enabled: bool) {
    if admin_supports(operation) {
        doc.button(0, 0, "Save", ButtonStyle::Prominent, ACT_SAVE, 0, enabled);
    }
}

fn sharing_layout(doc: &mut Doc, sharing: &Sharing, busy: bool) {
    if sharing.resources.is_empty() {
        if !busy {
            note(doc, 0, doc.width, "No projects or SSH servers are available.");
        }
        return;
    }
    let labels: Vec<_> = sharing.resources.iter().map(|row| {
        let kind = if row.kind == ShareKind::Project { "Project" } else { "SSH server" };
        format!("{kind} · {}", row.label)
    }).collect();
    choices(doc, labels.iter().map(String::as_str), sharing.selected, !busy);
    let (Some(users), Some(shared)) = (&sharing.users, &sharing.shared) else { return };
    doc.field_label(0, doc.width, "Users", theme().ink, None);
    let enabled = !busy && admin_supports("set_settings_shares");
    for (i, user) in users.iter().enumerate() {
        let text = match (user.role.as_str(), user.disabled) {
            ("admin", true) => format!("{} (admin, disabled)", user.name),
            ("admin", false) => format!("{} (admin)", user.name),
            (_, true) => format!("{} (disabled)", user.name),
            _ => user.name.clone(),
        };
        let check = ForgeCheck { text, enabled, on: shared.contains(&user.id), gone: false };
        let painted = check.clone();
        let item = doc.custom(0, doc.width, px(28), Box::new(move |doc, it, cv, rc| paint_forge_check(&painted, doc, it, cv, rc)),
            if enabled { ACT_USER } else { 0 }, i as isize);
        if let Some(it) = doc.item_mut(item) {
            it.text = Some(check.text.clone());
            it.hand = enabled;
            it.data = Some(Box::new(check));
        }
    }
    doc.space(px(12));
    save_button(doc, "set_settings_shares", !busy);
}

fn maintenance_layout(doc: &mut Doc, state: &Maintenance, busy: bool) {
    let status = if state.ready { "Drained" } else if state.draining { "Draining" } else { "Accepting work" };
    doc.text(0, doc.width, status, FontId::Headline, theme().ink, DT_WORDBREAK);
    doc.space(px(8));
    for work in &state.active {
        doc.text(0, doc.width, &format!("{} · {}", work.title, work.status), FontId::Body, theme().ink, DT_WORDBREAK);
    }
    doc.text(0, doc.width, &format!("Running SSH commands · {}", state.ssh_running), FontId::Body, theme().ink, DT_WORDBREAK);
    doc.space(px(14));
    if admin_supports("set_maintenance") {
        doc.button(0, 0, if state.draining { "Resume" } else { "Drain" }, ButtonStyle::Prominent, ACT_MAINTENANCE, 0, !busy);
    }
}

fn workspaces_layout(doc: &mut Doc, slots: &[Workspace], busy: bool) {
    if slots.is_empty() {
        note(doc, 0, doc.width, "No workspace slots.");
    }
    for (i, slot) in slots.iter().enumerate() {
        doc.text(0, doc.width, &slot.slot, FontId::Headline, theme().ink, DT_WORDBREAK);
        let state = slot.claimed_by.as_ref().map_or_else(|| "Idle".to_string(), |claimant| format!("Held by {claimant}"));
        note(doc, 0, doc.width, &state);
        if !slot.repo.is_empty() {
            let checkout = match &slot.branch {
                Some(branch) => format!("{} · {branch}{}", slot.repo, if slot.dirty { " · Uncommitted changes" } else { "" }),
                None => slot.repo.clone(),
            };
            note(doc, 0, doc.width, &checkout);
        }
        if let Some(error) = &slot.error {
            doc.notice(0, doc.width, error);
        }
        let setup = if slot.setup_recorded { "Setup recorded" } else { "Setup pending" };
        let trees = [slot.vendor.then_some("vendor"), slot.node_modules.then_some("node_modules")];
        let deps = trees.into_iter().flatten().collect::<Vec<_>>().join(", ");
        if deps.is_empty() {
            note(doc, 0, doc.width, setup);
        } else {
            note(doc, 0, doc.width, &format!("{setup} · {deps}"));
        }
        let buttons: Vec<_> = [
            ("clean_settings_workspace", "Clean", ACT_CLEAN),
            ("reset_settings_workspace_setup", "Reset setup", ACT_RESET),
        ].into_iter().filter(|(call, _, _)| admin_supports(call)).map(|(_, label, action)| ButtonSpec {
            text: label.to_string(),
            style: ButtonStyle::Bordered,
            action,
            arg: i as isize,
            enabled: !busy && slot.claimed_by.is_none(),
            ..Default::default()
        }).collect();
        doc.space(px(4));
        doc.button_row(0, doc.width, &buttons);
        doc.space(px(14));
    }
}

impl Screen for ServerAdmin {
    fn header(&mut self, _cx: &Cx, info: &mut HeaderInfo) {
        info.title = self.section.title().to_string();
    }

    fn visible(&mut self, cx: &Cx, shown: bool) {
        self.shown = shown;
        if shown && !self.loaded {
            self.load(cx);
        }
        if !shown {
            for edit in &self.edits {
                // SAFETY: hides the form's own child Edit.
                unsafe { let _ = ShowWindow(edit.hwnd, SW_HIDE); }
            }
        }
    }

    fn place(&mut self, cx: &Cx, content: &RECT, scroll_y: i32) {
        if self.shown && self.section.offered() && let Some(pane) = cx.pane() {
            for edit in &self.edits {
                pane.place_clipped(edit.hwnd, &edit.rect, content, scroll_y);
            }
        }
    }

    fn destroy(&mut self, _cx: &Cx) {
        self.reads.clear();
        self.write = None;
        self.edits.clear();
    }

    fn can_leave(&mut self, cx: &Cx) -> bool {
        if !self.dirty() {
            return true;
        }
        let leave = app::confirm("Discard unsaved changes?", "Your changes have not been saved.", Some("Discard"), true);
        if !cx.screen().is_live() {
            return true;
        }
        if leave {
            if let Page::Sharing(sharing) = &mut self.page {
                sharing.shared = Some(sharing.saved_shared.clone());
            }
            for edit in &self.edits {
                set_edit_text(edit.hwnd, &edit.saved_text);
            }
            cx.relayout();
        }
        leave
    }

    fn layout(&mut self, _cx: &Cx, doc: &mut Doc) {
        if !self.section.offered() {
            return;
        }
        doc.space(px(8));
        if let Some(error) = &self.error {
            doc.notice_box(0, doc.width, error);
            doc.space(px(12));
        }
        if let Some(notice) = &self.notice {
            note(doc, 0, doc.width, notice);
        }
        let busy = self.busy();
        if !self.reads.is_empty() {
            doc.loading(0, doc.width, Some("Loading…"));
        }
        if matches!(self.page, Page::Maintenance(_) | Page::Workspaces(_)) {
            doc.button(0, 0, "Refresh", ButtonStyle::Bordered, ACT_REFRESH, 0, !busy);
            doc.space(px(12));
        }
        match &self.page {
            Page::Sharing(sharing) => sharing_layout(doc, sharing, busy),
            Page::Maintenance(Some(state)) => maintenance_layout(doc, state, busy),
            Page::Templates(Some(templates)) => {
                choices(doc, templates.catalog.iter().map(|row| row.label.as_str()), Some(self.template), !busy);
                if let (Some(template), Some(edit)) = (templates.catalog.get(self.template), self.edits.first_mut()) {
                    doc.field_label(0, doc.width, &template.label, theme().ink, template.hint.as_deref());
                    note(doc, 0, doc.width, "Leave blank to restore the built-in template.");
                    edit.layout(doc, px(200));
                    save_button(doc, "set_settings_templates", !busy);
                }
            }
            Page::CiRates(Some(rates)) => {
                if self.runner_groups.is_empty() {
                    note(doc, 0, doc.width, "No runner groups reported.");
                } else if self.runner_groups.len() == self.edits.len() {
                    note(doc, 0, doc.width, &format!("{} per runner-hour. Leave blank for unpriced groups.", rates.currency));
                    doc.space(px(12));
                    for (name, edit) in self.runner_groups.iter().zip(&mut self.edits) {
                        doc.field_label(0, doc.width, name, theme().ink, None);
                        edit.layout(doc, px(30));
                    }
                    save_button(doc, "set_settings_ci_rates", !busy);
                }
            }
            Page::Workspaces(Some(slots)) => workspaces_layout(doc, slots, busy),
            _ => {}
        }
        doc.space(px(24));
    }

    fn refresh(&mut self, cx: &Cx) {
        if matches!(self.page, Page::Maintenance(_) | Page::Workspaces(_)) {
            self.notice = None;
            self.load(cx);
        }
    }

    fn action(&mut self, cx: &Cx, action: i32, arg: isize, _pt: POINT) {
        if !self.section.offered() || self.busy() {
            return;
        }
        match action {
            ACT_REFRESH => self.refresh(cx),
            ACT_SELECT => self.select(cx, arg as usize),
            ACT_USER if admin_supports("set_settings_shares") => {
                if let Page::Sharing(sharing) = &mut self.page
                    && let (Some(user), Some(ids)) = (sharing.users.as_ref().and_then(|users| users.get(arg as usize)), &mut sharing.shared)
                {
                    if let Some(i) = ids.iter().position(|&id| id == user.id) {
                        ids.remove(i);
                    } else {
                        ids.push(user.id);
                    }
                    self.notice = None;
                    cx.relayout();
                }
            }
            ACT_SAVE => self.save(cx),
            ACT_MAINTENANCE => self.maintenance(cx),
            ACT_CLEAN | ACT_RESET => self.workspace_action(cx, arg as usize, action == ACT_CLEAN),
            _ => {}
        }
    }
}

pub(crate) fn new(section: Section) -> ScreenRef {
    let page = match section {
        Section::Sharing => Page::Sharing(Sharing::default()),
        Section::Maintenance => Page::Maintenance(None),
        Section::Templates => Page::Templates(None),
        Section::CiRates => Page::CiRates(None),
        Section::Workspaces => Page::Workspaces(None),
    };
    ScreenRef::new(Some(section.id()), ServerAdmin {
        section, page, reads: Vec::new(), write: None, loaded: false, shown: false, error: None, notice: None,
        template: 0, runner_groups: Vec::new(), edits: Vec::new(),
    })
}
