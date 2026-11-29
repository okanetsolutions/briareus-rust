//! Port of app/screen_mail_wake.c (with screen_mail_wake_controls.c, _requests.c, _view.c and _internal.h): a
//! session's mail wake rules, edited as a draft against the last read. Reads, the save and their cooldowns are scoped
//! to the connection, device and session, and survive the screen in `Store::mail_wake_state`.

mod controls;
pub(crate) mod internal;
mod requests;
mod view;

use super::{Cx, Screen, ScreenFlags, ScreenKind, ScreenRef};
use crate::app;
use crate::doc::Doc;
use crate::screens::HeaderInfo;
use crate::store::with_store;
use briareus_core::json::Json;
use briareus_core::mail::MailAccounts;
use briareus_core::mail_wake::{MailWake, mail_wake_mailbox_usable};
use briareus_core::models::Session;
use internal::*;
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows::Win32::UI::WindowsAndMessaging::{DestroyWindow, EN_CHANGE, SW_HIDE, ShowWindow};

pub const KIND: ScreenKind = ScreenKind::MailWake;

/// The screen for `session`'s rules (C `mail_wake_screen_new`), on the current connection.
pub fn new(session: &Session) -> ScreenRef {
    let (client, device) = with_store(|s| (s.client.clone(), s.device.to_json()));
    let scope = device.serialize(true);
    let keys: [String; MW_ROUTES] = std::array::from_fn(|i| {
        let scoped = i == MW_READ || i == MW_WRITE;
        let (repo, id) = if scoped { (session.repo().unwrap_or(""), session.id()) } else { ("", "") };
        format!("{scope}:{}:{repo}:{id}", MAIL_WAKE_OPERATIONS[i])
    });
    let pointer = client.as_ref().map_or(std::ptr::null(), std::sync::Arc::as_ptr);
    let id = format!("mail-wake:{pointer:p}:{}", keys[MW_READ]);
    let screen = MailWakeScreen {
        session: session.clone(),
        client,
        device,
        record: None,
        draft: MailWake::default(),
        accounts: MailAccounts::default(),
        requests: Default::default(),
        keys,
        errors: Default::default(),
        notice: None,
        fresh: [false; MW_ROUTES],
        shown: false,
        modal: false,
        filling: false,
        generation: 0,
        tools: -1,
        picker: -1,
        read_epoch: 0.0,
        draft_epoch: 0.0,
        edits: [None; MW_FIELDS],
        rects: [RECT::default(); MW_FIELDS],
        laid: [false; MW_FIELDS],
        clipped: [false; MW_FIELDS],
    };
    ScreenRef::new(Some(&id), screen)
}

impl MailWakeScreen {
    /// C `mail_wake_release`, less what Rust frees itself.
    fn release(&mut self) {
        for edit in self.edits.iter_mut() {
            if let Some(e) = edit.take() {
                // SAFETY: our own child Edit.
                unsafe {
                    let _ = DestroyWindow(e);
                }
            }
        }
    }

    /// C `mail_wake_confirm`. The confirmation runs a nested loop that may retire this screen; its caller must stop
    /// at once when `cx.screen().is_live()` turned false.
    fn confirm(&mut self) -> bool {
        self.modal = true;
        self.cancel();
        let discard = app::confirm("Discard unsaved changes?", "The mail wake rules have not been saved.", Some("Discard"), true);
        self.modal = false;
        discard
    }

    fn discard(&mut self, cx: &Cx, reconcile: bool) {
        if !self.editable() {
            return;
        }
        if reconcile && !self.read_current() {
            return;
        }
        let yes = self.confirm();
        if !cx.screen().is_live() {
            return;
        }
        if !yes || !self.shown || !self.current() {
            return;
        }
        if reconcile {
            if !self.read_current() {
                return;
            }
            let mut fresh = MailWake::default();
            if !fresh.read(self.record.as_ref().unwrap_or(&Json::Null)) {
                return;
            }
            self.draft = fresh;
            self.draft_epoch = self.read_epoch;
            with_existing_entry(&self.keys[MW_WRITE], |e| e.set_bool("uncertain", false));
            self.errors[MW_WRITE] = None;
        } else {
            self.draft.discard();
        }
        self.fill_controls();
        self.repaint(cx);
    }
}

impl Screen for MailWakeScreen {
    fn flags(&self) -> ScreenFlags {
        ScreenFlags { effective_visibility: true, ..Default::default() }
    }

    fn destroy(&mut self, _cx: &Cx) {
        // A destroy asked for inside the confirmation waits for the callback that opened it (C `retired`).
        self.cancel();
        self.shown = false;
        self.release();
    }

    fn visible(&mut self, cx: &Cx, shown: bool) {
        self.shown = shown;
        self.picker = -1;
        if !shown || !self.current() {
            self.cancel();
            for e in self.edits.iter().flatten() {
                // SAFETY: our own child Edit.
                unsafe {
                    let _ = ShowWindow(*e, SW_HIDE);
                }
            }
            self.fresh = [false; MW_ROUTES];
            self.accounts = MailAccounts::default();
            self.tools = -1;
            return;
        }
        self.ensure_controls(cx);
        self.load(cx);
    }

    fn refresh(&mut self, cx: &Cx) {
        self.load(cx);
    }

    fn activated(&mut self, cx: &Cx, active: bool) {
        if !active {
            for r in &mut self.requests[..MW_WRITE] {
                *r = None;
            }
        } else {
            self.load(cx);
        }
    }

    fn can_leave(&mut self, cx: &Cx) -> bool {
        if self.modal {
            return false;
        }
        if !self.draft.dirty() {
            return true;
        }
        let discard = self.confirm();
        if !cx.screen().is_live() {
            return true;
        }
        if discard {
            self.draft.discard();
            self.fill_controls();
        }
        discard
    }

    fn action(&mut self, cx: &Cx, act: i32, arg: isize, _pt: POINT) {
        if act == MW_RETRY {
            self.load(cx);
            return;
        }
        if act == MW_SAVE {
            self.save(cx);
            return;
        }
        if act == MW_DISCARD || act == MW_RECONCILE {
            self.discard(cx, act == MW_RECONCILE);
            return;
        }
        if !self.editable() {
            return;
        }
        if act == MW_FOCUS {
            if let Some(e) = usize::try_from(arg).ok().and_then(|i| self.edits.get(i).copied().flatten()) {
                // SAFETY: focusing our own child Edit.
                unsafe {
                    let _ = SetFocus(Some(e));
                }
            }
            return;
        }
        let rules = self.draft.rules.count();
        if act == MW_ADD {
            if !self.fresh[MW_ACCOUNTS] || !self.fresh[MW_PROJECTS] || self.tools != 1 {
                return;
            }
            let usable: Vec<i32> =
                self.accounts.accounts.iter().map(|a| a.id).filter(|&id| mail_wake_mailbox_usable(&self.accounts, id)).collect();
            if usable.is_empty() {
                return;
            }
            self.draft.add(if usable.len() == 1 { usable[0] } else { 0 });
            self.fill_controls();
        } else if act == MW_SELECT {
            if self.picker < 0 || self.picker as usize >= rules {
                return;
            }
            let Ok(account) = i32::try_from(arg) else { return };
            if !self.fresh[MW_ACCOUNTS] || !mail_wake_mailbox_usable(&self.accounts, account) {
                return;
            }
            if let Some(r) = self.draft.rules.at_mut(self.picker as usize) {
                r.set_num("account", account as f64);
            }
            self.picker = -1;
        } else {
            let Some(row) = usize::try_from(arg).ok().filter(|&row| row < rules) else { return };
            if act == MW_PICK {
                self.picker = if self.picker == row as i32 { -1 } else { row as i32 };
            }
            if act == MW_REMOVE {
                self.draft.remove(row);
                self.picker = -1;
                self.fill_controls();
            }
            if act == MW_TOGGLE {
                let r = self.draft.rules.at(row);
                let on = r.get("enabled").bool_is(true);
                let account = r.get("account").int_or(0);
                if !on && (!self.fresh[MW_PROJECTS] || !self.fresh[MW_ACCOUNTS] || self.tools != 1) {
                    return;
                }
                if !on && !mail_wake_mailbox_usable(&self.accounts, account) {
                    return;
                }
                if let Some(r) = self.draft.rules.at_mut(row) {
                    r.set_bool("enabled", !on);
                }
            }
        }
        self.repaint(cx);
    }

    fn command(&mut self, cx: &Cx, id: i32, code: i32, _control: HWND) {
        let Some(field) = usize::try_from(id - MW_FIELD_ID).ok().filter(|&f| f < MW_FIELDS) else { return };
        if self.filling || !self.editable() {
            return;
        }
        if code == EN_CHANGE as i32 {
            let dirty = self.draft.dirty();
            self.capture(field);
            if dirty != self.draft.dirty() {
                self.repaint(cx);
            } else {
                cx.header_changed();
            }
        }
    }

    fn key(&mut self, cx: &Cx, vk: u32, ctrl: bool, _shift: bool) -> bool {
        if ctrl && vk == 'S' as u32 {
            self.save(cx);
            return true;
        }
        false
    }

    fn layout(&mut self, _cx: &Cx, doc: &mut Doc) {
        self.lay_out(doc);
    }

    fn header(&mut self, _cx: &Cx, info: &mut HeaderInfo) {
        self.fill_header(info);
    }

    fn place(&mut self, cx: &Cx, content: &RECT, scroll_y: i32) {
        self.place_controls(cx, content, scroll_y);
    }
}
