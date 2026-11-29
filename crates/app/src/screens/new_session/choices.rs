//! Port of app/screen_new_session_choices.c: what the chips offer (the project's runtimes and branches, the saved
//! answer first) and their menus.

use super::*;
use briareus_core::credentials::{settings_read_last_runtime, settings_write_last_runtime};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, HMENU, MF_CHECKED, MF_GRAYED, MF_SEPARATOR, MF_STRING, TPM_LEFTALIGN, TPM_RETURNCMD,
    TPM_TOPALIGN, TrackPopupMenu,
};
use windows::core::PCWSTR;

fn append(menu: HMENU, id: usize, text: &str, checked: bool, enabled: bool) {
    let wide: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
    let mut flags = MF_STRING;
    if checked {
        flags |= MF_CHECKED;
    }
    if !enabled {
        flags |= MF_GRAYED;
    }
    // SAFETY: a menu made by the caller; the string outlives the call.
    unsafe {
        let _ = AppendMenuW(menu, flags, id, PCWSTR(wide.as_ptr()));
    }
}

fn branches_of(value: &Json) -> (Vec<String>, Option<String>) {
    let list = value.get("branches").items().iter().filter_map(|b| b.str().map(str::to_string)).collect();
    (list, value.get("defaultBranch").dup_str())
}

impl NewSessionScreen {
    /// The pick, or the project's default (C `screen_new_session_effective_choice`).
    pub fn effective_choice(&self) -> Option<RuntimeChoice> {
        if let Some(r) = &self.runtime {
            return Some(r.clone());
        }
        self.catalog.as_ref().and_then(|c| c.default.clone())
    }

    /// Takes a project's catalog: a hand pick or else the last pick where this project still offers it; without a
    /// project default a start needs a provider (C `screen_new_session_adopt`).
    pub fn adopt_catalog(&mut self, c: RuntimeCatalog) {
        if let Some(runtime) = self.runtime.take() {
            let kept = if self.hand_picked { c.offered(&runtime) } else { None };
            if kept.is_some() {
                self.catalog = Some(c);
                self.runtime = kept;
                return;
            }
            self.hand_picked = false;
        }
        if let Some(last) = settings_read_last_runtime().as_deref().and_then(RuntimeChoice::from_saved) {
            self.runtime = c.offered(&last);
        }
        if self.runtime.is_none() && c.default.is_none() {
            self.runtime = c.first_available();
        }
        self.catalog = Some(c);
    }

    /// A pick made by hand, kept for the next new session; the screen's own picks are not.
    fn remember(&mut self) {
        self.hand_picked = true;
        if let Some(r) = &self.runtime {
            settings_write_last_runtime(&r.saved());
        }
    }

    fn runtimes_done(&mut self, cx: &Cx, req: Request) {
        self.req_runtimes = None;
        let Some(repo) = self.project().map(|p| p.repo.clone()) else { return };
        let Some(result) = req.result.as_ref().filter(|_| req.ok) else { return };
        let Some(c) = RuntimeCatalog::parse(result) else { return };
        self.adopt_catalog(c);
        if let Some(cache) = with_store(|s| s.cache.clone()) {
            cache.store(result, &format!("runtimes:{repo}"));
        }
        if let Some(p) = cx.pane() {
            p.footer_changed();
        }
    }

    fn branches_done(&mut self, cx: &Cx, req: Request) {
        self.req_branches = None;
        let Some(repo) = self.project().map(|p| p.repo.clone()) else { return };
        let Some(result) = req.result.as_ref().filter(|_| req.ok) else { return };
        (self.branches, self.default_branch) = branches_of(result);
        if let Some(cache) = with_store(|s| s.cache.clone()) {
            cache.store(result, &format!("branches:{repo}"));
        }
        if let Some(p) = cx.pane() {
            p.footer_changed();
        }
    }

    /// Reads what the picked project offers: its runtimes and branches, the saved answer first
    /// (C `screen_new_session_load_choices`).
    pub fn load_choices(&mut self, cx: &Cx) {
        let p = self.project().cloned();
        self.files.scope(p.as_ref().map(|p| p.repo.as_str()));
        self.sync_prompts(cx);
        self.req_runtimes = None;
        self.req_branches = None;
        self.catalog = None;
        self.runtime = None;
        self.hand_picked = false;
        self.branches.clear();
        self.default_branch = None;
        self.branch = None;
        if self.workspace == WorkspaceMode::Local && !p.as_ref().is_some_and(|p| p.has_local) {
            self.workspace = WorkspaceMode::Worktree;
        }
        let Some(p) = p else { return };
        let cache = with_store(|s| s.cache.clone());
        if store::supports("runtimes") {
            if let Some(c) = cache.as_ref().and_then(|c| c.value(&format!("runtimes:{}", p.repo))).and_then(|v| RuntimeCatalog::parse(&v)) {
                self.adopt_catalog(c);
            }
            let mut args = Json::object();
            args.set_str("repo", Some(&p.repo));
            let done = cx.deliver(|s: &mut NewSessionScreen, cx: &Cx, req: Request| s.runtimes_done(cx, req));
            self.req_runtimes = Some(store::call("runtimes", args, 0, done));
        }
        if store::supports("branches") {
            if let Some(saved) = cache.as_ref().and_then(|c| c.value(&format!("branches:{}", p.repo))) {
                (self.branches, self.default_branch) = branches_of(&saved);
            }
            let mut args = Json::object();
            args.set_str("repo", Some(&p.repo));
            let done = cx.deliver(|s: &mut NewSessionScreen, cx: &Cx, req: Request| s.branches_done(cx, req));
            self.req_branches = Some(store::call("branches", args, 0, done));
        }
    }

    fn popup(&self, cx: &Cx, menu: HMENU, anchor: &RECT) -> usize {
        let Some(hwnd) = cx.hwnd() else {
            // SAFETY: the caller's menu.
            unsafe {
                let _ = DestroyMenu(menu);
            }
            return 0;
        };
        let mut pt = POINT { x: anchor.left, y: anchor.bottom + px(4) };
        // SAFETY: plain conversion and a modal menu on the pane's window; the menu is destroyed once.
        unsafe {
            let _ = ClientToScreen(hwnd, &mut pt);
            let chosen = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_LEFTALIGN | TPM_TOPALIGN, pt.x, pt.y, None, hwnd, None).0;
            let _ = DestroyMenu(menu);
            chosen.max(0) as usize
        }
    }

    fn changed(cx: &Cx) {
        if let Some(p) = cx.pane() {
            p.footer_changed();
        }
    }

    /// The chip's menu (C `screen_new_session_pick_chip`).
    pub fn pick_chip(&mut self, cx: &Cx, chip: usize) {
        if self.busy {
            return;
        }
        let r = self.chip_rc[chip];
        let eff = self.effective_choice();
        // SAFETY: a menu each branch hands to `popup`, which destroys it.
        let Ok(menu) = (unsafe { CreatePopupMenu() }) else { return };
        match chip {
            CHIP_WORKSPACE => {
                let can = self.project().is_some_and(|p| p.has_local);
                append(menu, WorkspaceMode::Worktree as usize, "\u{2317} Worktree: a fresh clone and database", self.workspace == WorkspaceMode::Worktree, true);
                append(
                    menu,
                    WorkspaceMode::Local as usize,
                    if can { "\u{2302} Local: the project's own checkout" } else { "\u{2302} Local: no local checkout set in Settings" },
                    self.workspace == WorkspaceMode::Local,
                    can,
                );
                append(menu, WorkspaceMode::Orchestrator as usize, "\u{1F9ED} Orchestrator: plan and coordinate workers", self.workspace == WorkspaceMode::Orchestrator, true);
                let chosen = match self.popup(cx, menu, &r) {
                    1 => Some(WorkspaceMode::Worktree),
                    2 => Some(WorkspaceMode::Local),
                    3 => Some(WorkspaceMode::Orchestrator),
                    _ => None,
                };
                if let Some(mode) = chosen.filter(|m| *m != self.workspace) {
                    // Each mode starts with its own branch default; an orchestrator cannot take a branch at all.
                    self.workspace = mode;
                    self.branch = None;
                    cx.relayout();
                    Self::changed(cx);
                }
            }
            CHIP_PROJECT => {
                for (i, p) in self.projects.iter().enumerate() {
                    append(menu, i + 1, p.title(), i == self.chosen, true);
                }
                let chosen = self.popup(cx, menu, &r);
                if chosen > 0 && chosen - 1 != self.chosen {
                    self.chosen = chosen - 1;
                    self.load_choices(cx);
                    cx.relayout();
                    Self::changed(cx);
                }
            }
            CHIP_BRANCH => {
                append(menu, 1, &self.no_branch_label(), self.branch.is_none(), true);
                if !self.branches.is_empty() {
                    // SAFETY: the menu made above.
                    unsafe {
                        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
                    }
                }
                for (i, b) in self.branches.iter().take(60).enumerate() {
                    append(menu, i + 2, b, self.branch.as_deref() == Some(b), true);
                }
                let chosen = self.popup(cx, menu, &r);
                if chosen == 1 {
                    self.branch = None;
                } else if chosen >= 2 && chosen - 2 < self.branches.len() {
                    self.branch = Some(self.branches[chosen - 2].clone());
                }
                Self::changed(cx);
            }
            CHIP_PROVIDER | CHIP_MODEL => {
                let Some(catalog) = self.catalog.clone() else {
                    // SAFETY: the menu made above, unused.
                    unsafe {
                        let _ = DestroyMenu(menu);
                    }
                    return;
                };
                let mut rows: Vec<(i32, Option<String>)> = Vec::new();
                if chip == CHIP_PROVIDER {
                    for pr in catalog.providers.iter().take(128) {
                        let label = if pr.is_available() { pr.label.clone() } else { format!("{} (unavailable)", pr.label) };
                        append(menu, rows.len() + 1, &label, eff.as_ref().is_some_and(|e| e.provider_id == pr.id), pr.is_available());
                        rows.push((pr.id, pr.default_model.clone().or_else(|| pr.models.first().map(|m| m.id.clone()))));
                    }
                } else if let Some(pr) = eff.as_ref().and_then(|e| catalog.provider(e.provider_id)) {
                    for m in pr.models.iter().take(128) {
                        append(menu, rows.len() + 1, m.title(), eff.as_ref().is_some_and(|e| e.model.as_deref() == Some(m.id.as_str())), true);
                        rows.push((pr.id, Some(m.id.clone())));
                    }
                }
                let chosen = self.popup(cx, menu, &r);
                if chosen >= 1
                    && let Some((provider, model)) = rows.get(chosen - 1)
                    && let Some(c) = catalog.choice(*provider, model.as_deref())
                {
                    self.runtime = Some(c);
                    self.remember();
                }
                Self::changed(cx);
            }
            CHIP_EFFORT => {
                let Some(eff) = eff else {
                    // SAFETY: the menu made above, unused.
                    unsafe {
                        let _ = DestroyMenu(menu);
                    }
                    return;
                };
                let efforts: Vec<String> = self.catalog.as_ref().map(|c| c.efforts(&eff).to_vec()).unwrap_or_default();
                for (i, e) in efforts.iter().enumerate() {
                    append(menu, i + 1, e, eff.effort.as_deref() == Some(e.as_str()), true);
                }
                let chosen = self.popup(cx, menu, &r);
                if chosen >= 1 && chosen - 1 < efforts.len() {
                    self.runtime = Some(RuntimeChoice { provider_id: eff.provider_id, model: eff.model.clone(), effort: Some(efforts[chosen - 1].clone()) });
                    self.remember();
                }
                Self::changed(cx);
            }
            _ => {
                // SAFETY: the menu made above, unused.
                unsafe {
                    let _ = DestroyMenu(menu);
                }
            }
        }
    }
}
