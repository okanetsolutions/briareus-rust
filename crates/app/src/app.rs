//! Port of app/main.c: the main window (class, message loop, DPI awareness, startup, opening maximized), its columns
//! (sidebar, detail, pull request panel, docked browser, side-panel overlay, pairing), and the app-level navigation
//! and dialogs screens.h declares (`app_show_detail`, `app_confirm`, ...), here without the `app_` prefix.
//
// CONTRACT (app-foundation skeleton): the public items below are fixed; the internals are the port's.

use crate::pane::Pane;
use crate::screens::ScreenRef;
use windows::Win32::Foundation::HWND;

/// WinMain: crash handler, DPI awareness, the manifest's activation context, COM, common controls, the theme, the
/// main window opened maximized, and the message loop. Returns the process exit code.
pub fn run() -> i32 {
    todo!("app::run")
}

/// Shows a screen as the detail pane's root, unless one with the same id already is (which then `adopt`s it).
pub fn show_detail(screen: ScreenRef) {
    let _ = screen;
    todo!("show_detail")
}
/// Pushes onto the detail pane (or onto the side panel while it is open).
pub fn push_detail(screen: ScreenRef) {
    let _ = screen;
    todo!("push_detail")
}
/// Empties the detail pane, unless a form there keeps its unsaved changes.
pub fn clear_detail() {
    todo!("clear_detail")
}
/// Opens what a screen links to over it: in its window when it is in one of its own, else as `push_detail` does.
pub fn push_from(from: &ScreenRef, screen: ScreenRef) {
    let _ = (from, screen);
    todo!("push_from")
}
/// False when the detail's page keeps its unsaved changes rather than make way for another.
pub fn detail_can_leave() -> bool {
    todo!("detail_can_leave")
}
pub fn sidebar_pane() -> Option<Pane> {
    todo!("sidebar_pane")
}
pub fn detail_pane() -> Option<Pane> {
    todo!("detail_pane")
}
/// The column on the right of a conversation, the dashboard's pull request panel.
pub fn panel_pane() -> Option<Pane> {
    todo!("panel_pane")
}
/// `None` takes the panel away.
pub fn set_panel(screen: Option<ScreenRef>) {
    let _ = screen;
    todo!("set_panel")
}
/// A side panel over the right of the main column (a board card's issue); `None` closes it. False when the current
/// overlay refuses to leave.
pub fn set_overlay(screen: Option<ScreenRef>) -> bool {
    let _ = screen;
    todo!("set_overlay")
}
/// The column a session's browser docks in.
pub fn browser_pane() -> Option<Pane> {
    todo!("browser_pane")
}
pub fn set_browser(screen: Option<ScreenRef>) {
    let _ = screen;
    todo!("set_browser")
}
/// Whether the main window has room for the browser column beside the detail.
pub fn browser_dockable() -> bool {
    todo!("browser_dockable")
}
pub fn browser_expanded() -> bool {
    todo!("browser_expanded")
}
pub fn set_browser_expanded(expanded: bool) {
    let _ = expanded;
    todo!("set_browser_expanded")
}
/// The main window (null before it exists).
pub fn window() -> HWND {
    todo!("window")
}
/// The window a dialog opens over: the one of ours in front, else the main one.
pub fn dialog_owner() -> HWND {
    todo!("dialog_owner")
}
/// Around a dialog over `owner`: every other window of ours waits for it too. Nested dialogs count.
pub fn modal_begin(owner: HWND) {
    let _ = owner;
    todo!("modal_begin")
}
pub fn modal_end() {
    todo!("modal_end")
}

/// A confirmation with one continue button; true when confirmed.
pub fn confirm(title: &str, message: &str, continue_label: Option<&str>, destructive: bool) -> bool {
    let _ = (title, message, continue_label, destructive);
    todo!("confirm")
}
/// A choice among several buttons; the chosen index.
pub fn choose(title: &str, message: &str, choices: &[&str]) -> Option<usize> {
    let _ = (title, message, choices);
    todo!("choose")
}
pub fn alert(title: &str, message: &str) {
    let _ = (title, message);
    todo!("alert")
}
