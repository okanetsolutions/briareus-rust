//! The entry points of other wave-3 families that the conversation calls, as their C headers declare them. Each is a
//! minimal stand-in until its family lands; replace the body with a call to the real one.

use crate::screens::{ScreenKind, ScreenRef, placeholder};
use crate::store;
use briareus_core::models::{Project, Session};

/// C `pull_files_screen_new`. TODO(wave3): screens::pulls (`pulls` agent).
pub fn pull_files_screen_new(project: &Project, number: i32) -> ScreenRef {
    placeholder(ScreenKind::Pulls, Some(&format!("pull-files:{}#{number}", project.repo)))
}

/// C `pull_detail_screen_new`. TODO(wave3): screens::pulls (`pulls` agent).
pub fn pull_detail_screen_new(project: &Project, number: i32) -> ScreenRef {
    placeholder(ScreenKind::Pulls, Some(&format!("pull:{}#{number}", project.repo)))
}

/// C `resources_screen_new`. TODO(wave3): screens::resources (`admin` agent).
pub fn resources_screen_new(session: &Session) -> ScreenRef {
    placeholder(ScreenKind::Resources, Some(&format!("resources:{}", session.id())))
}

/// C `mail_wake_screen_new`. TODO(wave3): screens::mail_wake (`mail` agent).
pub fn mail_wake_screen_new(session: &Session) -> ScreenRef {
    placeholder(ScreenKind::MailWake, Some(&format!("mail-wake:{}", session.id())))
}

/// C `webhook_screen_new`. TODO(wave3): screens::webhook (`admin` agent).
pub fn webhook_screen_new(session: &Session) -> ScreenRef {
    placeholder(ScreenKind::Webhook, Some(&format!("webhook:{}", session.id())))
}

/// C `browser_offered` (screen_browser.c): the server has the shared browser and this token may read it.
pub fn browser_offered() -> bool {
    store::supports("browser")
}

/// C `browser_open`: docks the session's browser beside the conversation, or closes it when it already is.
/// TODO(wave3): screens::browser (`remote` agent); until then it docks the placeholder.
pub fn browser_open(session: &Session) {
    let _ = session;
    crate::app::set_browser(Some(placeholder(ScreenKind::Browser, None)));
}

/// C `session_panel_wanted`. TODO(wave3): screens::panel (`home` agent); until then no column is wanted.
pub fn session_panel_wanted(session: &Session) -> bool {
    let _ = session;
    false
}

/// C `session_panel_screen_new`. TODO(wave3): screens::panel (`home` agent).
pub fn session_panel_screen_new(session: &Session) -> ScreenRef {
    placeholder(ScreenKind::Panel, Some(&format!("panel:{}", session.id())))
}

/// C `session_panel_update`. TODO(wave3): screens::panel (`home` agent).
pub fn session_panel_update(session: &Session) {
    let _ = session;
}

/// C `sessions_forget`: the sidebar drops a deleted conversation's row. TODO(wave3): screens::projects (`home` agent).
pub fn sessions_forget(repo: Option<&str>, id: &str) {
    let _ = (repo, id);
}
