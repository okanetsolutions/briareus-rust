//! Envoyer accounts, project selection, servers and deployment history for a repository.

use crate::app;
use crate::doc::{ButtonStyle, Doc};
use crate::project::{ProjectTab, TabHost, relayout};
use crate::screens::Cx;
use crate::store::{self, Request, Slot};
use crate::theme::{DT_WORDBREAK, FontId, px, theme};
use briareus_core::envoyer::{Account, Deployment, Project, Server};
use briareus_core::json::Json;
use windows::Win32::Foundation::POINT;

const ACCOUNT: i32 = 0;
const PROJECT: i32 = 1;
const DEPLOY: i32 = 2;
const DETAIL: i32 = 3;
const BACK: i32 = 4;

pub fn offered() -> bool {
    store::supports("envoyer_accounts") && store::supports("envoyer_projects")
}

fn can_deploy() -> bool {
    store::can_manage() && store::supports("deploy_envoyer_project")
}

pub struct ProjectEnvoyer {
    repo: String,
    host: TabHost<Self>,
    base: i32,
    accounts: Option<Result<Vec<Account>, String>>,
    account: Option<i64>,
    projects: Option<Result<Vec<Project>, String>>,
    project: Option<i64>,
    project_detail: Option<Result<Project, String>>,
    servers: Option<Result<Vec<Server>, String>>,
    history: Option<Result<Vec<Deployment>, String>>,
    detail: Option<i64>,
    deployment: Option<Result<Deployment, String>>,
    deploy_notice: Option<String>,
    req_accounts: Slot,
    req_projects: Slot,
    req_project: Slot,
    req_servers: Slot,
    req_history: Slot,
    req_detail: Slot,
    req_deploy: Slot,
}

impl ProjectEnvoyer {
    pub fn new(repo: &str, host: TabHost<Self>, base: i32) -> Self {
        Self {
            repo: repo.into(), host, base, accounts: None, account: None, projects: None, project: None,
            project_detail: None, servers: None, history: None, detail: None, deployment: None, deploy_notice: None,
            req_accounts: None, req_projects: None, req_project: None, req_servers: None, req_history: None,
            req_detail: None, req_deploy: None,
        }
    }

    fn args(&self) -> Json {
        let mut args = Json::object();
        args.set("repo", self.repo.as_str());
        if let Some(id) = self.account {
            args.set("id", id.to_string());
        }
        if let Some(id) = self.project {
            args.set("project", id.to_string());
        }
        args
    }

    fn selected_project(&self) -> Option<&Project> {
        let id = self.project?;
        if let Some(Ok(project)) = &self.project_detail {
            return Some(project);
        }
        self.projects.as_ref()?.as_ref().ok()?.iter().find(|p| p.id == id)
    }

    fn load_accounts(&mut self, cx: &Cx) {
        if !offered() {
            return;
        }
        let mut args = Json::object();
        args.set("repo", self.repo.as_str());
        self.req_accounts = Some(store::call("envoyer_accounts", args, 0, self.host.deliver(cx, |tab, cx, req: Request| {
            tab.req_accounts = None;
            tab.accounts = Some(req.result.as_ref().map(Account::parse_list).ok_or_else(|| req.error_text()));
            if let Some(Ok(accounts)) = &tab.accounts {
                if tab.account.is_some_and(|id| accounts.iter().any(|a| a.id == id)) {
                    tab.load_projects(cx);
                } else {
                    tab.select_account(cx, None);
                }
            }
            relayout(cx);
        })));
    }

    fn select_account(&mut self, cx: &Cx, id: Option<i64>) {
        self.account = id;
        self.projects = None;
        self.req_projects = None;
        self.select_project(cx, None);
        self.load_projects(cx);
    }

    fn load_projects(&mut self, cx: &Cx) {
        if self.account.is_none() || !store::supports("envoyer_projects") {
            return;
        }
        self.req_projects = Some(store::call("envoyer_projects", self.args(), 0, self.host.deliver(cx, |tab, cx, req: Request| {
            tab.req_projects = None;
            tab.projects = Some(req.result.as_ref().map(Project::parse_list).ok_or_else(|| req.error_text()));
            if let Some(Ok(projects)) = &tab.projects {
                if tab.project.is_some_and(|id| projects.iter().any(|p| p.id == id)) {
                    tab.load_project(cx);
                } else {
                    tab.select_project(cx, None);
                }
            }
            relayout(cx);
        })));
    }

    fn select_project(&mut self, cx: &Cx, id: Option<i64>) {
        self.project = id;
        self.project_detail = None;
        self.servers = None;
        self.history = None;
        self.req_project = None;
        self.req_servers = None;
        self.req_history = None;
        self.detail = None;
        self.deployment = None;
        self.req_detail = None;
        self.deploy_notice = None;
        self.load_project(cx);
    }

    fn load_project(&mut self, cx: &Cx) {
        let Some(id) = self.project else { return };
        if store::supports("envoyer_project") {
            self.req_project = Some(store::call("envoyer_project", self.args(), 0, self.host.deliver(cx, move |tab, cx, req: Request| {
                tab.req_project = None;
                tab.project_detail = Some(req.result.as_ref().and_then(|r| Project::parse(r.get("project")))
                    .filter(|project| project.id == id).ok_or_else(|| req.error_or_unexpected()));
                relayout(cx);
            })));
        }
        if store::supports("envoyer_servers") {
            self.req_servers = Some(store::call("envoyer_servers", self.args(), 0, self.host.deliver(cx, |tab, cx, req: Request| {
                tab.req_servers = None;
                tab.servers = Some(req.result.as_ref().map(Server::parse_list).ok_or_else(|| req.error_text()));
                relayout(cx);
            })));
        }
        self.load_history(cx);
    }

    fn load_history(&mut self, cx: &Cx) {
        if store::supports("envoyer_deployments") {
            self.req_history = Some(store::call("envoyer_deployments", self.args(), 0, self.host.deliver(cx, |tab, cx, req: Request| {
                tab.req_history = None;
                tab.history = Some(req.result.as_ref().map(Deployment::parse_list).ok_or_else(|| req.error_text()));
                relayout(cx);
            })));
        }
    }

    fn load_detail(&mut self, cx: &Cx) {
        let Some(id) = self.detail.filter(|_| store::supports("envoyer_deployment")) else { return };
        let mut args = self.args();
        args.set("deployment", id.to_string());
        self.req_detail = Some(store::call("envoyer_deployment", args, 0, self.host.deliver(cx, move |tab, cx, req: Request| {
            tab.req_detail = None;
            tab.deployment = Some(req.result.as_ref().and_then(|r| Deployment::parse(r.get("deployment")))
                .filter(|deployment| deployment.id == id).ok_or_else(|| req.error_or_unexpected()));
            relayout(cx);
        })));
    }

    fn deploy_ready(&self) -> bool {
        can_deploy() && self.req_deploy.is_none() && self.req_project.is_none()
            && self.req_projects.is_none() && self.req_accounts.is_none() && self.selected_project().is_some()
    }

    fn deploy(&mut self, cx: &Cx) {
        if !self.deploy_ready() {
            return;
        }
        let Some(project) = self.selected_project() else { return };
        let account = self.accounts.as_ref().and_then(|r| r.as_ref().ok())
            .and_then(|accounts| accounts.iter().find(|a| Some(a.id) == self.account));
        let Some(account) = account else { return };
        let branch = if project.branch.is_empty() { "the default branch" } else { &project.branch };
        let message = format!("Deploy {branch} for {} (Envoyer project #{}) using {}?", project.name, project.id, account.label);
        if !app::confirm("Deploy with Envoyer?", &message, Some("Deploy"), true) || !cx.screen().is_live() || !self.deploy_ready() {
            return;
        }
        self.deploy_notice = None;
        self.req_deploy = Some(store::call("deploy_envoyer_project", self.args(), 0, self.host.deliver(cx, |tab, cx, req: Request| {
            tab.req_deploy = None;
            if req.result.as_ref().is_some_and(|r| r.get("ok").bool_is(true)) {
                tab.deploy_notice = Some("Envoyer queued the deployment.".into());
                tab.load_history(cx);
            } else if req.ok {
                tab.deploy_notice = Some(req.error_or_unexpected());
            } else {
                store::request_write_error_into(&mut tab.deploy_notice, &req);
            }
            relayout(cx);
        })));
        relayout(cx);
    }

    fn layout_detail(&self, doc: &mut Doc, w: i32, id: i64) {
        doc.button(0, 0, "Back to history", ButtonStyle::Plain, self.base + BACK, 0, true);
        doc.section(0, w, &format!("Deployment #{id}"));
        match &self.deployment {
            Some(Ok(row)) => {
                for (label, value) in [
                    ("Status", &row.status), ("Branch", &row.branch), ("Commit", &row.hash), ("Author", &row.author),
                    ("Message", &row.message), ("Created", &row.created_at), ("Updated", &row.updated_at),
                ] {
                    if !value.is_empty() {
                        doc.labeled(0, w, label, value, theme().ink);
                    }
                }
                if !row.processes.is_empty() {
                    doc.section(0, w, "Deployment steps");
                    for step in &row.processes {
                        let line = format!("{} · {} · {}", step.name, step.server, step.status);
                        doc.text(0, w, &line, FontId::Callout, theme().ink, DT_WORDBREAK);
                    }
                }
            }
            Some(Err(error)) => { doc.notice(0, w, error); }
            None => { doc.loading(0, w, None); }
        }
    }
}

impl ProjectTab for ProjectEnvoyer {
    fn open(&mut self, cx: &Cx) {
        if self.accounts.is_none() && self.req_accounts.is_none() {
            self.load_accounts(cx);
        }
    }

    fn refresh(&mut self, cx: &Cx) {
        if self.req_deploy.is_some() {
            return;
        }
        if self.detail.is_some() {
            self.load_detail(cx);
        } else {
            self.load_accounts(cx);
        }
        relayout(cx);
    }

    fn layout(&mut self, _cx: &Cx, doc: &mut Doc, w: i32) {
        if !offered() {
            return;
        }
        if let Some(id) = self.detail.filter(|_| store::supports("envoyer_deployment")) {
            self.layout_detail(doc, w, id);
            return;
        }
        doc.section(0, w, "Envoyer accounts");
        match &self.accounts {
            Some(Ok(accounts)) if accounts.is_empty() => {
                doc.empty_state(0, w, '\u{E7B8}', "No Envoyer accounts are available to this repository.", None);
            }
            Some(Ok(accounts)) => {
                for (i, a) in accounts.iter().enumerate() {
                    let style = if self.account == Some(a.id) { ButtonStyle::Prominent } else { ButtonStyle::Bordered };
                    doc.button(0, w, &a.label, style, self.base + ACCOUNT, i as isize, self.req_deploy.is_none());
                    doc.space(px(4));
                }
            }
            Some(Err(error)) => { doc.notice(0, w, error); }
            None => { doc.loading(0, w, Some("Loading Envoyer accounts…")); }
        }
        if self.account.is_some() {
            doc.section(0, w, "Envoyer projects");
            match &self.projects {
                Some(Ok(projects)) if projects.is_empty() => {
                    doc.empty_state(0, w, '\u{E7B8}', "No Envoyer projects found.", None);
                }
                Some(Ok(projects)) => {
                    for (i, p) in projects.iter().enumerate() {
                        let style = if self.project == Some(p.id) { ButtonStyle::Prominent } else { ButtonStyle::Bordered };
                        let label = if p.repository.is_empty() { p.name.clone() } else { format!("{} · {}", p.name, p.repository) };
                        doc.button(0, w, &label, style, self.base + PROJECT, i as isize, self.req_deploy.is_none());
                        doc.space(px(4));
                    }
                }
                Some(Err(error)) => { doc.notice(0, w, error); }
                None => { doc.loading(0, w, Some("Loading Envoyer projects…")); }
            }
        }
        let Some(project) = self.selected_project() else { return };
        doc.section(0, w, &project.name);
        if let Some(Err(error)) = &self.project_detail {
            doc.notice(0, w, error);
        }
        if !project.branch.is_empty() {
            doc.labeled(0, w, "Default branch", &project.branch, theme().ink);
        }
        if can_deploy() {
            let label = if self.req_deploy.is_some() { "Requesting deployment…" } else { "Deploy" };
            doc.button(0, 0, label, ButtonStyle::Prominent, self.base + DEPLOY, 0, self.deploy_ready());
        }
        if let Some(note) = &self.deploy_notice {
            doc.notice(0, w, note);
        }
        if store::supports("envoyer_servers") {
            doc.section(0, w, "Servers");
            match &self.servers {
                Some(Ok(servers)) if servers.is_empty() => {
                    doc.empty_state(0, w, '\u{E7B8}', "No servers found.", None);
                }
                Some(Ok(servers)) => {
                    for server in servers {
                        let line = format!("{} · {} · {}", server.name, server.host, server.status);
                        doc.text(0, w, &line, FontId::Callout, theme().ink, DT_WORDBREAK);
                    }
                }
                Some(Err(error)) => { doc.notice(0, w, error); }
                None => { doc.loading(0, w, Some("Loading servers…")); }
            }
        }
        if store::supports("envoyer_deployments") {
            doc.section(0, w, "Deployment history");
            match &self.history {
                Some(Ok(history)) if history.is_empty() => {
                    doc.empty_state(0, w, '\u{E7B8}', "No Envoyer deployments found.", None);
                }
                Some(Ok(history)) => {
                    for (i, row) in history.iter().enumerate() {
                        let text = format!("#{} · {} · {} · {}", row.id, row.status, row.branch, row.created_at);
                        if store::supports("envoyer_deployment") {
                            doc.button(0, w, &text, ButtonStyle::Bordered, self.base + DETAIL, i as isize, self.req_deploy.is_none());
                        } else {
                            doc.text(0, w, &text, FontId::Callout, theme().ink, DT_WORDBREAK);
                        }
                        if !row.message.is_empty() {
                            doc.text(0, w, &row.message, FontId::Caption, theme().muted, DT_WORDBREAK);
                        }
                    }
                }
                Some(Err(error)) => { doc.notice(0, w, error); }
                None => { doc.loading(0, w, Some("Loading deployment history…")); }
            }
        }
    }

    fn action(&mut self, cx: &Cx, action: i32, arg: isize, _pt: POINT) -> bool {
        let action = action - self.base;
        if !(ACCOUNT..=BACK).contains(&action) {
            return false;
        }
        if !offered() || self.req_deploy.is_some() {
            return true;
        }
        let i = arg as usize;
        match action {
            ACCOUNT => {
                if let Some(account) = self.accounts.as_ref().and_then(|r| r.as_ref().ok()).and_then(|a| a.get(i))
                    && self.account != Some(account.id)
                {
                    self.select_account(cx, Some(account.id));
                }
            }
            PROJECT => {
                if let Some(project) = self.projects.as_ref().and_then(|r| r.as_ref().ok()).and_then(|p| p.get(i))
                    && self.project != Some(project.id)
                {
                    self.select_project(cx, Some(project.id));
                }
            }
            DEPLOY => self.deploy(cx),
            DETAIL if store::supports("envoyer_deployments") && store::supports("envoyer_deployment") => {
                if let Some(row) = self.history.as_ref().and_then(|r| r.as_ref().ok()).and_then(|h| h.get(i)) {
                    self.detail = Some(row.id);
                    self.deployment = None;
                    self.load_detail(cx);
                    if let Some(pane) = cx.pane() {
                        pane.scroll_to_top();
                    }
                }
            }
            BACK => {
                self.detail = None;
                self.req_detail = None;
                self.deployment = None;
            }
            _ => {}
        }
        relayout(cx);
        true
    }

    fn can_leave(&mut self, _cx: &Cx) -> bool {
        self.req_deploy.is_none()
    }
}
