//! Port of app/screen_settings_github_list.c: the sidebar's GitHub accounts, read through /settings/github/accounts
//! on the connection and device they belong to, and whether a GitHub account form is still theirs.

use super::github::github_settings_screen_new;
use super::github_internal::GithubForm;
use super::internal::*;
use super::rows::{project_row, section_title};
use super::{SettingsScreen, is_store_client, store_client, store_device, with_settings};
use crate::app;
use crate::doc::{Doc, ItemPaint};
use crate::screens::Cx;
use crate::store::{self, Request};
use crate::theme::{DT_END_ELLIPSIS, DT_LEFT, DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK, FontId, px, theme};
use briareus_core::api::ApiClient;
use briareus_core::github_account::{github_account_projects, github_account_scopes};
use briareus_core::json::Json;
use std::sync::Arc;
use windows::Win32::Foundation::RECT;

/// Whether this token may list the GitHub accounts (C `screen_settings_github_offered`).
pub fn github_offered() -> bool {
    store::supports("settings_github_accounts")
}

impl GithubForm {
    /// Whether the form still belongs to the connection and device it was opened on (C
    /// `screen_settings_github_current`).
    pub(crate) fn current(&self) -> bool {
        is_store_client(&self.client) && self.device == store_device() && github_offered()
    }
}

/// A GitHub account form's id (C `screen_settings_github_form_id`).
pub fn github_form_id(id: f64) -> String {
    if id != 0.0 { format!("settings-github:{id:.0}") } else { "settings-github:new".to_string() }
}

fn same_client(a: &Option<Arc<ApiClient>>, b: &Option<Arc<ApiClient>>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
        (None, None) => true,
        _ => false,
    }
}

fn github_done(s: &mut SettingsScreen, cx: &Cx, req: Request, client: Option<Arc<ApiClient>>) {
    // C: `req->client != s->github_client || req->client != g_store.client`.
    if !same_client(&client, &s.github_client) || !is_store_client(&client) {
        return;
    }
    if s.github_device != store_device() || !github_offered() {
        return;
    }
    s.github_loaded = true;
    let accounts_ok = req.ok && req.result.as_ref().is_some_and(|r| r.get("accounts").is_array());
    if !accounts_ok {
        s.github_error = Some(req.error_or_unexpected());
    } else {
        s.github_error = None;
        let mut github = req.result.unwrap_or_default();
        if let Some(accounts) = github.get_mut("accounts").and_then(Json::as_array_mut) {
            for account in accounts {
                account.remove("token");
            }
        }
        s.github = github;
    }
    cx.relayout();
}

/// Reads the accounts for the sidebar (C `screen_settings_github_load`).
pub fn github_load(s: &mut SettingsScreen, cx: &Cx) {
    if !is_store_client(&s.github_client) || s.github_device != store_device() {
        s.req_github = None;
        s.github_client = store_client();
        s.github_device = store_device();
        s.github = Json::Null;
        s.github_loaded = false;
        s.github_error = None;
    }
    if store::is_pending(&s.req_github) || !github_offered() {
        return;
    }
    let client = s.github_client.clone();
    let done = cx.deliver(move |s: &mut SettingsScreen, cx: &Cx, req: Request| github_done(s, cx, req, client));
    s.req_github = Some(store::call("settings_github_accounts", Json::object(), 0, done));
}

/// An account (or the projects) changed: the sidebar reads the accounts again (C `screen_settings_github_changed_list`).
pub fn github_changed_list() {
    with_settings(|s, cx| {
        s.req_github = None;
        github_load(s, cx);
    });
}

/// Opens account `index` of the list, or a new one for -1 (C `screen_settings_github_open`).
pub fn github_open(s: &mut SettingsScreen, _cx: &Cx, index: isize) {
    if !github_offered() || !is_store_client(&s.github_client) || s.github_device != store_device() {
        return;
    }
    if index < 0 {
        if store::supports("create_github_account") {
            app::show_detail(github_settings_screen_new(None, None));
        }
        return;
    }
    let row = s.github.get("accounts").at(index as usize).clone();
    if row.is_object() {
        app::show_detail(github_settings_screen_new(Some(&row), None));
    }
}

/// One account's row: its label, login, projects and scopes (C `GithubRow`).
struct GithubRow {
    lines: [String; 4],
    selected: bool,
}

/// The sidebar's GitHub accounts section (C `screen_settings_github_section`).
pub fn github_section(s: &SettingsScreen, doc: &mut Doc, w: i32, selected: Option<&str>) {
    if !github_offered() {
        return;
    }
    let t = theme();
    doc.space(px(8));
    section_title(doc, w, "GitHub accounts", None, if store::supports("create_github_account") { ACT_NEW_GITHUB } else { 0 });
    if selected == Some("settings-github:new") {
        let d = ProjectRowData { label: "New GitHub account".into(), repo: "not saved yet".into(), selected: true, ..Default::default() };
        project_row(doc, w, px(52), d, 0, 0);
    }
    if let Some(error) = &s.github_error {
        doc.notice(px(8), w - px(16), error);
    }
    if !is_store_client(&s.github_client) || !s.github_loaded {
        doc.loading(0, w, Some("Loading GitHub accounts\u{2026}"));
        return;
    }
    let rows = s.github.get("accounts");
    for (i, row) in rows.items().iter().enumerate() {
        let login = row.get("login").str_or("");
        let mut label = row.get("label").str_or(login).to_string();
        if label.is_empty() {
            label = login.to_string();
        }
        let d = GithubRow {
            lines: [label, format!("Verified login: {login}"), github_account_projects(row), github_account_scopes(row)],
            selected: selected == Some(github_form_id(super::ssh_row_id(row)).as_str()),
        };
        let tip = format!("{}\n{}\n{}", d.lines[1], d.lines[2], d.lines[3]);
        let paint: ItemPaint = Box::new(move |doc, it, cv, rc| {
            let t = theme();
            if d.selected || doc.item_hovered(it) {
                cv.fill_round_rect(rc, px(6), t.raise, t.raise);
            }
            let mut y = rc.top + px(6);
            for (i, line) in d.lines.iter().enumerate() {
                let h = px(if i > 0 { 18 } else { 22 });
                let mut lr = RECT { left: rc.left + px(8), top: y, right: rc.right - px(8), bottom: y + h };
                let (font, color) = if i > 0 { (FontId::Caption, t.muted) } else { (FontId::Subheadline, t.ink) };
                cv.draw_text(line, &mut lr, font, color, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
                y += h;
            }
        });
        let item = doc.custom(0, w, px(88), paint, ACT_OPEN_GITHUB, i as isize);
        if let Some(it) = doc.item_mut(item) {
            it.tip = Some(tip);
        }
    }
    if rows.count() == 0 && s.github_error.is_none() {
        doc.text(px(8), w - px(16), "No GitHub accounts yet.", FontId::Footnote, t.muted, DT_WORDBREAK);
    }
}
