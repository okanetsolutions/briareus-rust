//! The site open inside the Forge tab, in place of its server's sites: app/forge_site*.c (`crate::forge_site`, the
//! settings port's), held as the tab's other parts are and called with the tab's context.

use crate::doc::Doc;
use crate::forge_site::{self, FORGE_SITE_ACTIONS};
use crate::screens::{Cx, HeaderInfo};
use briareus_core::json::Json;
use windows::Win32::Foundation::RECT;

/// The action numbers the site uses from its `action_base` (C `FORGE_SITE_ACTIONS`).
pub(crate) const ACTIONS: i32 = FORGE_SITE_ACTIONS;

/// C `ForgeSite`, opened by the tab.
pub struct ForgeSite(pub(crate) forge_site::ForgeSite);

impl ForgeSite {
    /// C `forge_site_new` on the tab's host: `account` the Forge account the server is read with, `server` the
    /// ForgeServer and `site` the ForgeSite as listed; its actions from `action_base` up.
    pub(crate) fn new(cx: &Cx, action_base: i32, account: f64, server: &Json, site: &Json) -> ForgeSite {
        ForgeSite(forge_site::forge_site_new(cx.screen(), action_base, account, server, site))
    }
    pub(crate) fn layout(&mut self, _cx: &Cx, doc: &mut Doc, x: i32, w: i32) {
        self.0.layout(doc, x, w);
    }
    pub(crate) fn header(&mut self, _cx: &Cx, info: &mut HeaderInfo) {
        self.0.header(info);
    }
    pub(crate) fn place(&mut self, _cx: &Cx, content: &RECT, scroll_y: i32, shown: bool) {
        self.0.place(Some(content), scroll_y, shown);
    }
    pub(crate) fn refresh(&mut self, _cx: &Cx) {
        self.0.refresh();
    }
    pub(crate) fn action(&mut self, _cx: &Cx, action: i32, arg: isize) -> bool {
        self.0.action(action, arg)
    }
    pub(crate) fn command(&mut self, _cx: &Cx, id: i32, code: i32) -> bool {
        self.0.command(id, code)
    }
    pub(crate) fn key(&mut self, _cx: &Cx, vk: u32, ctrl: bool) -> bool {
        self.0.key(vk, ctrl)
    }
    pub(crate) fn can_leave(&mut self, _cx: &Cx) -> bool {
        self.0.can_leave()
    }
    /// C `forge_site_free`: hides its editors; dropping it cancels its requests and destroys them.
    pub(crate) fn destroy(&mut self, _cx: &Cx) {
        self.0.place(None, 0, false);
    }
}
