//! What the settings family calls in app modules other wave-3 agents own, as their C headers declare it. Each is a
//! minimal private stand-in until that module is ported; replace the body with a call to it.

use crate::screens::{self, ScreenKind, ScreenRef};
use crate::store::{self, with_store};
use briareus_core::json::Json;

fn admin() -> bool {
    with_store(|s| s.has_device && s.device.permission == "admin")
}

/// The minutes of idleness before the app sleeps; 0 for never (C `sleep_after`).
pub fn sleep_after() -> i32 {
    crate::sleep_mode::after()
}

/// The Sleep after menu (C `sleep_settings_action`).
pub fn sleep_settings_action() {
    crate::sleep_mode::settings_action();
}

// TODO(wave3): screens::home_assistant (`home_assistant_offered`).
pub fn home_assistant_offered() -> bool {
    admin() && store::supports("home_assistant")
}

// TODO(wave3): screens::home_assistant (`home_assistant_screen_new`).
pub fn home_assistant_screen_new() -> ScreenRef {
    screens::placeholder(ScreenKind::HomeAssistant, Some("settings-home"))
}

// TODO(wave3): screens::mail (`mail_settings_offered`: an Admin token, `permission_rank == 2`).
pub fn mail_settings_offered() -> bool {
    admin() && store::supports("settings_mail_accounts")
}

// TODO(wave3): screens::mail (`mail_settings_screen_new`).
pub fn mail_settings_screen_new() -> ScreenRef {
    screens::placeholder(ScreenKind::Mail, Some("mail-settings"))
}

// TODO(wave3): screens::mail (`mail_settings_screen_open`).
pub fn mail_settings_screen_open(account_id: i32) -> ScreenRef {
    screens::placeholder(ScreenKind::Mail, Some(&format!("mail-settings:{account_id}")))
}

// TODO(wave3): screens::mcp_settings (`mcp_settings_supported`).
pub fn mcp_settings_supported(operation: &str) -> bool {
    admin() && store::supports(operation)
}

// TODO(wave3): screens::mcp_settings (`mcp_settings_screen_new`).
pub fn mcp_settings_screen_new(row: Option<&Json>, _defaults: Option<&Json>) -> ScreenRef {
    let id = briareus_core::mcp::mcp_server_id(row.unwrap_or(&Json::Null));
    let id = if id != 0.0 { format!("settings-mcp:{id:.0}") } else { "settings-mcp:new".to_string() };
    screens::placeholder(ScreenKind::McpSettings, Some(&id))
}

// TODO(wave3): screens::provider_settings (`provider_settings_screen_new`).
pub fn provider_settings_screen_new(row: Option<&Json>, _defaults: Option<&Json>) -> ScreenRef {
    let id = row.map_or(0, |r| r.get("id").int_or(0));
    let id = if id > 0 { format!("settings-provider:{id}") } else { "settings-provider:new".to_string() };
    screens::placeholder(ScreenKind::ProviderSettings, Some(&id))
}

// TODO(wave3): project::github (`project_github_offered`).
pub fn project_github_offered() -> bool {
    store::supports("github_account")
}

/// Every open SSH list and SFTP tab reads its servers again (C `servers_ssh_changed`).
pub fn servers_ssh_changed() {
    crate::project::ssh::servers_ssh_changed();
}
