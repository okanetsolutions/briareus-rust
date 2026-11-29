//! Port of app/screen_settings_ssh_fields.c: the SSH form's native boxes, how they are filled from the row and
//! measured against it, the stored database username read back, and the project and permission mode pickers.

use super::internal::*;
use super::ssh::{EM_SETLIMITTEXT, EM_SETSEL, ES_AUTOHSCROLL, ES_NUMBER, ES_PASSWORD, SshForm};
use super::ssh_secrets::set_cue;
use super::{SSH_FIELDS, settings_project_rows};
use crate::screens::{Cx, WeakScreen};
use crate::store::{self, Request};
use crate::theme::{FontId, font, theme_apply_control};
use briareus_core::json::Json;
use briareus_core::strutil::format_g;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{CreateRectRgn, EqualRect, IntersectRect, SetWindowRgn};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, SetFocus, VK_CONTROL, VK_ESCAPE, VK_RETURN, VK_SHIFT, VK_TAB};
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    CreatePopupMenu, CreateWindowExW, DestroyMenu, GetParent, HMENU, MoveWindow, SW_HIDE, SW_SHOWNA, SendMessageW, ShowWindow,
    TPM_LEFTALIGN, TPM_RETURNCMD, TPM_TOPALIGN, TrackPopupMenu, WINDOW_EX_STYLE, WINDOW_STYLE, WM_CHAR, WM_KEYDOWN,
    WM_MOUSEWHEEL, WM_NCDESTROY, WM_SETFONT, WS_CHILD, WS_TABSTOP,
};
use windows::core::w;

/// The pickers' keys in the row.
pub(crate) const SSH_PICK_KEYS: [&str; SP_COUNT] = ["repo", "permissionMode"];

/// What the permission mode picker says for a mode (C `screen_settings_mode_title`).
pub fn mode_title(mode: Option<&str>) -> &'static str {
    if mode == Some("allow") { "Don\u{2019}t ask anything" } else { "Ask for all commands" }
}

pub(crate) fn field_tab(f: usize) -> usize {
    if f >= S_DBHOST { ST_DATABASE } else { ST_SERVER }
}

/// A box's text as `row` has it; the passwords are never in a row (C `screen_settings_ssh_field_text`).
pub fn field_text(row: &Json, f: usize) -> String {
    if f == S_PASSWORD || f == S_SUDO_PASSWORD {
        return String::new();
    }
    let v = row.get(SSH_FIELDS[f].key);
    if SSH_FIELDS[f].kind == FieldKind::Number {
        return v.num().filter(|n| n.is_finite()).map(|n| format_g(n, 10)).unwrap_or_default();
    }
    v.str().unwrap_or("").to_string()
}

/// A picker's value as the row has it saved; a server without a mode asks, as the server's own default does.
fn saved_pick(row: &Json, p: usize) -> &str {
    match row.get(SSH_PICK_KEYS[p]).str_nonempty() {
        Some(v) => v,
        None if p == SP_MODE => "ask",
        None => "",
    }
}

fn saved_enabled(row: &Json) -> bool {
    !row.get("enabled").bool_is(false)
}

fn key_down(vk: u16) -> bool {
    // SAFETY: GetKeyState only reads this thread's keyboard state.
    unsafe { GetKeyState(vk as i32) as u16 & 0x8000 != 0 }
}

fn focus(edit: Option<HWND>) {
    if let Some(edit) = edit {
        // SAFETY: focuses our own child Edit.
        unsafe {
            let _ = SetFocus(Some(edit));
        }
    }
}

/// What a box's key asks of its form.
type FormCall = dyn FnOnce(&mut SshForm, &Cx);

/// Tab, Return, Ctrl+S, Ctrl+A and Escape in a box, and the wheel over it scrolls the page (C `ssh_field_proc`). The
/// reference data is a leaked `Box<WeakScreen>`, taken back when the box is destroyed.
unsafe extern "system" fn field_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM, id: usize, data: usize) -> LRESULT {
    let f = id;
    // SAFETY: `data` is the `Box<WeakScreen>` `ensure_controls` gave this subclass; it lives until WM_NCDESTROY.
    let weak = unsafe { &*(data as *const WeakScreen) };
    let ctrl = key_down(VK_CONTROL.0);
    let on_form = |g: Box<FormCall>| {
        if let Some(screen) = weak.upgrade() {
            screen.call(move |s, cx| {
                if let Some(s) = s.as_any_mut().downcast_mut::<SshForm>() {
                    g(s, cx);
                }
            });
        }
    };
    match msg {
        WM_KEYDOWN => {
            let vk = wp.0 as u16;
            if vk == VK_TAB.0 {
                let step = if key_down(VK_SHIFT.0) { -1 } else { 1 };
                on_form(Box::new(move |s, _| focus(s.edits[s.next_field(f, step)])));
                return LRESULT(0);
            }
            if ctrl && vk == b'S' as u16 {
                on_form(Box::new(|s, cx| s.save(cx)));
                return LRESULT(0);
            }
            if ctrl && vk == b'A' as u16 {
                // SAFETY: selects all of our own Edit's text.
                unsafe {
                    SendMessageW(hwnd, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
                }
                return LRESULT(0);
            }
            if vk == VK_ESCAPE.0 {
                // SAFETY: focus moves to the pane that owns the box.
                unsafe {
                    let _ = SetFocus(GetParent(hwnd).ok());
                }
                return LRESULT(0);
            }
            if vk == VK_RETURN.0 {
                on_form(Box::new(move |s, _| focus(s.edits[s.next_field(f, 1)])));
                return LRESULT(0);
            }
        }
        WM_CHAR => {
            if matches!(wp.0, 0x09 | 0x13 | 0x01 | 0x1B | 0x0D) {
                return LRESULT(0);
            }
        }
        WM_MOUSEWHEEL => {
            // SAFETY: the wheel goes on to the pane, which scrolls the page.
            unsafe {
                if let Ok(parent) = GetParent(hwnd) {
                    SendMessageW(parent, msg, Some(wp), Some(lp));
                }
            }
            return LRESULT(0);
        }
        WM_NCDESTROY => {
            // SAFETY: the subclass installed in `ensure_controls`; its data is freed once, here.
            unsafe {
                let _ = RemoveWindowSubclass(hwnd, Some(field_proc), id);
                drop(Box::from_raw(data as *mut WeakScreen));
            }
        }
        _ => {}
    }
    // SAFETY: the default handling of the subclassed Edit.
    unsafe { DefSubclassProc(hwnd, msg, wp, lp) }
}

impl SshForm {
    /// A box's text as the form was filled: a saved server's database username is the one read back, never in its row.
    pub(crate) fn ssh_text(&self, f: usize) -> String {
        if f == S_DBUSER && self.row.get("dbUsername").str().is_none() {
            return self.db_user.clone().unwrap_or_default();
        }
        field_text(&self.row, f)
    }

    /// Whether a database login is stored with this server (C `screen_settings_ssh_has_login`).
    pub(crate) fn has_login(&self) -> bool {
        self.id != 0.0 && self.row.get("hasDbCredentials").bool_is(true)
    }

    /// Whether the server stores a database login with each SSH server. One from before that drops the fields without
    /// a word, so the Database tab is offered only when its catalog names the route that reads a login back.
    pub(crate) fn db_offered() -> bool {
        store::supports("ssh_db_credentials")
    }

    /// The password box's cue says whether leaving it empty keeps a stored password.
    fn password_cue(&self) {
        let Some(edit) = self.edits[S_DBPASS] else { return };
        set_cue(edit, if self.has_login() { "stored; leave empty to keep it" } else { "empty = no password" });
    }

    /// Sets a box's text as a fill, not an edit: its change notice, which arrives after the callback running now when
    /// it is deferred, is then known to be no edit.
    pub(crate) fn put_text(&mut self, f: usize, text: &str) {
        let Some(edit) = self.edits[f] else { return };
        set_edit_text(edit, text);
        self.known[f] = self.text_hash(text);
    }

    /// C `screen_settings_ssh_fill`: the form takes the row's values.
    pub(crate) fn fill(&mut self) {
        self.enabled = saved_enabled(&self.row);
        for p in 0..SP_COUNT {
            self.picks[p] = Some(saved_pick(&self.row, p).to_string());
        }
        self.filling = true;
        for f in 0..S_COUNT {
            if self.edits[f].is_none() || f == S_PASSWORD || f == S_SUDO_PASSWORD {
                continue;
            }
            let text = self.ssh_text(f);
            self.put_text(f, &text);
        }
        self.filling = false;
        self.dirty = self.secrets.changed();
        self.secret_controls();
        self.password_cue();
    }

    /// Whether a tab holds a change not saved yet, for the dot after its title (C `screen_settings_ssh_tab_changed`).
    pub(crate) fn tab_changed(&self, tab: usize) -> bool {
        if tab == ST_SERVER {
            if self.secrets.changed() || self.enabled != saved_enabled(&self.row) {
                return true;
            }
            for p in 0..SP_COUNT {
                if self.picks[p].as_deref().unwrap_or("") != saved_pick(&self.row, p) {
                    return true;
                }
            }
        }
        for f in 0..S_COUNT {
            let Some(edit) = self.edits[f] else { continue };
            if f == S_PASSWORD || f == S_SUDO_PASSWORD || field_tab(f) != tab {
                continue;
            }
            if edit_text(edit) != self.ssh_text(f) {
                return true;
            }
        }
        false
    }

    pub(crate) fn form_changed(&self) -> bool {
        self.tab_changed(ST_SERVER) || self.tab_changed(ST_DATABASE)
    }

    /// Something was edited (C `screen_settings_ssh_changed`).
    pub(crate) fn changed(&mut self, cx: &Cx) {
        if self.filling {
            return;
        }
        self.revision += 1;
        if !self.dirty {
            self.dirty = true;
            cx.header_changed();
        }
        let changed = self.form_changed();
        if changed != self.tab_dot {
            self.tab_dot = changed;
            cx.relayout();
        }
    }

    // MARK: The edits

    /// Moves the boxes over where the layout put them (C `screen_settings_ssh_place`).
    pub(crate) fn place_edits(&mut self, cx: &Cx, content: &RECT, scroll_y: i32) {
        let m = cx.pane().map_or(0, |p| margin_of(&p));
        for f in 0..S_COUNT {
            let Some(e) = self.edits[f] else { continue };
            // SAFETY: moving, clipping, showing and hiding our own child Edit; the region is handed to the window.
            unsafe {
                if !self.shown || !self.laid[f] {
                    let _ = ShowWindow(e, SW_HIDE);
                    continue;
                }
                let lr = self.rects[f];
                let r = RECT {
                    left: content.left + m + lr.left,
                    top: content.top + lr.top - scroll_y,
                    right: content.left + m + lr.right,
                    bottom: content.top + lr.bottom - scroll_y,
                };
                let mut visible = RECT::default();
                if !IntersectRect(&mut visible, &r, content).as_bool() {
                    let _ = ShowWindow(e, SW_HIDE);
                    continue;
                }
                let _ = MoveWindow(e, r.left, r.top, r.right - r.left, r.bottom - r.top, true);
                let clipped = !EqualRect(&visible, &r).as_bool();
                if clipped {
                    let rgn = CreateRectRgn(visible.left - r.left, visible.top - r.top, visible.right - r.left, visible.bottom - r.top);
                    SetWindowRgn(e, Some(rgn), true);
                } else if self.clipped[f] {
                    SetWindowRgn(e, None, true);
                }
                self.clipped[f] = clipped;
                let _ = ShowWindow(e, SW_SHOWNA);
            }
        }
    }

    /// The next box laid out on this tab, `step` 1 or -1, wrapping; `from` when there is none.
    pub(crate) fn next_field(&self, from: usize, step: isize) -> usize {
        let n = S_COUNT as isize;
        for k in 1..=n {
            let f = ((from as isize + step * k) % n + n) % n;
            let f = f as usize;
            if self.edits[f].is_some() && self.laid[f] {
                return f;
            }
        }
        from
    }

    /// The boxes are created once the pane is known (C `screen_settings_ssh_ensure_controls`).
    pub(crate) fn ensure_controls(&mut self, cx: &Cx) {
        if self.edits[0].is_some() {
            return;
        }
        let Some(owner) = cx.hwnd() else { return };
        for f in 0..S_COUNT {
            let d = &SSH_FIELDS[f];
            let number = d.kind == FieldKind::Number;
            let mut style = ES_AUTOHSCROLL;
            if number {
                style |= ES_NUMBER;
            }
            if f == S_DBPASS || f == S_PASSWORD || f == S_SUDO_PASSWORD {
                style |= ES_PASSWORD;
            }
            // SAFETY: a child Edit of the pane, destroyed in `release`; its subclass frees its data on WM_NCDESTROY.
            let edit = unsafe {
                let module = GetModuleHandleW(None).ok().map(Into::into);
                let Ok(edit) = CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    w!("EDIT"),
                    w!(""),
                    WS_CHILD | WS_TABSTOP | WINDOW_STYLE(style),
                    0,
                    0,
                    10,
                    10,
                    Some(owner),
                    Some(HMENU((ID_SSH_FIELD as usize + f) as _)),
                    module,
                    None,
                ) else {
                    continue;
                };
                let fid = if d.mono { FontId::Mono } else { FontId::Body };
                SendMessageW(edit, WM_SETFONT, Some(WPARAM(font(fid).0 as usize)), Some(LPARAM(1)));
                SendMessageW(edit, EM_SETLIMITTEXT, Some(WPARAM(if number { 5 } else { 1024 })), Some(LPARAM(0)));
                let data = Box::into_raw(Box::new(cx.screen().downgrade())) as usize;
                if !SetWindowSubclass(edit, Some(field_proc), f, data).as_bool() {
                    drop(Box::from_raw(data as *mut WeakScreen));
                }
                edit
            };
            set_cue(edit, d.cue.unwrap_or(""));
            theme_apply_control(edit);
            self.edits[f] = Some(edit);
            self.known[f] = self.text_hash("");
        }
        // The edits take the row's text; what was picked or ticked before they existed stays as it is.
        self.filling = true;
        for f in 0..S_COUNT {
            let text = self.ssh_text(f);
            self.put_text(f, &text);
        }
        self.filling = false;
        self.password_cue();
        self.secret_controls();
    }

    /// The stored database username, read back so the box shows it; the password that comes with it is not kept.
    fn login_done(&mut self, cx: &Cx, req: Request) {
        // C also checks `req->client != s->account`: the request was made only while the form was current, so the
        // connection check below covers it.
        if !self.current() {
            return;
        }
        let login = if req.ok { req.result.as_ref().map(|r| r.get("credentials").clone()) } else { None };
        let Some(login) = login.filter(Json::is_object) else {
            store::request_error_into(&mut self.login_error, &req);
            cx.relayout();
            return;
        };
        self.login_error = None;
        let user = login.get("username").str().unwrap_or("").to_string();
        // The box takes it unless something was typed in it meanwhile.
        let untouched = self.edits[S_DBUSER].is_none_or(|e| edit_text(e).is_empty());
        self.db_user = Some(user.clone());
        if untouched && self.edits[S_DBUSER].is_some() {
            self.filling = true;
            self.put_text(S_DBUSER, &user);
            self.filling = false;
        }
        // Filling the box is no edit; one typed meanwhile is now measured against the username read back.
        if self.dirty {
            self.changed(cx);
        }
        cx.relayout();
    }

    /// Reads the stored database username back, once (C `screen_settings_ssh_load_login`).
    pub(crate) fn load_login(&mut self, cx: &Cx) {
        if !self.current() {
            return;
        }
        if self.db_user.is_some()
            || store::is_pending(&self.req_login)
            || self.login_error.is_some()
            || !self.has_login()
            || !store::supports("ssh_db_credentials")
        {
            return;
        }
        let mut args = Json::object();
        args.set_num("id", self.id);
        self.req_login = Some(store::call("ssh_db_credentials", args, 0, cx.deliver(|s: &mut SshForm, cx, req| s.login_done(cx, req))));
    }

    /// The project or permission mode picker, as a menu under the pointer (C `screen_settings_ssh_pick`).
    pub(crate) fn pick(&mut self, cx: &Cx, p: usize, pt: POINT) {
        let Some(hwnd) = cx.hwnd() else { return };
        let now = self.picks[p].clone().unwrap_or_default();
        let rows = settings_project_rows().unwrap_or_default();
        let mut n = 0;
        // SAFETY: a popup menu made, tracked and destroyed here, owned by the pane's window.
        let chosen = unsafe {
            let Ok(m) = CreatePopupMenu() else { return };
            if p == SP_MODE {
                append_item(m, 1, mode_title(Some("ask")), now == "ask", true);
                append_item(m, 2, mode_title(Some("allow")), now == "allow", true);
            } else {
                n = rows.count();
                let mut listed = false;
                for i in 0..n {
                    let Some(repo) = rows.at(i).get("repo").str() else { continue };
                    listed |= repo == now;
                    append_item(m, i as u32 + 1, repo, repo == now, true);
                }
                // A project that is gone stays picked rather than being swapped for another; the server refuses it on
                // save.
                if !now.is_empty() && !listed {
                    append_item(m, 9999, &format!("{now} (not a project)"), true, false);
                }
                if n == 0 && now.is_empty() {
                    append_item(m, 9999, "No projects yet", false, false);
                }
            }
            let chosen = TrackPopupMenu(m, TPM_RETURNCMD | TPM_LEFTALIGN | TPM_TOPALIGN, pt.x, pt.y, None, hwnd, None);
            let _ = DestroyMenu(m);
            chosen.0 as usize
        };
        let value = if p == SP_MODE && (chosen == 1 || chosen == 2) {
            Some(if chosen == 1 { "ask" } else { "allow" }.to_string())
        } else if p == SP_REPO && chosen >= 1 && chosen - 1 < n {
            rows.at(chosen - 1).get("repo").str().map(str::to_string)
        } else {
            None
        };
        if let Some(value) = value
            && value != now
        {
            self.picks[p] = Some(value);
            self.changed(cx);
            cx.relayout();
        }
    }
}
