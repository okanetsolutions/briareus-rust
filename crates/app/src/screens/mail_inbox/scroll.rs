//! Port of app/screen_mail_inbox_scroll.c: the page layout (pinned chrome, list beside or above the reader) and the
//! scrolling that keeps the focused row and the opened message in view.

use super::internal::*;
use super::mail_inbox_offered;
use crate::doc::Doc;
use crate::screens::Cx;
use crate::store::{self, with_store};
use crate::theme::px;

impl Inbox {
    /// Distance from the reader card top to the opened block, or -1 when this layout drew no block.
    fn open_block_offset(&self) -> i32 {
        if self.reader_block_y < 0 || self.reader_y < 0 || self.reader_block_y < self.reader_y {
            return -1;
        }
        self.reader_block_y - self.reader_y
    }

    /// A fresh open shows the block, and stays at the card top when that block is already first.
    fn open_block_target(&self) -> i32 {
        let offset = self.open_block_offset();
        if offset < 0 || self.reader_block_first {
            return 0;
        }
        offset
    }

    /// Keep the card heading when there is room, but reveal the body even for the first block. Long bodies show
    /// their beginning; short bodies fit in the space below the pinned controls. `scroll_to` adds an 8px inset.
    fn stacked_open_target(&self, cx: &Cx) -> i32 {
        let row = if self.reader_block_y >= 0 && !self.reader_block_first { self.reader_block_y } else { self.reader_y };
        let mut target = row - self.chrome_bottom;
        if self.reader_body_y >= 0
            && let Some(pane) = cx.pane()
        {
            let view = pane.content_rect();
            let height = view.bottom - view.top;
            let room = (height - self.chrome_bottom - px(16)).max(0);
            let shown = (self.reader_body_bottom - self.reader_body_y).min(room);
            let body_target = self.reader_body_y + shown - height + px(16);
            if target < body_target {
                target = body_target;
            }
        }
        target.max(0)
    }

    /// Older mail is laid out above the opened block, and a stacked list sits above the reader, so that block's y
    /// grows after the one-shot reveal. Add only that inserted height. Swapping wide and stacked layouts has no common
    /// origin, so the offset is taken from the block `row_open` matches. A throwaway layout must not record either:
    /// `draw()` lays the screen out into another document. A later paint in the same layout adds nothing, so a scroll
    /// the reader itself moved stays where the reader left it.
    fn track_open_block(&mut self, cx: &Cx, doc: &mut Doc, stack: bool) {
        if !cx.pane().is_some_and(|p| p.laying_out()) {
            return;
        }
        let offset = self.open_block_offset();
        let have = offset >= 0;
        let revealing = self.reveal_focus || self.reveal_open || self.reveal_block;
        if have && !revealing && self.block_held {
            if self.block_stacked != stack {
                if !stack {
                    doc.set_sticky_scroll(self.open_block_target());
                } else {
                    self.page_follow = 1;
                }
            } else if !stack {
                let inserted = offset - self.block_offset;
                if inserted > 0 {
                    doc.set_sticky_scroll(doc.sticky_scroll() + inserted);
                }
            } else if self.reader_block_y > self.block_page {
                self.page_follow = 2;
                self.page_delta = self.reader_block_y - self.block_page;
            }
        }
        if have {
            self.block_held = true;
            self.block_offset = offset;
            self.block_page = self.reader_block_y;
            self.block_stacked = stack;
        }
    }

    /// C `screen_mail_inbox_layout`.
    pub(crate) fn layout_page(&mut self, cx: &Cx, doc: &mut Doc) {
        let x = px(16);
        let mut w = doc.width - x * 2;
        self.page_follow = 0;
        if w < px(120) {
            w = px(120);
        }
        self.focus_y = -1;
        self.open_y = -1;
        self.reader_y = -1;
        self.reader_block_y = -1;
        self.reader_blocks = 0;
        self.reader_block_first = false;
        self.stacked = false;
        self.reader_body_y = -1;
        self.reader_body_bottom = -1;
        doc.space(px(12));
        if self.mail_client.is_some() && !self.same_client(self.mail_client.as_ref()) {
            self.clear_private(cx);
        }
        if !mail_inbox_offered() {
            self.clear_private(cx);
            doc.notice(x, w, "Mail needs an Admin token and the deployed account and message-list routes.");
            return;
        }
        if !store::supports("mail_message") {
            self.clear_selection(cx);
        }
        let available = self.ready();
        let rows = self.groups();
        let mut anchors = Anchors::default();
        self.layout_chrome(doc, x, w, &rows, available, &mut anchors);
        if let Some(n) = &self.notice {
            doc.notice(x, w, n);
            doc.space(px(8));
        }
        if with_store(|s| s.mail_retry_until) > super::tick() {
            doc.notice(x, w, "Mail cooldown is active. Retry buttons become available when it ends.");
            doc.space(px(8));
        }
        if let Some(e) = &self.account_error {
            doc.notice(x, w, e);
            let reading = store::is_pending(&self.account_read);
            doc.button(x, 0, "Retry account status", crate::doc::ButtonStyle::Bordered, ACT_RETRY_ACCOUNTS, 0, available && !reading);
            doc.space(px(8));
        }
        let pin_at = doc.count();
        self.chrome_bottom = doc.y;
        if !self.accounts_loaded {
            if store::is_pending(&self.account_read) {
                doc.loading(x, w, Some("Loading mail accounts..."));
            }
            let menu_bottom = self.layout_menu(cx, doc, &anchors);
            if doc.y < menu_bottom {
                doc.y = menu_bottom;
            }
            doc.pin(pin_at, self.chrome_bottom);
            return;
        }
        if self.accounts.accounts.is_empty() && self.account_error.is_none() {
            let t = crate::theme::theme();
            doc.text(
                x,
                w,
                "No mailbox is connected. Add Gmail or Outlook in Settings, under Mail.",
                crate::theme::FontId::Footnote,
                t.muted,
                crate::theme::DT_WORDBREAK,
            );
            doc.space(px(8));
        }
        let stack = w < px(680);
        let (mut list_w, mut reader_x, mut reader_w, top) = (w, x, w, doc.y);
        if !stack {
            list_w = (w * 34 / 100).clamp(px(250), px(380));
            if list_w > w - px(280) {
                list_w = w - px(280);
            }
            reader_x = x + list_w + px(14);
            reader_w = w - list_w - px(14);
        }
        self.layout_list(doc, &rows, x, list_w, available);
        let list_bottom = doc.y;
        if !stack {
            doc.y = top;
        }
        self.stacked = stack;
        self.reader_y = doc.y;
        let reader_first = doc.count();
        self.layout_reader(cx, doc, &rows, reader_x, reader_w, available);
        if !stack {
            // The reader stays beside the list and, once it is taller than the view, scrolls on its own. Opening or
            // moving in the list can no longer carry a short message above the viewport. The page is as long as the
            // list, or as the reader's window when the reader needs that.
            if let Some(pane) = cx.pane() {
                let view = pane.content_rect();
                let room = ((view.bottom - view.top) - top - px(12)).max(0);
                let shown = (doc.y - top).min(room);
                let page = (top + shown).max(list_bottom);
                doc.y = page;
                // Members are oldest-first, so the message just opened is below older previews. Scroll to that block,
                // and keep the top when it is already first. The loading paint has no block yet; this stays set until
                // the body is laid out.
                if self.reveal_block {
                    doc.set_sticky_scroll(self.open_block_target());
                }
                self.track_open_block(cx, doc, false);
                let last = doc.count();
                doc.sticky(reader_first, last, doc.y);
            } else if list_bottom > doc.y {
                doc.y = list_bottom;
            }
        } else {
            self.track_open_block(cx, doc, true);
        }
        let content_bottom = doc.y;
        let menu_bottom = self.layout_menu(cx, doc, &anchors);
        if content_bottom > doc.y {
            doc.y = content_bottom;
        }
        if menu_bottom > doc.y {
            doc.y = menu_bottom;
        }
        doc.pin(pin_at, self.chrome_bottom);
    }

    /// C `screen_mail_inbox_scrolled`.
    pub(crate) fn scrolled_now(&mut self, cx: &Cx) {
        if self.in_scroll {
            return;
        }
        self.in_scroll = true;
        let pane = cx.pane();
        if self.reveal_focus || self.reveal_open || self.reveal_block {
            // j/k keeps the focused list row under the chrome. Beside the list the reader scrolls to the opened block
            // on its own. A stacked reader has no sticky scroll, so opening one scrolls the page to that block, or to
            // the card top while the body is loading. Once loaded, ensure the body fits below the pinned controls.
            let to_block = self.reveal_block && self.reader_block_y >= 0 && !self.reader_block_first;
            let row = if self.reveal_focus {
                self.focus_y
            } else if self.stacked {
                if to_block { self.reader_block_y } else { self.reader_y }
            } else {
                self.open_y
            };
            let moves = self.reveal_focus || self.reveal_open || (self.stacked && self.reveal_block && self.reader_block_y >= 0);
            let reveal_reader = self.stacked && !self.reveal_focus;
            self.reveal_focus = false;
            self.reveal_open = false;
            if self.reveal_block && (self.reader_block_y >= 0 || !store::is_pending(&self.body_read)) {
                self.reveal_block = false;
            }
            if moves
                && let Some(pane) = &pane
                && row >= 0
            {
                let mut target = row - self.chrome_bottom;
                if reveal_reader {
                    target = self.stacked_open_target(cx);
                }
                pane.scroll_to(target.max(0));
            }
        }
        if self.page_follow != 0
            && let Some(pane) = &pane
        {
            let (follow, delta) = (self.page_follow, self.page_delta);
            self.page_follow = 0;
            if follow == 1 {
                if self.reader_y >= 0 {
                    pane.scroll_to(self.stacked_open_target(cx));
                }
            } else if follow == 2 && delta > 0 {
                pane.scroll_to(pane.scroll_y() + delta + px(8));
            }
        }
        if let Some(pane) = &pane
            && self.menu != MENU_NONE
        {
            let y = pane.scroll_y();
            if y != self.scroll_seen {
                self.scroll_seen = y;
                self.menu = MENU_NONE;
                self.repaint(cx);
            }
        }
        self.in_scroll = false;
    }
}
