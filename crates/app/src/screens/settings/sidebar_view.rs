//! Port of app/screen_settings_sidebar_view.c: the settings sidebar's layout.

use super::internal::*;
use super::rows::{layout_move_arrows, paint_back, project_row, project_row_form_id, provider_row, section_title};
use super::server_admin::{ACT_OPEN_ADMIN, Section};
use super::{
    SettingsScreen, envoyer, external, forge_form_id, github_list, is_store_client, loading, personal_connections, row_id, rows, settings_unavailable,
    ssh_form_id, ssh_row_id, ssh_unavailable,
};
use crate::doc::{ButtonStyle, Doc, ItemPaint};
use crate::screens::Cx;
use crate::store;
use crate::theme::{DT_LEFT, DT_WORDBREAK, FontId, px, theme};

const ROW_H_UNITS: [i32; 4] = [6, 22, 18, 6];

fn row_h() -> i32 {
    ROW_H_UNITS.iter().map(|&u| px(u)).sum()
}

fn muted_text(doc: &mut Doc, w: i32, text: &str) {
    doc.text(px(8), w - px(16), text, FontId::Footnote, theme().muted, DT_WORDBREAK);
}

fn layout_server_admin(doc: &mut Doc, w: i32, selected: Option<&str>) {
    for (i, section) in Section::ALL.into_iter().enumerate().filter(|(_, section)| section.offered()) {
        doc.space(px(8));
        let style = if selected == Some(section.id()) { ButtonStyle::Prominent } else { ButtonStyle::Bordered };
        doc.button(px(8), w - px(16), section.title(), style, ACT_OPEN_ADMIN, i as isize, true);
    }
}

fn layout_mcp(s: &SettingsScreen, doc: &mut Doc, w: i32, selected: Option<&str>) {
    doc.space(px(18));
    let can_new = external::mcp_settings_supported("create_mcp_server") && is_store_client(&s.mcp_account) && s.mcp_loaded && s.mcp_error.is_none();
    section_title(doc, w, "MCP servers", None, if can_new { ACT_NEW_MCP } else { 0 });
    if let Some(error) = &s.mcp_error {
        doc.notice(px(8), w - px(16), error);
    }
    if !is_store_client(&s.mcp_account) || !s.mcp_loaded {
        doc.loading(0, w, Some("Loading MCP servers\u{2026}"));
        return;
    }
    let rows = s.mcp.get("servers");
    for (i, row) in rows.items().iter().enumerate() {
        let id = briareus_core::mcp::mcp_server_id(row);
        if id == 0.0 {
            continue;
        }
        let disabled = row.get("enabled").bool_is(false);
        let label = format!(
            "{} \u{00B7} {}{}",
            row.get("transport").str_or("http"),
            row.get("status").str_or("unchecked"),
            if disabled { " \u{00B7} disabled" } else { "" }
        );
        let screen_id = format!("settings-mcp:{id:.0}");
        let d = ProjectRowData {
            label: row.get("label").str_or("MCP server").to_string(),
            repo: label,
            enabled: !disabled && row.get("status").str() == Some("ready"),
            selected: selected == Some(screen_id.as_str()),
            movable: false,
        };
        project_row(doc, w, px(52), d, ACT_OPEN_MCP, i as isize);
    }
    if rows.count() == 0 && s.mcp_error.is_none() {
        muted_text(doc, w, "No MCP servers yet.");
    }
}

/// The SSH servers under the projects, as the web's settings sidebar lists them: each with its dot, label and project.
fn layout_ssh(s: &SettingsScreen, doc: &mut Doc, w: i32, selected: Option<&str>) {
    doc.space(px(8));
    let why = ssh_unavailable();
    section_title(doc, w, "SSH servers", None, if why.is_some() { 0 } else { ACT_NEW_SSH });
    if let Some(why) = why {
        doc.text(px(8), w - px(16), &why, FontId::Footnote, theme().muted, DT_LEFT | DT_WORDBREAK);
        return;
    }
    if let Some(error) = &s.ssh_error {
        doc.notice(px(8), w - px(16), error);
        doc.space(px(8));
    }
    let rows = loading::ssh_rows(s);
    for (i, row) in rows.items().iter().enumerate() {
        let label = row.get("label").str_nonempty().or_else(|| row.get("host").str_nonempty()).unwrap_or("SSH server");
        let id = ssh_form_id(ssh_row_id(row));
        let d = ProjectRowData {
            label: label.to_string(),
            repo: row.get("repo").str_or("").to_string(),
            enabled: !row.get("enabled").bool_is(false),
            selected: selected == Some(id.as_str()),
            movable: false,
        };
        project_row(doc, w, row_h(), d, ACT_OPEN_SSH, i as isize);
    }
    // A server being registered shows as its own row until it is saved.
    if selected == Some("settings-ssh:new") {
        let d = ProjectRowData { label: "New SSH server".into(), repo: "not saved yet".into(), selected: true, ..Default::default() };
        project_row(doc, w, row_h(), d, 0, 0);
    }
    if s.ssh_loaded && rows.count() == 0 && s.ssh_error.is_none() {
        muted_text(doc, w, "No SSH servers registered. \u{FF0B} New lets a project's sessions run commands on one, with approval.");
    }
    if !s.ssh_loaded {
        doc.loading(0, w, Some("Loading SSH servers\u{2026}"));
    }
}

/// The Forge accounts under the SSH servers: each with its dot (a token is stored), label, organization and projects.
fn layout_forge(s: &SettingsScreen, doc: &mut Doc, w: i32, selected: Option<&str>) {
    doc.space(px(8));
    section_title(doc, w, "Forge accounts", None, if store::supports("create_forge_account") { ACT_NEW_FORGE } else { 0 });
    if let Some(error) = &s.forge_error {
        doc.notice(px(8), w - px(16), error);
        doc.space(px(8));
    }
    let rows = loading::forge_rows(s);
    for (i, row) in rows.items().iter().enumerate() {
        let label = row.get("label").str_nonempty();
        let org = row.get("organization").str_nonempty();
        let repos = row.get("repos");
        let n = repos.count();
        let repo = match repos.at(0).str() {
            Some(first) if n == 1 => format!("{} \u{00B7} {first}", org.unwrap_or("")),
            _ => format!("{} \u{00B7} {n} projects", org.unwrap_or("")),
        };
        let id = forge_form_id(ssh_row_id(row));
        let d = ProjectRowData {
            label: label.or(org).unwrap_or("Forge account").to_string(),
            repo,
            enabled: row.get("hasToken").bool_is(true),
            selected: selected == Some(id.as_str()),
            movable: false,
        };
        project_row(doc, w, row_h(), d, ACT_OPEN_FORGE, i as isize);
    }
    // An account being added shows as its own row until it is saved.
    if selected == Some("settings-forge:new") {
        let d = ProjectRowData { label: "New Forge account".into(), repo: "not saved yet".into(), selected: true, ..Default::default() };
        project_row(doc, w, row_h(), d, 0, 0);
    }
    if s.forge_loaded && rows.count() == 0 && s.forge_error.is_none() {
        muted_text(doc, w, "No Forge accounts yet. \u{FF0B} New adds a Laravel Forge organization and the projects that may use it.");
    }
    if !s.forge_loaded {
        doc.loading(0, w, Some("Loading Forge accounts\u{2026}"));
    }
}

fn layout_slack(s: &SettingsScreen, doc: &mut Doc, w: i32, selected: Option<&str>) {
    use super::slack;
    section_title(doc, w, "Slack workspaces", None, if slack::can_create() { slack::ADD } else { 0 });
    if !s.slack.current() || !s.slack.loaded {
        doc.loading(0, w, Some("Loading Slack workspaces…"));
        return;
    }
    if let Some(error) = &s.slack.error {
        doc.notice(px(8), w - px(16), error);
    }
    for (i, workspace) in s.slack.rows.iter().enumerate() {
        let id = slack::form_id(workspace.id);
        let data = ProjectRowData {
            label: workspace.name().to_string(),
            repo: workspace.user.clone(),
            enabled: workspace.has_token,
            selected: selected == Some(id.as_str()),
            movable: false,
        };
        project_row(doc, w, row_h(), data, slack::OPEN, i as isize);
    }
    if s.slack.rows.is_empty() && s.slack.error.is_none() {
        muted_text(doc, w, "No Slack workspaces are connected.");
    }
}

/// Mail under This computer: each mailbox is a row, the way a project is, and ＋ New starts a sign-in.
fn layout_mail(s: &SettingsScreen, doc: &mut Doc, w: i32, selected: Option<&str>) {
    let mut can_new = s.mail_loaded && s.mail_error.is_none() && store::supports("connect_mail_account");
    if can_new {
        can_new = s.mail.get("providers").items().iter().any(|p| matches!(p.str(), Some("gmail" | "outlook")));
    }
    section_title(doc, w, "Mail", None, if can_new { ACT_NEW_MAIL } else { 0 });
    if let Some(error) = &s.mail_error {
        doc.notice(px(8), w - px(16), error);
        doc.space(px(8));
    }
    if !s.mail_loaded {
        doc.loading(0, w, Some("Loading mail accounts\u{2026}"));
        return;
    }
    let rows = s.mail.get("accounts");
    for (i, row) in rows.items().iter().enumerate() {
        let id = row.get("id").int_or(0);
        if id <= 0 {
            continue;
        }
        let email = row.get("email").str_nonempty();
        let label = row.get("label").str_nonempty();
        let provider = row.get("provider").str_nonempty().unwrap_or("mail");
        let status = row.get("status").str_nonempty();
        let enabled = row.get("enabled").bool_is(true);
        let repo = match (label, email) {
            (Some(_), Some(email)) => format!("{provider} \u{00B7} {email}"),
            _ => format!("{provider} \u{00B7} {}", status.unwrap_or("unknown")),
        };
        let sid = format!("mail-settings:{id}");
        let d = ProjectRowData {
            label: label.or(email).unwrap_or("Mailbox").to_string(),
            repo,
            enabled: enabled && status == Some("connected"),
            selected: selected == Some(sid.as_str()),
            movable: false,
        };
        project_row(doc, w, row_h(), d, ACT_OPEN_MAIL, i as isize);
    }
    if selected == Some("mail-settings") {
        let d = ProjectRowData { label: "New mailbox".into(), repo: "not connected yet".into(), selected: true, ..Default::default() };
        project_row(doc, w, row_h(), d, 0, 0);
    }
    if rows.count() == 0 && s.mail_error.is_none() {
        muted_text(doc, w, "No connected mailboxes yet. \u{FF0B} New signs in to Gmail or Outlook.");
    }
}

/// C `screen_settings_settings_layout`.
pub fn settings_layout(s: &mut SettingsScreen, cx: &Cx, doc: &mut Doc) {
    if !loading::projects_current(s) {
        loading::projects_load(s, cx);
    }
    let w = doc.width;
    let selected = cx.pane().and_then(|p| p.selected_id());
    let selected = selected.as_deref();
    doc.space(px(8));
    let paint: ItemPaint = Box::new(paint_back);
    let back = doc.custom(0, w, px(24), paint, ACT_BACK, 0);
    if let Some(it) = doc.item_mut(back) {
        it.text = Some("\u{2190} Back to sessions".to_string());
        it.hand = true;
    }
    doc.space(px(16));
    // This computer's own settings come first: they need no Admin token.
    section_title(doc, w, "This computer", None, 0);
    let minutes = external::sleep_after();
    let sleep_label = if minutes != 0 { format!("Sleep after: {minutes} min") } else { "Sleep after: Never".to_string() };
    doc.button(px(8), w - px(16), &sleep_label, ButtonStyle::Bordered, ACT_SLEEP, 0, true);
    doc.space(px(16));
    if external::home_assistant_offered() {
        doc.button(0, w, "Smart home", ButtonStyle::Bordered, ACT_OPEN_HOME, 0, true);
        doc.space(px(16));
    }
    if personal_connections::offered() {
        doc.button(0, w, "Personal connections", ButtonStyle::Bordered, ACT_PERSONAL_CONNECTIONS, 0, true);
        doc.space(px(16));
    }
    if external::mail_settings_offered() {
        layout_mail(s, doc, w, selected);
        doc.space(px(16));
    }
    if super::slack::offered() {
        layout_slack(s, doc, w, selected);
        doc.space(px(16));
    }
    let mut why = settings_unavailable();
    let can_add = why.is_none() && store::supports("create_project");
    section_title(doc, w, "Projects", None, if can_add { ACT_NEW_PROJECT } else { 0 });
    if rows::project_accounts_offered() {
        why = None;
    }
    if let Some(why) = why {
        doc.text(px(8), w - px(16), &why, FontId::Footnote, theme().muted, DT_LEFT | DT_WORDBREAK);
        layout_ssh(s, doc, w, selected);
        if external::mcp_settings_supported("settings_mcp_servers") {
            layout_mcp(s, doc, w, selected);
        }
        layout_server_admin(doc, w, selected);
        doc.space(px(8));
        return;
    }
    layout_projects(s, doc, w, selected, can_add);
    // The providers sessions start on, below the projects as on the dashboard; a server without the routes does not
    // show them.
    if store::supports("settings_providers") {
        doc.space(px(8));
        section_title(doc, w, "Providers", None, if store::supports("create_provider") { ACT_NEW_PROVIDER } else { 0 });
        layout_providers(s, doc, w, selected);
    }
    // The SSH servers agents may run commands on, as on the dashboard, then the Forge accounts on a server that has
    // them.
    layout_ssh(s, doc, w, selected);
    if store::supports("settings_forge_accounts") {
        layout_forge(s, doc, w, selected);
    }
    envoyer::section(s, doc, w, selected);
    github_list::github_section(s, doc, w, selected);
    if external::mcp_settings_supported("settings_mcp_servers") {
        layout_mcp(s, doc, w, selected);
    }
    layout_server_admin(doc, w, selected);
}

fn layout_providers(s: &SettingsScreen, doc: &mut Doc, w: i32, selected: Option<&str>) {
    if let Some(error) = &s.providers_error {
        doc.notice(px(8), w - px(16), error);
        doc.space(px(8));
    }
    let rows = rows::provider_rows(s);
    for (i, row) in rows.items().iter().enumerate() {
        let id = format!("settings-provider:{}", row_id(row));
        let d = ProviderRowData {
            label: row.get("label").str_nonempty().map_or_else(|| format!("Provider #{}", row_id(row)), str::to_string),
            binary: row.get("binary").str_or("").to_string(),
            active: !row.get("active").bool_is(false),
            login: row.get("hasLogin").bool_is(true),
            endpoint: row.get("baseUrl").str_nonempty().is_some(),
            selected: selected == Some(id.as_str()),
            unsaved: false,
        };
        provider_row(doc, w, row_h(), d, ACT_OPEN_PROVIDER, i as isize);
    }
    if selected == Some("settings-provider:new") {
        let d = ProviderRowData { label: "New provider".into(), binary: "not saved yet".into(), unsaved: true, selected: true, ..Default::default() };
        provider_row(doc, w, row_h(), d, 0, 0);
    }
    if s.providers_loaded && rows.count() == 0 && s.providers_error.is_none() {
        muted_text(doc, w, "No providers yet. Add one so sessions can be started.");
    }
    if !s.providers_loaded {
        doc.loading(0, w, Some("Loading providers\u{2026}"));
    }
    doc.space(px(8));
}

fn layout_projects(s: &SettingsScreen, doc: &mut Doc, w: i32, selected: Option<&str>, can_add: bool) {
    if let Some(error) = &s.error {
        doc.notice(px(8), w - px(16), error);
        doc.space(px(8));
    }
    let rows = rows::settings_rows(s);
    let n = rows.count();
    // The order is the dashboard sidebar's and the composer's, so it is moved from here.
    let movable = n > 1 && store::supports("order_projects");
    for (i, row) in rows.items().iter().enumerate() {
        let repo = row.get("repo").str_or("").to_string();
        let id = project_row_form_id(row);
        let d = ProjectRowData {
            label: row.get("label").str_nonempty().map_or_else(|| repo.clone(), str::to_string),
            repo,
            enabled: !row.get("enabled").bool_is(false),
            selected: selected == Some(id.as_str()),
            movable,
        };
        let opened = d.selected;
        let item = project_row(doc, w, row_h(), d, ACT_OPEN_PROJECT, i as isize);
        if movable {
            layout_move_arrows(s, doc, item, i, n, opened);
        }
    }
    // A project being added shows as its own row until it is saved.
    if selected == Some("settings-project:new") {
        let d = ProjectRowData { label: "New project".into(), repo: "not saved yet".into(), selected: true, ..Default::default() };
        project_row(doc, w, row_h(), d, 0, 0);
    }
    if s.loaded && n == 0 && s.error.is_none() {
        let empty = if can_add {
            "No projects yet. \u{FF0B} New adds a repository sessions can be started against."
        } else if store::supports("settings_projects") {
            "No projects yet."
        } else {
            "No projects are available to this token."
        };
        muted_text(doc, w, empty);
    }
    if !s.loaded {
        doc.loading(0, w, Some("Loading projects\u{2026}"));
    }
    doc.space(px(8));
}
