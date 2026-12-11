//! Port of app/screen_settings_loading.c: reading the sidebar's lists, telling it when a form changed one, and moving
//! a project up or down.

use super::{
    SettingsScreen, current, envoyer, external, forge, github_list, is_form_id, is_store_client, project, publish_project_rows,
    row_id, rows, ssh, store_client, store_device, store_permission, with_settings,
};
use crate::app;
use crate::screens::Cx;
use crate::store::{self, Request};
use briareus_core::json::Json;
use std::sync::Arc;

fn mcp_done(s: &mut SettingsScreen, cx: &Cx, req: Request) {
    if !is_store_client(&s.mcp_account) || !external::mcp_settings_supported("settings_mcp_servers") {
        return;
    }
    s.mcp_loaded = true;
    match req.result.as_ref().filter(|r| req.ok && r.get("servers").is_array()) {
        Some(result) => {
            s.mcp_error = None;
            s.mcp = result.clone();
        }
        None => {
            s.mcp_error = Some("MCP servers could not be loaded. Refresh Settings or reconnect.".to_string());
            s.mcp = Json::object();
        }
    }
    cx.relayout();
}

pub fn mcp_load(s: &mut SettingsScreen, cx: &Cx) {
    if !is_store_client(&s.mcp_account) {
        s.req_mcp = None;
        s.mcp_account = store_client();
        s.mcp = Json::object();
        s.mcp_loaded = false;
        s.mcp_error = None;
    }
    if store::is_pending(&s.req_mcp) || !external::mcp_settings_supported("settings_mcp_servers") {
        return;
    }
    s.req_mcp = Some(store::call("settings_mcp_servers", Json::object(), 0, cx.deliver(mcp_done)));
}

/// The MCP form saved or deleted a server: read the list again (C `settings_mcp_changed`).
pub fn settings_mcp_changed() {
    with_settings(|s, cx| {
        s.req_mcp = None;
        mcp_load(s, cx);
    });
}

fn mail_prepare(s: &mut SettingsScreen) {
    if is_store_client(&s.mail_client) {
        return;
    }
    s.req_mail = None;
    s.mail_client = store_client();
    s.mail = Json::object();
    s.mail_loaded = false;
    s.mail_error = None;
}

fn mail_done(s: &mut SettingsScreen, cx: &Cx, req: Request) {
    if !is_store_client(&s.mail_client) || !external::mail_settings_offered() {
        return;
    }
    s.mail_loaded = true;
    match req.result.as_ref().filter(|r| req.ok && r.get("accounts").is_array()) {
        Some(result) => {
            s.mail_error = None;
            s.mail = result.clone();
        }
        None => {
            s.mail_error = Some("Mail accounts could not be loaded. Refresh Settings or reconnect.".to_string());
            s.mail = Json::object();
        }
    }
    cx.relayout();
}

pub fn mail_load(s: &mut SettingsScreen, cx: &Cx) {
    if !external::mail_settings_offered() {
        return;
    }
    mail_prepare(s);
    if store::is_pending(&s.req_mail) || s.mail_loaded {
        return;
    }
    s.req_mail = Some(store::call("settings_mail_accounts", Json::object(), 0, cx.deliver(mail_done)));
}

/// The Settings menu's mail rows, from a list the detail screen just read; `None` asks the menu to read again
/// (C `settings_mail_changed`).
pub fn settings_mail_changed(list: Option<&Json>) {
    if current().is_none() || !external::mail_settings_offered() {
        return;
    }
    let list = list.cloned();
    with_settings(move |s, cx| {
        if let Some(list) = list.filter(|l| l.get("accounts").is_array())
            && is_store_client(&s.mail_client)
        {
            s.req_mail = None;
            s.mail = list;
            s.mail_loaded = true;
            s.mail_error = None;
            cx.relayout();
            return;
        }
        s.req_mail = None;
        s.mail_loaded = false;
        mail_load(s, cx);
    });
}

fn settings_done(s: &mut SettingsScreen, cx: &Cx, req: Request) {
    if !projects_current(s) {
        return;
    }
    s.loaded = true;
    if !req.ok {
        store::request_error_into(&mut s.error, &req);
        cx.relayout();
        return;
    }
    s.error = None;
    let result = req.result.unwrap_or_default();
    let mut projects = Json::object();
    projects.set("list", result.get("projects").clone());
    projects.set("defaults", result.get("defaults").clone());
    s.projects = projects;
    publish_project_rows(s);
    cx.relayout();
    if req.operation == "projects" {
        return;
    }
    // The dashboard's settings page opens on its first project, or on a new one when there is none; so does this,
    // unless a settings form is already up.
    let Some(detail) = app::detail_pane() else { return };
    if detail.root().is_some_and(|root| is_form_id(root.id())) {
        return;
    }
    if rows::settings_rows(s).count() > 0 {
        rows::open_row(s, 0);
    } else if store::supports("settings_projects") {
        let defaults = s.projects.get("defaults").clone();
        app::show_detail(project::project_settings_screen_new(None, Some(&defaults)));
    }
}

fn ssh_done(s: &mut SettingsScreen, cx: &Cx, req: Request) {
    if !is_store_client(&s.ssh_account) || s.ssh_device != store_device() {
        return;
    }
    s.ssh_loaded = true;
    if !req.ok {
        store::request_error_into(&mut s.ssh_error, &req);
        cx.relayout();
        return;
    }
    s.ssh_error = None;
    let result = req.result.unwrap_or_default();
    let mut ssh = Json::object();
    ssh.set("list", result.get("servers").clone());
    ssh.set("defaults", result.get("defaults").clone());
    s.ssh = ssh;
    cx.relayout();
}

pub fn ssh_load(s: &mut SettingsScreen, cx: &Cx) {
    if !is_store_client(&s.ssh_account) || s.ssh_device != store_device() {
        s.req_ssh = None;
        s.ssh_account = store_client();
        s.ssh_device = store_device();
        s.ssh = Json::object();
        s.ssh_loaded = false;
        s.ssh_error = None;
    }
    if store::is_pending(&s.req_ssh) || !store::supports("settings_ssh_servers") {
        s.ssh_loaded = true;
        return;
    }
    s.req_ssh = Some(store::call("settings_ssh_servers", Json::object(), 0, cx.deliver(ssh_done)));
}

fn forge_done(s: &mut SettingsScreen, cx: &Cx, req: Request) {
    s.forge_loaded = true;
    if !req.ok {
        store::request_error_into(&mut s.forge_error, &req);
        cx.relayout();
        return;
    }
    s.forge_error = None;
    let result = req.result.unwrap_or_default();
    let mut forge = Json::object();
    forge.set("list", result.get("accounts").clone());
    forge.set("defaults", result.get("defaults").clone());
    s.forge = forge;
    cx.relayout();
}

pub fn forge_load(s: &mut SettingsScreen, cx: &Cx) {
    if store::is_pending(&s.req_forge) || !store::supports("settings_forge_accounts") {
        s.forge_loaded = true;
        return;
    }
    s.req_forge = Some(store::call("settings_forge_accounts", Json::object(), 0, cx.deliver(forge_done)));
}

fn projects_operation() -> Option<&'static str> {
    if store::supports("settings_projects") {
        return Some("settings_projects");
    }
    rows::project_accounts_offered().then_some("projects")
}

/// Whether the project list was read on this connection, device, permission and route.
pub fn projects_current(s: &SettingsScreen) -> bool {
    let same = match &s.projects_client {
        Some(client) => store::connection_matches(client, s.projects_device.as_deref(), s.projects_permission.as_deref()),
        None => store_client().is_none() && s.projects_device == store_device() && s.projects_permission == store_permission(),
    };
    same && s.projects_operation == projects_operation()
}

pub fn projects_load(s: &mut SettingsScreen, cx: &Cx) {
    if !projects_current(s) {
        s.req = None;
        s.req_order = None;
        s.projects_client = store_client();
        s.projects_device = store_device();
        s.projects_permission = store_permission();
        s.projects_operation = projects_operation();
        s.projects = Json::object();
        publish_project_rows(s);
        s.loaded = false;
        s.error = None;
    }
    if store::is_pending(&s.req) {
        return;
    }
    let Some(operation) = s.projects_operation else {
        s.loaded = true;
        return;
    };
    let client = s.projects_client.clone();
    let done = cx.deliver(move |s: &mut SettingsScreen, cx: &Cx, req: Request| {
        // C: `req->client != s->projects_client`.
        if same_client(&client, &s.projects_client) {
            settings_done(s, cx, req);
        }
    });
    s.req = Some(store::call(operation, Json::object(), 0, done));
}

fn same_client(a: &Option<Arc<briareus_core::api::ApiClient>>, b: &Option<Arc<briareus_core::api::ApiClient>>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
        (None, None) => true,
        _ => false,
    }
}

fn providers_done(s: &mut SettingsScreen, cx: &Cx, req: Request) {
    s.providers_loaded = true;
    if !req.ok {
        store::request_error_into(&mut s.providers_error, &req);
        cx.relayout();
        return;
    }
    s.providers_error = None;
    let result = req.result.unwrap_or_default();
    let mut providers = Json::object();
    providers.set("list", result.get("providers").clone());
    providers.set("defaults", result.get("defaults").clone());
    s.providers = providers;
    cx.relayout();
    // After a delete the first provider left opens in its place, as a project's delete opens the first project left.
    if !s.open_first_provider {
        return;
    }
    s.open_first_provider = false;
    if app::detail_pane().and_then(|p| p.root()).is_some_and(|root| is_form_id(root.id())) {
        return;
    }
    if rows::provider_rows(s).count() > 0 {
        rows::open_provider(s, 0);
    } else {
        let defaults = s.providers.get("defaults").clone();
        app::show_detail(external::provider_settings_screen_new(None, Some(&defaults)));
    }
}

pub fn providers_load(s: &mut SettingsScreen, cx: &Cx) {
    if store::is_pending(&s.req_providers) || !store::supports("settings_providers") {
        s.providers_loaded = true;
        return;
    }
    s.req_providers = Some(store::call("settings_providers", Json::object(), 0, cx.deliver(providers_done)));
}

/// The settings sidebar reads the providers again, after one was saved, cloned, deleted or logged in; `open_first`
/// opens the first one left (C `settings_providers_changed`).
pub fn settings_providers_changed(open_first: bool) {
    with_settings(move |s, cx| {
        s.open_first_provider = open_first;
        s.req_providers = None;
        providers_load(s, cx);
    });
}

pub fn settings_load(s: &mut SettingsScreen, cx: &Cx) {
    projects_load(s, cx);
    ssh_load(s, cx);
    forge_load(s, cx);
    envoyer::load(s, cx);
    github_list::github_load(s, cx);
    mcp_load(s, cx);
    mail_load(s, cx);
}

/// The settings sidebar reads the projects again, after one was saved, cloned or deleted (C
/// `settings_projects_changed`; the form's own id is what the sidebar highlights, so `select_id` is unused).
pub fn settings_projects_changed(_select_id: i32) {
    with_settings(|s, cx| {
        s.req = None;
        projects_load(s, cx);
        // Project deletion/rename can change assignments; do not offer the old account snapshot during a refresh.
        s.github = Json::Null;
        s.github_loaded = false;
        s.github_error = None;
        github_list::github_changed_list();
    });
}

/// An SSH server was saved or deleted: every SSH list and the sidebar read again (C
/// `screen_settings_settings_ssh_changed`).
pub fn settings_ssh_changed() {
    external::servers_ssh_changed();
    with_settings(|s, cx| {
        s.req_ssh = None;
        ssh_load(s, cx);
    });
}

pub fn ssh_rows(s: &SettingsScreen) -> &Json {
    s.ssh.get("list")
}

pub fn ssh_open_row(s: &mut SettingsScreen, index: usize) {
    if !is_store_client(&s.ssh_account) || s.ssh_device != store_device() {
        return;
    }
    let row = ssh_rows(s).at(index).clone();
    if row.is_object() {
        let defaults = s.ssh.get("defaults").clone();
        app::show_detail(ssh::ssh_settings_screen_new(Some(&row), Some(&defaults)));
    }
}

/// A Forge account was saved or deleted (C `screen_settings_settings_forge_changed`).
pub fn settings_forge_changed() {
    with_settings(|s, cx| {
        s.req_forge = None;
        forge_load(s, cx);
    });
}

pub fn forge_rows(s: &SettingsScreen) -> &Json {
    s.forge.get("list")
}

pub fn forge_open_row(s: &mut SettingsScreen, index: usize) {
    let row = forge_rows(s).at(index).clone();
    if row.is_object() {
        let defaults = s.forge.get("defaults").clone();
        app::show_detail(forge::forge_settings_screen_new(Some(&row), Some(&defaults)));
    }
}

fn order_done(s: &mut SettingsScreen, cx: &Cx, req: Request) {
    if !projects_current(s) {
        return;
    }
    if !req.ok {
        store::request_error_into(&mut s.error, &req);
    } else if let Some(list) = req.result.as_ref().map(|r| r.get("projects")).filter(|l| l.is_array()) {
        s.projects.set("list", list.clone());
        publish_project_rows(s);
        s.error = None;
    }
    cx.relayout();
}

/// Moves a project up or down the list, which is also the order the dashboard's sidebar and composer use.
pub fn settings_move(s: &mut SettingsScreen, cx: &Cx, index: usize, delta: i32) {
    let rows = rows::settings_rows(s);
    let n = rows.count();
    if store::is_pending(&s.req_order) || index >= n || !projects_current(s) {
        return;
    }
    if (delta < 0 && index == 0) || (delta > 0 && index + 1 >= n) {
        return;
    }
    let other = if delta < 0 { index - 1 } else { index + 1 };
    let mut ids = Json::array();
    for i in 0..n {
        let from = if i == index { other } else if i == other { index } else { i };
        ids.push(f64::from(row_id(rows.at(from))));
    }
    let mut args = Json::object();
    args.set("ids", ids);
    let client = s.projects_client.clone();
    let done = cx.deliver(move |s: &mut SettingsScreen, cx: &Cx, req: Request| {
        if same_client(&client, &s.projects_client) {
            order_done(s, cx, req);
        }
    });
    s.req_order = Some(store::call("order_projects", args, 0, done));
    cx.relayout(); // the arrows are off until the server answers
}
