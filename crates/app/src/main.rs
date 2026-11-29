//! Briareus for Windows: the main window, its columns, and the navigation between them (port of app/main.c).
//!
//! One module per C file of `app/`. See ARCHITECTURE.md for the Screen trait, the Doc layout API, the pane lifecycle
//! and the store's request lifecycle.
#![windows_subsystem = "windows"]
// The modules are the contract the screens are written against: much of it has no caller until they are ported.
#![allow(dead_code)]
// A faithful port keeps the C drawing and layout signatures, which take many coordinates.
#![allow(clippy::too_many_arguments)]

pub mod action_runtime;
pub mod app;
pub mod attach;
pub mod attach_list;
pub mod canvas;
pub mod common;
pub mod crash;
pub mod detached;
pub mod dialog_action_runtime;
pub mod dialogs;
pub mod doc;
pub mod image_cache;
pub mod media;
pub mod pane;
pub mod picture;
pub mod project;
pub mod saved_prompts;
pub mod screens;
pub mod session_cache;
pub mod sftp_session;
pub mod sidebar_footer_controls;
pub mod sleep_mode;
pub mod ssh_approvals;
pub mod ssh_query;
pub mod stat_components;
pub mod store;
pub mod terminal;
pub mod theme;
pub mod tokens;
<<<<<<< efd058a
pub mod updater;
=======
pub mod voice;
>>>>>>> 7ecbc97280bea1d72955f8e05c0ad78a7df07843

#[cfg(test)]
pub mod testing;
#[cfg(test)]
mod tests;

fn main() {
    std::process::exit(app::run());
}
