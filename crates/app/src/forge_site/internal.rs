//! Port of app/forge_site_internal.h: one Forge site inside a project's Forge tab, in place of the server's list of
//! sites: its Overview (everything Forge says about it, read again), its Deploy script and its Environment (.env), each
//! editable and saved back to Forge through the server's proxy
//! (/forge/accounts/{account}/servers/{server}/sites/{site}[/deployment-script|/env]). The .env is a production secret:
//! it is read only when asked for, and replacing it is confirmed first.

use crate::pane::Pane;
use crate::screens::{ScreenRef, WeakScreen};
use crate::store::Slot;
use briareus_core::json::Json;
use std::cell::RefCell;
use std::collections::hash_map::RandomState;
use std::hash::BuildHasher;
use std::rc::Weak;
use windows::Win32::Foundation::{HWND, RECT};

pub const TAB_OVERVIEW: usize = 0;
pub const TAB_SCRIPT: usize = 1;
pub const TAB_ENV: usize = 2;

pub const ED_SCRIPT: usize = 0;
pub const ED_ENV: usize = 1;
pub const ED_COUNT: usize = 2;

// The actions, from the host's `action_base` up.
pub const A_TAB: i32 = 0;
pub const A_SAVE: i32 = 1;
pub const A_REVEAL: i32 = 2;
pub const A_AUTO_SOURCE: i32 = 3;
pub const A_OPEN_SITE: i32 = 4;
pub const A_FOCUS: i32 = 5;

pub const ID_EDITOR: i32 = 2600;

/// The state of one site (C `struct ForgeSite`). Shared as `Rc<RefCell<..>>` between its host's field and the
/// completions and editor procs, which reach it through the host's queue (`ScreenRef::call`), never while one of the
/// host's callbacks runs.
pub struct SiteState {
    pub(crate) me: Weak<RefCell<SiteState>>,
    pub(crate) host: WeakScreen,
    pub(crate) base: i32,
    pub(crate) account: f64,
    pub(crate) server_id: f64,
    pub(crate) site_id: f64,
    /// The ForgeServer the site is on.
    pub(crate) server: Json,
    /// The ForgeSite, as listed and then as read again.
    pub(crate) site: Json,
    pub(crate) tab: usize,
    pub(crate) shown: bool,
    pub(crate) site_error: Option<String>,
    pub(crate) req_site: Slot,
    // The deploy script and the .env: what was read, whether it was read, the editors over them.
    pub(crate) saved: [String; ED_COUNT],
    pub(crate) loaded: [bool; ED_COUNT],
    pub(crate) auto_source: bool,
    pub(crate) saved_auto_source: bool,
    pub(crate) error: [Option<String>; ED_COUNT],
    /// A save's word that it went through.
    pub(crate) notice: [Option<String>; ED_COUNT],
    pub(crate) req_load: [Slot; ED_COUNT],
    pub(crate) req_save: [Slot; ED_COUNT],
    /// The .env was asked for.
    pub(crate) env_wanted: bool,
    pub(crate) edits: [Option<HWND>; ED_COUNT],
    pub(crate) rects: [RECT; ED_COUNT],
    pub(crate) laid: [bool; ED_COUNT],
    pub(crate) clipped: [bool; ED_COUNT],
    pub(crate) filling: bool,
    pub(crate) changed: [bool; ED_COUNT],
    /// A hash of each editor's text as last filled or seen: an editor's change notice arrives after the completion
    /// that filled it (the host's pane defers it while the host is busy, where the C ignored it under `filling`), so a
    /// notice whose text is what the editor already held is no edit. A hash, so the .env is not kept a second time.
    pub(crate) known: [u64; ED_COUNT],
    pub(crate) hasher: RandomState,
}

impl SiteState {
    pub(crate) fn host(&self) -> Option<ScreenRef> {
        self.host.upgrade()
    }
    pub(crate) fn pane(&self) -> Option<Pane> {
        self.host().and_then(|h| h.pane())
    }
    pub(crate) fn text_hash(&self, text: &str) -> u64 {
        self.hasher.hash_one(text)
    }
}

/// The pane's side margin (C `forge_site_margin_of`).
pub fn margin_of(pane: &Pane) -> i32 {
    let mut rc = RECT::default();
    // SAFETY: a valid out pointer; a pane whose window is gone leaves `rc` empty.
    unsafe {
        let _ = windows::Win32::UI::WindowsAndMessaging::GetClientRect(pane.hwnd(), &mut rc);
    }
    (rc.right - rc.left - pane.content_width()) / 2
}
