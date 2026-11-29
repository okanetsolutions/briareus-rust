//! What the settings family calls in other app modules, as the C headers it includes declare it: the sleep, Smart
//! home, mail, MCP, provider, GitHub and SSH entry points, gathered in one place.

use crate::screens::{self, ScreenRef};
use briareus_core::json::Json;

/// The minutes of idleness before the app sleeps; 0 for never (C `sleep_after`).
pub fn sleep_after() -> i32 {
    crate::sleep_mode::after()
}

/// The Sleep after menu (C `sleep_settings_action`).
pub fn sleep_settings_action() {
    crate::sleep_mode::settings_action();
}

/// C `home_assistant_offered`.
pub fn home_assistant_offered() -> bool {
    screens::home_assistant::home_assistant_offered()
}

/// C `home_assistant_screen_new`.
pub fn home_assistant_screen_new() -> ScreenRef {
    screens::home_assistant::new()
}

pub fn mail_settings_offered() -> bool {
    screens::mail::mail_settings_offered()
}

pub fn mail_settings_screen_new() -> ScreenRef {
    screens::mail::mail_settings_screen_new()
}

pub fn mail_settings_screen_open(account_id: i32) -> ScreenRef {
    screens::mail::mail_settings_screen_open(account_id)
}

/// C `mcp_settings_supported`.
pub fn mcp_settings_supported(operation: &str) -> bool {
    screens::mcp_settings::mcp_settings_supported(operation)
}

/// C `mcp_settings_screen_new`.
pub fn mcp_settings_screen_new(row: Option<&Json>, defaults: Option<&Json>) -> ScreenRef {
    screens::mcp_settings::new(row, defaults)
}

/// C `provider_settings_screen_new`.
pub fn provider_settings_screen_new(row: Option<&Json>, defaults: Option<&Json>) -> ScreenRef {
    screens::provider_settings::new(row, defaults)
}

/// C `project_github_offered`.
pub fn project_github_offered() -> bool {
    crate::project::github::offered()
}

/// Every open SSH list and SFTP tab reads its servers again (C `servers_ssh_changed`).
pub fn servers_ssh_changed() {
    crate::project::ssh::servers_ssh_changed();
}
