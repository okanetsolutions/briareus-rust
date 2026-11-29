//! Port of app/project_forge.c: a project's Forge tab (see `internal` for what it shows). The accounts are read, then
//! each account's servers page by page, then the picked server's sites; `view` lays it all out, and a site opens in
//! place of its server's list (`site_stub`, standing in for app/forge_site*.c).

pub(crate) mod internal;
pub(crate) mod site_stub;
pub(crate) mod view;

pub use internal::ProjectForge;

use crate::doc::Doc;
use crate::project::{ProjectTab, TabHost, relayout};
use crate::screens::{Cx, HeaderInfo};
use crate::store::{self, Request};
use crate::theme::open_web_url;
use briareus_core::board::safe_web_url;
use briareus_core::json::Json;
use internal::*;
use site_stub::ForgeSite;
use std::collections::HashMap;
use windows::Win32::Foundation::{POINT, RECT};

/// The action numbers the tab uses from its `action_base` (C `PROJECT_FORGE_ACTIONS`).
pub const ACTIONS: i32 = 16;

const _: () = assert!(A_SITE_VIEW + site_stub::ACTIONS <= ACTIONS);

/// Whether this token may use the tab (C `project_forge_offered`): the Forge accounts and their servers and sites,
/// which need an Admin token.
pub fn offered() -> bool {
    store::supports("settings_forge_accounts") && store::supports("forge_servers") && store::supports("forge_sites")
}

/// A site's address as a page to open: Forge's `url` may come without a scheme, and a bare domain opens over HTTPS.
pub(crate) fn site_address(url: &str) -> String {
    if !safe_web_url(url) && !url.contains("://") { format!("https://{url}") } else { url.to_string() }
}

impl ProjectForge {
    /// C `PROJECT_FORGE_ACTIONS`.
    pub const ACTIONS: i32 = ACTIONS;

    /// C `project_forge_new`: the tab for `repo`, its actions from `action_base` up.
    pub fn new(repo: &str, host: TabHost<ProjectForge>, action_base: i32) -> ProjectForge {
        ProjectForge {
            repo: repo.to_string(),
            host,
            base: action_base,
            accounts: Vec::new(),
            servers: Vec::new(),
            walking: 0,
            pages: 0,
            loaded: false,
            error: None,
            req: None,
            selected: None,
            sites: HashMap::new(),
            incoming: None,
            site_pages: 0,
            sites_error: None,
            req_sites: None,
            site: None,
        }
    }

    /// The server on show (C `project_forge_selected_server`).
    pub(crate) fn selected_server(&self) -> Option<&Json> {
        let selected = self.selected.as_deref()?;
        self.servers.iter().find(|s| server_key(s) == selected)
    }

    /// The sites of the server on show, once read in full.
    pub(crate) fn selected_sites(&self) -> Option<&Vec<Json>> {
        self.sites.get(self.selected.as_deref()?)
    }

    fn servers_done(&mut self, cx: &Cx, req: Request) {
        self.req = None;
        let account = self.accounts.get(self.walking).cloned().unwrap_or(Json::Null);
        let label = account.get("label").str_nonempty().unwrap_or_else(|| account.get("organization").str().unwrap_or("")).to_string();
        if !req.ok {
            // One account's refusal (a revoked token, Forge rate limiting) leaves the others' servers listed.
            let why = req.error_text();
            let line = match &self.error {
                Some(e) => format!("{e}\n{label}: {why}"),
                None => format!("{label}: {why}"),
            };
            self.error = Some(line);
        } else {
            let result = req.result.unwrap_or(Json::Null);
            for row in result.get("servers").items() {
                if !row.is_object() {
                    continue;
                }
                let mut row = row.clone();
                row.set_num("_account", row_id(&account));
                row.set_str("_accountLabel", Some(&label));
                self.servers.push(row);
            }
            if let Some(next) = result.get("nextCursor").str_nonempty() {
                self.pages += 1;
                if self.pages < MAX_PAGES {
                    let next = next.to_string();
                    self.servers_next(cx, Some(&next));
                    relayout(cx);
                    return;
                }
            }
        }
        self.walking += 1;
        self.pages = 0;
        self.servers_next(cx, None);
        relayout(cx);
    }

    /// Reads the next page of the account being walked, or moves on to the next account; once every account is read,
    /// opens the first server unless one is picked.
    fn servers_next(&mut self, cx: &Cx, cursor: Option<&str>) {
        if let Some(account) = self.accounts.get(self.walking) {
            let mut args = Json::object();
            args.set_num("account", row_id(account));
            if let Some(cursor) = cursor {
                args.set_str("cursor", Some(cursor));
            }
            let done = self.host.deliver(cx, |p: &mut ProjectForge, cx, req: Request| p.servers_done(cx, req));
            self.req = Some(store::call("forge_servers", args, 0, done));
            return;
        }
        self.loaded = true;
        if self.selected_server().is_none()
            && let Some(first) = self.servers.first()
        {
            self.selected = Some(server_key(first));
        }
        self.sites_load(cx);
    }

    fn accounts_done(&mut self, cx: &Cx, req: Request) {
        self.req = None;
        if !req.ok {
            store::request_error_into(&mut self.error, &req);
            self.loaded = true;
            relayout(cx);
            return;
        }
        let result = req.result.unwrap_or(Json::Null);
        // Only an account with a token can be read; the server answers the others with a refusal.
        self.accounts = result.get("accounts").items().iter().filter(|a| !a.get("hasToken").bool_is(false)).cloned().collect();
        self.walking = 0;
        self.pages = 0;
        self.servers_next(cx, None);
        relayout(cx);
    }

    /// C `project_forge_load`: reads the accounts and their servers unless they are read or being read.
    pub(crate) fn load(&mut self, cx: &Cx) {
        if self.loaded || self.req.is_some() {
            return;
        }
        if !offered() {
            self.loaded = true;
            return;
        }
        self.error = None;
        self.servers.clear();
        let mut args = Json::object();
        args.set_str("repo", Some(&self.repo));
        let done = self.host.deliver(cx, |p: &mut ProjectForge, cx, req: Request| p.accounts_done(cx, req));
        self.req = Some(store::call("settings_forge_accounts", args, 0, done));
    }

    fn sites_done(&mut self, cx: &Cx, req: Request) {
        self.req_sites = None;
        let Some(server) = self.selected_server().cloned() else { return };
        if !req.ok {
            store::request_error_into(&mut self.sites_error, &req);
            self.incoming = None;
            relayout(cx);
            return;
        }
        let result = req.result.unwrap_or(Json::Null);
        self.incoming.get_or_insert_with(Vec::new).extend(result.get("sites").items().iter().cloned());
        if let Some(next) = result.get("nextCursor").str_nonempty() {
            self.site_pages += 1;
            if self.site_pages < MAX_PAGES {
                let next = next.to_string();
                self.sites_next(cx, &server, Some(&next));
                return;
            }
        }
        if let Some(selected) = self.selected.clone() {
            self.sites.insert(selected, self.incoming.take().unwrap_or_default());
        }
        relayout(cx);
    }

    fn sites_next(&mut self, cx: &Cx, server: &Json, cursor: Option<&str>) {
        let mut args = Json::object();
        args.set_num("account", server.get("_account").num_or(0.0));
        args.set_num("server", row_id(server));
        if let Some(cursor) = cursor {
            args.set_str("cursor", Some(cursor));
        }
        let done = self.host.deliver(cx, |p: &mut ProjectForge, cx, req: Request| p.sites_done(cx, req));
        self.req_sites = Some(store::call("forge_sites", args, 0, done));
    }

    /// Reads the sites of the server on show, unless they are read already.
    fn sites_load(&mut self, cx: &Cx) {
        let Some(server) = self.selected_server().cloned() else { return };
        if self.req_sites.is_some() || self.selected_sites().is_some() {
            return;
        }
        self.sites_error = None;
        self.incoming = Some(Vec::new());
        self.site_pages = 0;
        self.sites_next(cx, &server, None);
    }

    /// Closes the open site, unless its unsaved changes are kept; true when none is open any more.
    fn close_site(&mut self, cx: &Cx) -> bool {
        let Some(site) = &mut self.site else { return true };
        if !site.can_leave(cx) {
            return false;
        }
        site.destroy(cx);
        self.site = None;
        true
    }

    /// The [`TabHost`] of the site opened in this tab.
    fn site_host(&self) -> TabHost<ForgeSite> {
        let host = self.host.clone();
        TabHost::new(move |s| host.locate(s).and_then(|p| p.site.as_mut()))
    }

    fn scroll_to_top(cx: &Cx) {
        if let Some(pane) = cx.pane() {
            pane.scroll_to_top();
        }
    }
}

impl ProjectTab for ProjectForge {
    fn open(&mut self, cx: &Cx) {
        self.load(cx);
    }

    fn refresh(&mut self, cx: &Cx) {
        // With a site open, âŸ³ reads the site's open tab again.
        if let Some(site) = &mut self.site {
            site.refresh(cx);
            return;
        }
        self.req = None;
        self.req_sites = None;
        self.incoming = None;
        self.sites.clear();
        self.sites_error = None;
        self.loaded = false;
        self.load(cx);
    }

    fn layout(&mut self, cx: &Cx, doc: &mut Doc, w: i32) {
        self.layout_tab(cx, doc, w);
    }

    fn header(&mut self, cx: &Cx, info: &mut HeaderInfo) {
        let Some(server) = self.selected_server() else { return };
        let name = server.get("name").str_nonempty().unwrap_or("server");
        let detail = view::server_detail(server);
        if self.site.is_some() {
            info.subtitle = format!("Forge {name} \u{B7} {detail}");
            if let Some(site) = &mut self.site {
                site.header(cx, info);
            }
            return;
        }
        info.subtitle = match self.selected_sites() {
            Some(sites) => {
                let n = sites.len();
                format!("Forge {name} \u{B7} {detail} \u{B7} {n} site{}", if n == 1 { "" } else { "s" })
            }
            None => format!("Forge {name} \u{B7} {detail}"),
        };
    }

    fn place(&mut self, cx: &Cx, content: &RECT, scroll_y: i32, shown: bool) {
        if let Some(site) = &mut self.site {
            site.place(cx, content, scroll_y, shown);
        }
    }

    fn action(&mut self, cx: &Cx, action: i32, arg: isize, _pt: POINT) -> bool {
        if action < self.base || action >= self.base + ACTIONS {
            return false;
        }
        if let Some(site) = &mut self.site
            && site.action(cx, action, arg)
        {
            return true;
        }
        let index = usize::try_from(arg).ok();
        match action - self.base {
            A_BACK => {
                if self.close_site(cx) {
                    relayout(cx);
                    Self::scroll_to_top(cx);
                }
            }
            A_SERVER => {
                let Some(row) = index.and_then(|i| self.servers.get(i)).filter(|r| r.is_object()) else { return true };
                let key = server_key(row);
                if !self.close_site(cx) {
                    return true;
                }
                if self.selected.as_deref() != Some(key.as_str()) {
                    // The sites of the server left behind stop being read.
                    self.req_sites = None;
                    self.incoming = None;
                    self.sites_error = None;
                    self.selected = Some(key);
                    self.sites_load(cx);
                }
                relayout(cx);
            }
            A_SITE_PAGE => {
                let Some(server) = self.selected_server().filter(|s| s.is_object()).cloned() else { return true };
                let Some(site) = index.and_then(|i| self.selected_sites()?.get(i)).filter(|s| s.is_object()).cloned() else { return true };
                if !self.close_site(cx) {
                    return true;
                }
                let account = server.get("_account").num_or(0.0);
                self.site = Some(ForgeSite::new(self.site_host(), self.base + A_SITE_VIEW, account, &server, &site));
                relayout(cx);
                Self::scroll_to_top(cx);
            }
            A_OPEN_SITE => {
                let url = index.and_then(|i| self.selected_sites()?.get(i)).and_then(|s| s.get("url").str()).map(site_address);
                if let Some(url) = url {
                    open_web_url(&url);
                }
            }
            _ => {}
        }
        true
    }

    fn command(&mut self, cx: &Cx, id: i32, code: i32) -> bool {
        self.site.as_mut().is_some_and(|s| s.command(cx, id, code))
    }

    fn key(&mut self, cx: &Cx, vk: u32, ctrl: bool, _shift: bool) -> bool {
        self.site.as_mut().is_some_and(|s| s.key(cx, vk, ctrl))
    }

    fn can_leave(&mut self, cx: &Cx) -> bool {
        self.site.as_mut().is_none_or(|s| s.can_leave(cx))
    }

    fn destroy(&mut self, cx: &Cx) {
        self.req = None;
        self.req_sites = None;
        if let Some(mut site) = self.site.take() {
            site.destroy(cx);
        }
    }
}
