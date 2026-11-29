//! Port of app/project_github.c: a project's GitHub account diagnostics, laid out in the project settings form. The
//! account the server reads the repository with (`github_account`), and for an admin token a check of its access
//! (`github_account_health`): token, scopes, each repository, and the core and GraphQL rate limits.
//!
//! It is a component of its host screen (C `ProjectGithub`, embedded in screen_settings_project.c): the host
//! forwards layout and the two actions, and drops it (cancelling both reads) when it goes.

use crate::common::epoch_milliseconds;
use crate::doc::{ButtonStyle, Doc};
use crate::project::{ProjectTab, TabHost};
use crate::screens::Cx;
use crate::store::{self, Request, Slot, with_store};
use crate::theme::{DT_LEFT, DT_WORDBREAK, FontId, px, theme};
use briareus_core::api::ApiClient;
use briareus_core::github_account::{
    github_account_health_overall, github_account_health_rate, github_account_health_repo, github_account_health_scopes,
    github_account_health_token, github_account_identity,
};
use briareus_core::json::Json;
use std::sync::Arc;
use windows::Win32::Foundation::POINT;

/// Check GitHub access (C `ACT_PROJECT_GITHUB_CHECK`).
pub const ACT_PROJECT_GITHUB_CHECK: i32 = 1190;
/// Reload GitHub account (C `ACT_PROJECT_GITHUB_RELOAD`).
pub const ACT_PROJECT_GITHUB_RELOAD: i32 = 1191;

/// Whether the server tells which account reads a repository (C `project_github_offered`).
pub fn offered() -> bool {
    store::supports("github_account")
}

fn health_offered() -> bool {
    with_store(|s| s.device.permission == "admin") && store::supports("github_account_health")
}

/// C `ProjectGithub`: the diagnostics of one repository, for the connection they were read on.
pub struct ProjectGithub {
    host: TabHost<ProjectGithub>,
    pub repo: Option<String>,
    client: Option<Arc<ApiClient>>,
    device: Option<String>,
    permission: Option<String>,
    pub identity_request: Slot,
    pub health_request: Slot,
    pub account: Option<Json>,
    pub health: Option<Json>,
    pub identity_error: Option<String>,
    pub health_error: Option<String>,
    pub loaded: bool,
}

impl ProjectGithub {
    /// C `project_github_init`: nothing read yet; `repo` empty or `None` shows nothing.
    pub fn new(host: TabHost<ProjectGithub>, repo: Option<&str>) -> ProjectGithub {
        ProjectGithub {
            host,
            repo: repo.map(str::to_string),
            client: None,
            device: None,
            permission: None,
            identity_request: None,
            health_request: None,
            account: None,
            health: None,
            identity_error: None,
            health_error: None,
            loaded: false,
        }
    }

    /// C `project_github_clear` + `project_github_init(.., repo)`: forgets everything (cancelling both reads) and
    /// starts again for `repo`.
    pub fn reset(&mut self, repo: Option<&str>) {
        let host = self.host.clone();
        *self = ProjectGithub::new(host, repo);
    }

    fn has_repo(&self) -> bool {
        self.repo.as_deref().is_some_and(|r| !r.is_empty())
    }

    /// Read on this connection, with this device and permission.
    fn current(&self) -> bool {
        let same = self.client.as_ref().is_some_and(|c| store::connection_matches(c, self.device.as_deref(), self.permission.as_deref()));
        same && offered()
    }

    /// A connection, device or permission other than the one read with starts afresh.
    fn prepare(&mut self) {
        if self.current() {
            return;
        }
        let repo = self.repo.clone();
        self.reset(repo.as_deref());
        let (client, device, permission) = with_store(|s| {
            let opt = |v: &str| (!v.is_empty()).then(|| v.to_string());
            (s.client.clone(), opt(&s.device.id), opt(&s.device.permission))
        });
        self.client = client;
        self.device = device;
        self.permission = permission;
    }

    fn identity_done(&mut self, cx: &Cx, req: Request) {
        self.identity_request = None;
        if !self.current() {
            return;
        }
        self.loaded = true;
        let account = req.result.as_ref().map(|r| r.get("account")).filter(|a| req.ok && a.is_object());
        match account {
            Some(a) => {
                self.account = Some(a.clone());
                self.identity_error = None;
            }
            None => self.identity_error = Some(req.error_or_unexpected()),
        }
        cx.relayout();
    }

    /// C `project_github_load`: reads the account once, or again with `retry`.
    pub fn load(&mut self, cx: &Cx, retry: bool) {
        self.prepare();
        if !self.has_repo() || !offered() || store::is_pending(&self.identity_request) {
            return;
        }
        if self.loaded && !retry {
            return;
        }
        self.loaded = false;
        self.identity_error = None;
        let mut args = Json::object();
        args.set("repo", self.repo.as_deref().unwrap_or(""));
        let done = self.host.deliver(cx, |g: &mut ProjectGithub, cx, req: Request| g.identity_done(cx, req));
        self.identity_request = Some(store::call("github_account", args, 0, done));
    }

    fn health_done(&mut self, cx: &Cx, req: Request) {
        self.health_request = None;
        if !self.current() || !health_offered() {
            return;
        }
        let result = req.result.as_ref().filter(|r| req.ok && r.get("healthy").bool_tristate() >= 0);
        match result {
            Some(r) => {
                self.health = Some(r.clone());
                self.health_error = None;
            }
            None => self.health_error = Some(req.error_or_unexpected()),
        }
        cx.relayout();
    }

    /// C `project_github_check`: an admin token's Check GitHub access.
    pub fn check(&mut self, cx: &Cx) {
        self.prepare();
        if !self.has_repo() || !offered() || !health_offered() || store::is_pending(&self.health_request) {
            return;
        }
        self.health = None;
        self.health_error = None;
        let mut args = Json::object();
        args.set("repo", self.repo.as_deref().unwrap_or(""));
        let done = self.host.deliver(cx, |g: &mut ProjectGithub, cx, req: Request| g.health_done(cx, req));
        self.health_request = Some(store::call("github_account_health", args, 0, done));
        cx.relayout();
    }

    /// The two buttons' actions; true when `action` was one of them.
    pub fn handle(&mut self, cx: &Cx, action: i32) -> bool {
        match action {
            ACT_PROJECT_GITHUB_CHECK => self.check(cx),
            ACT_PROJECT_GITHUB_RELOAD => self.load(cx, true),
            _ => return false,
        }
        true
    }

    /// C `project_github_layout`, at `x`, `w` wide.
    pub fn layout_at(&mut self, cx: &Cx, doc: &mut Doc, x: i32, w: i32) {
        self.load(cx, false);
        if !self.has_repo() || !offered() {
            return;
        }
        let t = theme();
        doc.text(x, w, "GitHub account", FontId::Subheadline, t.ink, DT_LEFT);
        doc.space(px(8));
        if store::is_pending(&self.identity_request) {
            doc.loading(x, w, Some("Loading GitHub account\u{2026}"));
        } else if let Some(error) = &self.identity_error {
            doc.notice_box(x, w, error);
            doc.button(x, w, "Reload GitHub account", ButtonStyle::Bordered, ACT_PROJECT_GITHUB_RELOAD, 0, true);
        } else if let Some(account) = &self.account {
            summary(doc, x, w, &github_account_identity(account));
        }
        if !health_offered() {
            doc.space(px(16));
            return;
        }
        let checking = store::is_pending(&self.health_request);
        let label = if checking { "Checking GitHub access\u{2026}" } else { "Check GitHub access" };
        doc.button(x, w, label, ButtonStyle::Bordered, ACT_PROJECT_GITHUB_CHECK, 0, !checking);
        doc.space(px(8));
        if let Some(error) = &self.health_error {
            doc.notice_box(x, w, error);
        }
        if let Some(h) = &self.health {
            summary(doc, x, w, &github_account_health_overall(h));
            summary(doc, x, w, &github_account_identity(h.get("account")));
            summary(doc, x, w, &github_account_health_token(h));
            summary(doc, x, w, &format!("Scopes: {}", github_account_health_scopes(h)));
            let repos = h.get("repos");
            if repos.count() == 0 {
                summary(doc, x, w, "No repositories checked");
            }
            for repo in repos.items() {
                summary(doc, x, w, &github_account_health_repo(repo));
            }
            let now_ms = epoch_milliseconds();
            summary(doc, x, w, &github_account_health_rate(h, "core", now_ms));
            summary(doc, x, w, &github_account_health_rate(h, "graphql", now_ms));
        }
        doc.space(px(16));
    }
}

fn summary(doc: &mut Doc, x: i32, w: i32, text: &str) {
    doc.text(x, w, text, FontId::Footnote, theme().ink, DT_WORDBREAK);
    doc.space(px(6));
}

/// Hosted as a tab (the tests' `TabScreen`), it lays out at the margin and takes its two actions.
impl ProjectTab for ProjectGithub {
    fn open(&mut self, cx: &Cx) {
        self.load(cx, false);
    }
    fn refresh(&mut self, cx: &Cx) {
        self.load(cx, true);
    }
    fn layout(&mut self, cx: &Cx, doc: &mut Doc, w: i32) {
        self.layout_at(cx, doc, 0, w);
    }
    fn action(&mut self, cx: &Cx, action: i32, _arg: isize, _pt: POINT) -> bool {
        self.handle(cx, action)
    }
    fn destroy(&mut self, _cx: &Cx) {
        self.identity_request = None;
        self.health_request = None;
    }
}
