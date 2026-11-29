// TODO(wave3): forge_site
//! A minimal stand-in for app/forge_site*.c (`ForgeSite`, `FORGE_SITE_ACTIONS`), owned by the settings port: one Forge
//! site open inside the Forge tab, in place of its server's sites. The real module reads the site again and edits its
//! deploy script and .env; this stub only shows the site's name and domain, with the tab's own way back. Its API follows
//! the C header (`forge_site_new`, `_layout`, `_header`, `_place`, `_refresh`, `_action`, `_command`, `_key`,
//! `_can_leave`, `_free`), so swapping in the real module changes only the import.

use crate::doc::Doc;
use crate::project::TabHost;
use crate::screens::{Cx, HeaderInfo};
use crate::theme::{DT_END_ELLIPSIS, DT_LEFT, DT_SINGLELINE, DT_WORDBREAK, FontId, px, theme};
use briareus_core::json::Json;
use windows::Win32::Foundation::RECT;

/// The action numbers the site uses from its `action_base` (C `FORGE_SITE_ACTIONS`).
pub(crate) const ACTIONS: i32 = 8;

/// C `ForgeSite`.
pub struct ForgeSite {
    /// Where the real module's completions come back to (C `Screen *host`).
    _host: TabHost<ForgeSite>,
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) base: i32,
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) account: f64,
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) server: Json,
    pub(crate) site: Json,
}

impl ForgeSite {
    /// C `forge_site_new`: `account` the Forge account the server is read with, `server` the ForgeServer and `site` the
    /// ForgeSite as listed; its actions from `action_base` up.
    pub(crate) fn new(host: TabHost<ForgeSite>, action_base: i32, account: f64, server: &Json, site: &Json) -> ForgeSite {
        ForgeSite { _host: host, base: action_base, account, server: server.clone(), site: site.clone() }
    }

    /// C `forge_site_layout`: from `doc.y` down, in the column from `x` across `w`.
    pub(crate) fn layout(&mut self, _cx: &Cx, doc: &mut Doc, x: i32, w: i32) {
        let t = theme();
        let name = self.site.get("name").str_nonempty().unwrap_or("Forge site");
        doc.text(x, w, name, FontId::Title3, t.ink, DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS);
        if let Some(url) = self.site.get("url").str_nonempty() {
            doc.space(px(4));
            doc.text(x, w, url, FontId::Footnote, t.muted, DT_WORDBREAK);
        }
    }

    /// C `forge_site_header`: the open editor's Save (none here).
    pub(crate) fn header(&mut self, _cx: &Cx, _info: &mut HeaderInfo) {}

    /// C `forge_site_place`: the editors (none here).
    pub(crate) fn place(&mut self, _cx: &Cx, _content: &RECT, _scroll_y: i32, _shown: bool) {}

    /// C `forge_site_refresh`: reads the open tab from Forge again.
    pub(crate) fn refresh(&mut self, cx: &Cx) {
        crate::project::relayout(cx);
    }

    /// C `forge_site_action`: true when the action was the site's.
    pub(crate) fn action(&mut self, _cx: &Cx, _action: i32, _arg: isize) -> bool {
        // None of the site's actions (its tabs, Save, Reveal .env, Open site) are here yet.
        false
    }

    /// C `forge_site_command`.
    pub(crate) fn command(&mut self, _cx: &Cx, _id: i32, _code: i32) -> bool {
        false
    }

    /// C `forge_site_key`.
    pub(crate) fn key(&mut self, _cx: &Cx, _vk: u32, _ctrl: bool) -> bool {
        false
    }

    /// C `forge_site_can_leave`: true unless unsaved changes are kept when asked.
    pub(crate) fn can_leave(&mut self, _cx: &Cx) -> bool {
        true
    }

    /// C `forge_site_free`: cancels its requests and destroys its editors.
    pub(crate) fn destroy(&mut self, _cx: &Cx) {}
}
