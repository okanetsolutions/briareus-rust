//! Port of app/saved_prompts.c, app/saved_prompts_menu.c, app/saved_prompts.h and app/saved_prompts_internal.h: the
//! 📚 saved-prompt library of a composer. The picker is bound to one composer, project and connection; it only
//! changes the draft, never sends.
//!
//! The C picker called back into its owner through function pointers. Here the owner is passed in where the C called
//! `p->current`, `p->draft` or `p->insert`: as a [`PromptOwner`] (the screen itself, from its own callbacks). The
//! picker's own completions reach the owner through its screen (`ScreenRef::call`), downcast with the `as_owner`
//! function given at construction, or, for an owner that is not a screen (the errand input dialog), through the
//! [`Reach`] function it was made with.

use crate::app;
use crate::dialogs;
use crate::screens::{Screen, ScreenRef, WeakScreen};
use crate::store::{self, Request, RequestOptions, Slot, with_store};
use briareus_core::api::ApiClient;
use briareus_core::json::Json;
use briareus_core::saved_prompt::{saved_prompt_create, saved_prompt_edit, saved_prompt_insert, saved_prompt_list, saved_prompt_scope_allowed};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, EndMenu, GA_ROOT, GetAncestor, GetCursorPos, GetForegroundWindow, HMENU,
    KillTimer, MF_GRAYED, MF_SEPARATOR, MF_STRING, SetTimer, TPM_LEFTALIGN, TPM_RETURNCMD, TPM_TOPALIGN, TrackPopupMenu,
};
use windows::core::PCWSTR;

pub const PICK_SAVE: i32 = 1;
pub const PICK_EDIT: i32 = 2;
pub const PICK_DELETE: i32 = 3;
pub const PICK_RETRY: i32 = 4;
pub const PICK_RESUME: i32 = 5;
pub const PICK_ROW: i32 = 100;

/// What the picker asks of its composer (C `PromptOwnerCurrent`, `PromptDraft`, `PromptInsert`).
pub trait PromptOwner {
    /// Whether the composer is still the one bound to this project and identity.
    fn prompt_current(&self, repo: Option<&str>, identity: &str) -> bool;
    /// The current draft, LF line ends.
    fn prompt_draft(&self) -> String;
    /// Changes only the draft; it must never send a message.
    fn prompt_insert(&mut self, body: &str);
}

/// Finds the owner in its screen, for the picker's completions.
pub type AsOwner = fn(&mut dyn Screen) -> Option<&mut dyn PromptOwner>;

/// Runs its argument with an owner that is not a screen, while that owner lives; false once it is gone.
pub type Reach = Rc<dyn Fn(&mut dyn FnMut(&mut dyn PromptOwner)) -> bool>;

/// How the picker's completions reach its owner.
#[derive(Clone)]
enum Link {
    /// A composer screen, downcast with its `AsOwner`.
    Screen(WeakScreen, AsOwner),
    /// A modal dialog's state (C `prompt_picker_dialog_new`'s `ctx`).
    Reach(Reach),
}

impl Link {
    fn screen(&self) -> Option<ScreenRef> {
        match self {
            Link::Screen(s, _) => s.upgrade(),
            Link::Reach(_) => None,
        }
    }
}

struct Inner {
    link: Link,
    window: Option<HWND>,
    client: Option<Arc<ApiClient>>,
    device: Json,
    repo: Option<String>,
    identity: String,
    key: String,
    read: Slot,
    write: Slot,
    rows: Option<Json>,
    original: Option<Json>,
    error: Option<String>,
    notice: Option<String>,
    title: Option<String>,
    body: Option<String>,
    /// -1 no retained dialog; 0 create; positive: the server prompt's id.
    editing: i32,
    everywhere: bool,
    shown: bool,
    modal: bool,
    retired: bool,
    loaded: bool,
    generation: u32,
    visibility_generation: u32,
    epoch: f64,
    /// Where and when 📚 was clicked, and the timer for its Loading fallback.
    open_at: Option<(POINT, f64, usize)>,
    /// Where the menu is open showing "Loading saved prompts...", while it is.
    loading_menu: Option<POINT>,
    /// Where to open the menu again once the read that closed its Loading menu is in.
    reopen_at: Option<POINT>,
}

const OPEN_WAIT_MS: u32 = 500;

thread_local! {
    static OPEN_TIMERS: RefCell<HashMap<usize, PromptPicker>> = RefCell::new(HashMap::new());
}

/// A composer's prompt library (C `PromptPicker`). Clones are the same picker.
#[derive(Clone)]
pub struct PromptPicker(Rc<RefCell<Inner>>);

unsafe extern "system" fn open_timeout(_hwnd: HWND, _msg: u32, id: usize, _tick: u32) {
    // SAFETY: a thread timer this module set.
    let _ = unsafe { KillTimer(None, id) };
    let picker = OPEN_TIMERS.with(|timers| timers.borrow_mut().remove(&id));
    if let Some(picker) = picker {
        picker.with_owner(move |p, o| {
            let open_at = p.0.borrow().open_at;
            if let Some((pt, _, timer)) = open_at
                && timer == id
            {
                p.0.borrow_mut().open_at = None;
                if p.foreground() {
                    p.open_menu(o, pt, false);
                }
            }
        });
    }
}

fn now() -> f64 {
    // SAFETY: plain query.
    unsafe { GetTickCount64() as f64 / 1000.0 }
}

fn account(client: &Option<Arc<ApiClient>>, device: &Json) -> bool {
    with_store(|s| {
        s.has_device
            && match (&s.client, client) {
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                _ => false,
            }
            && s.device.to_json().equal(device)
    })
}

/// The shared library state of a connection (store `prompt_state[key]`), made an object when it is not.
fn with_state<R>(key: &str, f: impl FnOnce(&mut Json) -> R) -> R {
    with_store(|s| {
        if !s.prompt_state.is_object() {
            s.prompt_state = Json::object();
        }
        if !s.prompt_state.get(key).is_object() {
            s.prompt_state.set(key, Json::object());
        }
        f(s.prompt_state.get_mut(key).expect("the state was just made"))
    })
}

fn write_answer(r: &Request) -> bool {
    if !r.ok {
        return false;
    }
    let result = r.result.as_ref().unwrap_or(&Json::Null);
    if r.operation == "delete_prompt" {
        return result.get("ok").bool_is(true);
    }
    let p = result.get("prompt");
    if p.get("id").int_or(0) <= 0 {
        return false;
    }
    if r.operation == "update_prompt" && !p.get("id").equal(r.args.get("id")) {
        return false;
    }
    p.get("title").str_nonempty().is_some() && p.get("body").str().is_some()
}

fn menu_item(menu: HMENU, id: i32, text: &str, enabled: bool) {
    // Prompt titles are data, not menu mnemonics.
    let wide: Vec<u16> = text.replace('&', "&&").encode_utf16().chain(Some(0)).collect();
    let flags = MF_STRING | if enabled { Default::default() } else { MF_GRAYED };
    // SAFETY: a menu this module made; the string outlives the call.
    unsafe {
        let _ = AppendMenuW(menu, flags, id as usize, PCWSTR(wide.as_ptr()));
    }
}

impl PromptPicker {
    /// A picker for `owner`'s composer (C `prompt_picker_new`).
    pub fn new(owner: &ScreenRef, as_owner: AsOwner, repo: Option<&str>, identity: &str) -> PromptPicker {
        Self::make(Link::Screen(owner.downgrade(), as_owner), None, repo, identity)
    }
    /// A picker whose popups and editors go to the modal window `window`, whose owner `reach` finds (C
    /// `prompt_picker_dialog_new`).
    pub fn dialog_new(window: HWND, reach: Reach, repo: Option<&str>, identity: &str) -> PromptPicker {
        Self::make(Link::Reach(reach), Some(window), repo, identity)
    }
    fn make(link: Link, window: Option<HWND>, repo: Option<&str>, identity: &str) -> PromptPicker {
        let (client, device) = with_store(|s| (s.client.clone(), s.device.to_json()));
        let key = device.serialize(true);
        PromptPicker(Rc::new(RefCell::new(Inner {
            link,
            window,
            client,
            device,
            repo: repo.map(str::to_string),
            identity: identity.to_string(),
            key,
            read: None,
            write: None,
            rows: None,
            original: None,
            error: None,
            notice: None,
            title: None,
            body: None,
            editing: -1,
            everywhere: false,
            shown: false,
            modal: false,
            retired: false,
            loaded: false,
            generation: 0,
            visibility_generation: 0,
            epoch: 0.0,
            open_at: None,
            loading_menu: None,
            reopen_at: None,
        })))
    }

    /// Retires the picker: its requests are cancelled (C `prompt_picker_free`).
    pub fn free(&self) {
        let (read, write) = {
            let mut p = self.0.borrow_mut();
            p.retired = true;
            p.shown = false;
            p.open_at = None;
            p.reopen_at = None;
            (p.read.take(), p.write.take())
        };
        drop((read, write));
    }

    /// C `prompt_picker_visible`.
    pub fn visible(&self, shown: bool) {
        let read = {
            let mut p = self.0.borrow_mut();
            p.shown = shown;
            p.generation += 1;
            p.visibility_generation += 1;
            if shown {
                None
            } else {
                p.loaded = false;
                p.rows = None;
                p.open_at = None;
                p.reopen_at = None;
                p.read.take()
            }
        };
        drop(read);
    }

    /// Whether the picker is still bound to this project and connection, even while hidden (C `prompt_picker_bound_to`).
    pub fn bound_to(&self, repo: Option<&str>) -> bool {
        let p = self.0.borrow();
        !p.retired && p.repo.as_deref() == repo && account(&p.client, &p.device)
    }

    /// Owner and account validity, independent of prompt capability (C `prompt_picker_owner_current`).
    pub fn owner_current(&self, o: &dyn PromptOwner) -> bool {
        let (repo, identity) = {
            let p = self.0.borrow();
            if p.retired || !p.shown || !account(&p.client, &p.device) {
                return false;
            }
            // A screen retired from a nested modal loop is no owner any more, though its callback is still running.
            if p.window.is_none() && p.link.screen().is_none() {
                return false;
            }
            (p.repo.clone(), p.identity.clone())
        };
        o.prompt_current(repo.as_deref(), &identity)
    }

    /// C `prompt_picker_current`.
    pub fn current(&self, o: &dyn PromptOwner) -> bool {
        if !self.owner_current(o) || !store::supports("prompts") {
            return false;
        }
        let repo = self.0.borrow().repo.clone();
        with_store(|s| saved_prompt_scope_allowed(Some(s.device.permission.as_str()).filter(|p| !p.is_empty()), &s.device.repos, repo.as_deref()))
    }

    /// C `prompt_picker_offered`.
    pub fn offered(&self, o: &dyn PromptOwner) -> bool {
        self.current(o)
    }

    /// The connection's library state for this device (C `prompt_picker_state`).
    pub fn state(&self) -> Json {
        let key = self.0.borrow().key.clone();
        with_store(|s| s.prompt_state.get(&key).clone())
    }

    /// Sets the state's cooldown (tests: `expire`).
    #[cfg(test)]
    pub(crate) fn set_until(&self, until: f64) {
        let key = self.0.borrow().key.clone();
        with_state(&key, |s| s.set_num("until", until));
    }

    /// C `prompt_picker_writable`.
    pub fn writable(&self, o: &dyn PromptOwner, operation: &str) -> bool {
        if !self.current(o) || store::is_pending(&self.0.borrow().write) || !store::supports(operation) {
            return false;
        }
        // Defense even against a catalog accidentally advertising weaker access for writes.
        if with_store(|s| s.device.permission != "admin") {
            return false;
        }
        let state = self.state();
        if state.get("pending").bool_is(true) || state.get("uncertain").bool_is(true) {
            return false;
        }
        now() >= state.get("until").num_or(0.0)
    }

    /// The owner's footer redraws (C `prompt_picker_changed`).
    fn changed(&self, o: &dyn PromptOwner) {
        if !self.current(o) {
            return;
        }
        let owner = self.0.borrow().link.screen();
        if let Some(pane) = owner.and_then(|s| s.pane()) {
            pane.footer_changed();
        }
    }

    /// C `prompt_picker_clear_edit`.
    pub fn clear_edit(&self) {
        let mut p = self.0.borrow_mut();
        p.title = None;
        p.body = None;
        p.original = None;
        p.editing = -1;
    }

    // Readers for the owner and tests.
    pub fn rows(&self) -> Option<Json> {
        self.0.borrow().rows.clone()
    }
    pub fn loaded(&self) -> bool {
        self.0.borrow().loaded
    }
    pub fn error(&self) -> Option<String> {
        self.0.borrow().error.clone()
    }
    pub fn notice(&self) -> Option<String> {
        self.0.borrow().notice.clone()
    }
    pub fn editing(&self) -> i32 {
        self.0.borrow().editing
    }
    pub fn edit_values(&self) -> (Option<String>, Option<String>) {
        let p = self.0.borrow();
        (p.title.clone(), p.body.clone())
    }
    pub fn reading(&self) -> bool {
        store::is_pending(&self.0.borrow().read)
    }
    pub fn generations(&self) -> (u32, u32) {
        let p = self.0.borrow();
        (p.generation, p.visibility_generation)
    }
    pub fn repo(&self) -> Option<String> {
        self.0.borrow().repo.clone()
    }

    /// Runs `f` with the owner, now or once its screen's running callback returns; never once it is gone.
    fn with_owner(&self, f: impl FnOnce(&PromptPicker, &mut dyn PromptOwner) + 'static) {
        self.reach_owner(f);
    }

    /// [`with_owner`](Self::with_owner), saying whether the owner was still there to reach (a screen's busy callback
    /// queues the call).
    fn reach_owner(&self, f: impl FnOnce(&PromptPicker, &mut dyn PromptOwner) + 'static) -> bool {
        let link = self.0.borrow().link.clone();
        let picker = self.clone();
        match link {
            Link::Screen(owner, as_owner) => {
                let Some(screen) = owner.upgrade() else { return false };
                screen.call(move |s, _cx| {
                    if let Some(o) = as_owner(s) {
                        f(&picker, o);
                    }
                });
                true
            }
            Link::Reach(reach) => {
                let mut f = Some(f);
                reach(&mut |o| {
                    if let Some(f) = f.take() {
                        f(&picker, o);
                    }
                })
            }
        }
    }

    /// A finalizer that survives navigation and records cooldowns and interlocks even when the owner was cancelled. It
    /// never applies an old account's result to a replacement connection.
    fn completion(&self, write: bool) -> store::Finalizer {
        let (client, device, key) = {
            let p = self.0.borrow();
            (p.client.clone(), p.device.clone(), p.key.clone())
        };
        Box::new(move |r: &Request| {
            if !account(&client, &device) {
                r.auth_checked.set(true);
                return;
            }
            let (status, mut retry) = r.error.as_ref().map_or((0, -1.0), |e| (e.status, e.retry_after));
            if status == 429 && retry < 0.0 {
                retry = 60.0;
            }
            let uncertain = !write_answer(r) && (r.ok || r.outcome_unknown());
            with_state(&key, |s| {
                if !r.ok {
                    let until = s.get("until").num_or(0.0).max(now() + retry.max(2.0));
                    s.set_num("until", until);
                }
                if write {
                    s.set_bool("pending", false);
                    s.set_bool("uncertain", uncertain);
                    // Invalidate all open scoped lists, including on a refusal or uncertain result.
                    let epoch = s.get("epoch").num_or(0.0) + 1.0;
                    s.set_num("epoch", epoch);
                }
            });
            if let Some(e) = r.error.as_ref().filter(|e| e.unauthorized()) {
                r.auth_checked.set(true);
                store::invalidate_credentials(e);
            }
        })
    }

    fn read_done(&self, o: &mut dyn PromptOwner, r: Request) {
        let (open_at, reopen_at) = {
            let mut p = self.0.borrow_mut();
            (p.open_at.take(), p.reopen_at.take())
        };
        if !self.current(o) {
            return;
        }
        let epoch = self.state().get("epoch").num_or(0.0);
        {
            let mut p = self.0.borrow_mut();
            if epoch != p.epoch {
                p.loaded = false;
                return;
            }
            let rows = if r.ok { r.result.as_ref().and_then(|res| saved_prompt_list(res, p.repo.as_deref())) } else { None };
            p.error = if rows.is_none() { Some(r.error_or_unexpected()) } else { None };
            p.rows = rows;
            p.loaded = true;
            p.generation += 1;
        }
        self.changed(o);
        if let Some(pt) = reopen_at {
            if self.0.borrow().modal {
                // Reached from inside the Loading menu's own loop (a dialog's owner): it opens again once that returns.
                self.0.borrow_mut().reopen_at = Some(pt);
            } else if self.foreground() {
                self.open_menu(o, pt, false);
            }
        } else if let Some((pt, at, _)) = open_at {
            if now() - at > f64::from(OPEN_WAIT_MS) / 1000.0 {
                // A read completion can be dispatched ahead of a timer that's already due.
                self.0.borrow_mut().open_at = open_at;
            } else if self.foreground() {
                self.open_menu(o, pt, false);
            }
        }
    }

    /// C `prompt_picker_read`.
    pub fn read(&self, o: &dyn PromptOwner) {
        {
            let p = self.0.borrow();
            if store::is_pending(&p.read) || store::is_pending(&p.write) {
                return;
            }
        }
        if !self.current(o) {
            return;
        }
        let state = self.state();
        if now() < state.get("until").num_or(0.0) {
            return;
        }
        let repo = {
            let mut p = self.0.borrow_mut();
            p.epoch = state.get("epoch").num_or(0.0);
            p.loaded = false;
            p.generation += 1;
            p.rows = None;
            p.error = None;
            p.repo.clone()
        };
        let mut args = Json::object();
        args.set_str("repo", repo.as_deref());
        let me = self.clone();
        let options = RequestOptions { completed: Some(self.completion(false)), ..Default::default() };
        let handle = store::call_with("prompts", args, 0, options, move |r| {
            // The menu's own loop runs this; its owner, a screen whose callback opened the menu, is reached only once
            // the menu returns.
            me.close_loading_menu();
            me.with_owner(move |p, o| p.read_done(o, r));
        });
        self.0.borrow_mut().read = Some(handle);
    }

    /// Closes the open Loading menu, a modal one built before the rows came, so the menu can open again with them.
    fn close_loading_menu(&self) {
        let Some(pt) = self.0.borrow_mut().loading_menu.take() else { return };
        self.0.borrow_mut().reopen_at = Some(pt);
        // SAFETY: ends this thread's active menu, the Loading menu `open_menu` is tracking.
        let _ = unsafe { EndMenu() };
    }

    fn write_done(&self, o: &mut dyn PromptOwner, r: Request) {
        // Completion still retires accepted edits while hidden: otherwise a successful create could reappear as Resume
        // and create a duplicate on the next visit.
        {
            let p = self.0.borrow();
            if !account(&p.client, &p.device) {
                return;
            }
        }
        if write_answer(&r) {
            self.clear_edit();
            self.0.borrow_mut().notice = None;
        } else {
            self.0.borrow_mut().notice = Some(r.error_or_unexpected());
        }
        {
            let mut p = self.0.borrow_mut();
            p.loaded = false;
            p.rows = None;
            p.generation += 1;
        }
        // Reads are safe after uncertain writes too, but never resubmit the write.
        self.read(o);
        self.changed(o);
    }

    /// C `prompt_picker_write`.
    pub fn write(&self, o: &dyn PromptOwner, operation: &str, args: Option<Json>) {
        let Some(args) = args else { return };
        if !self.writable(o, operation) {
            return;
        }
        let (read, key) = {
            let mut p = self.0.borrow_mut();
            p.loaded = false;
            p.generation += 1;
            p.open_at = None;
            p.reopen_at = None;
            (p.read.take(), p.key.clone())
        };
        drop(read);
        with_state(&key, |s| s.set_bool("pending", true));
        let me = self.clone();
        let options = RequestOptions { completed: Some(self.completion(true)), ..Default::default() };
        let handle = store::call_with(operation, args, 0, options, move |r| {
            // A hidden or busy owner still retires the accepted edit; so does one that is gone.
            let accepted = write_answer(&r);
            if !me.reach_owner(move |p, o| p.write_done(o, r)) && accepted {
                me.clear_edit();
            }
        });
        self.0.borrow_mut().write = Some(handle);
    }

    // MARK: - The menu

    fn popup_owner(&self) -> HWND {
        let p = self.0.borrow();
        p.window.or_else(|| p.link.screen().and_then(|s| s.pane()).map(|pane| pane.hwnd())).unwrap_or_default()
    }

    fn foreground(&self) -> bool {
        // SAFETY: plain window queries.
        let root = unsafe { GetAncestor(self.popup_owner(), GA_ROOT) };
        !root.is_invalid() && root == unsafe { GetForegroundWindow() }
    }

    fn dialog_owner(&self) -> HWND {
        self.0.borrow().window.unwrap_or_else(app::dialog_owner)
    }

    fn popup(&self, menu: HMENU, pt: POINT) -> i32 {
        let owner = self.popup_owner();
        // SAFETY: a menu this module made, destroyed once after the modal call.
        unsafe {
            let id = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_LEFTALIGN | TPM_TOPALIGN, pt.x, pt.y, None, owner, None).0;
            let _ = DestroyMenu(menu);
            id
        }
    }

    fn row_current(&self, o: &dyn PromptOwner, row: &Json) -> bool {
        if !self.current(o) {
            return false;
        }
        let epoch = self.state().get("epoch").num_or(0.0);
        let p = self.0.borrow();
        let Some(rows) = p.rows.as_ref().filter(|_| p.loaded) else { return false };
        if p.epoch != epoch {
            return false;
        }
        rows.items().iter().any(|r| r.equal(row))
    }

    /// Inserts a row's body into the draft (C `prompt_picker_insert_row`).
    pub fn insert_row(&self, o: &mut dyn PromptOwner, row: &Json) {
        if !self.row_current(o, row) {
            return;
        }
        let body = row.get("body").str().unwrap_or("").to_string();
        o.prompt_insert(&body);
    }

    fn dialog_current(&self, o: &dyn PromptOwner, generation: u32) -> bool {
        self.current(o) && self.0.borrow().generation == generation
    }

    fn submit_dialog(&self, o: &mut dyn PromptOwner) {
        let editing = self.0.borrow().editing;
        let op = if editing != 0 { "update_prompt" } else { "create_prompt" };
        if !self.writable(o, op) {
            return;
        }
        let original = self.0.borrow().original.clone();
        if editing != 0 && !original.as_ref().is_some_and(|r| self.row_current(o, r)) {
            return;
        }
        let (title, body, generation) = {
            let p = self.0.borrow();
            (p.title.clone().unwrap_or_default(), p.body.clone().unwrap_or_default(), p.generation)
        };
        let caption = if editing != 0 { "Edit saved prompt" } else { "Save as a prompt" };
        let answer = dialogs::dialog_edit_item(self.dialog_owner(), caption, &title, &body);
        let Some((title, body)) = answer else { return };
        if !self.dialog_current(o, generation) {
            return;
        }
        let repo = {
            let mut p = self.0.borrow_mut();
            p.title = Some(title);
            p.body = Some(body);
            p.repo.clone()
        };
        if editing == 0 && repo.is_some() {
            let mut pt = POINT::default();
            // SAFETY: plain query; the menu is made and destroyed here.
            let menu = unsafe {
                let _ = GetCursorPos(&mut pt);
                CreatePopupMenu()
            };
            let Ok(menu) = menu else { return };
            menu_item(menu, 1, "This project only", true);
            menu_item(menu, 2, "Every project", true);
            let chosen = self.popup(menu, pt);
            if chosen == 0 || !self.dialog_current(o, generation) {
                return;
            }
            self.0.borrow_mut().everywhere = chosen == 2;
        }
        if !self.dialog_current(o, generation) {
            return;
        }
        let args = {
            let p = self.0.borrow();
            if editing != 0 {
                p.original.as_ref().and_then(|orig| saved_prompt_edit(orig, p.title.as_deref(), p.body.as_deref()))
            } else {
                saved_prompt_create(p.title.as_deref(), p.body.as_deref(), if p.everywhere { None } else { p.repo.as_deref() })
            }
        };
        let Some(args) = args else {
            self.0.borrow_mut().notice =
                Some("Enter a title (up to 120) and a body (up to 20000 UTF-16 units). Your edits are kept in Resume.".to_string());
            return;
        };
        if args.count() == 0 {
            self.clear_edit();
            return;
        }
        self.write(o, op, Some(args));
    }

    fn save_inner(&self, o: &mut dyn PromptOwner) {
        if !self.writable(o, "create_prompt") {
            return;
        }
        // This form authors a new record, independent of the list currently loading. Cancel that read so its
        // completion cannot invalidate accepted dialog input.
        let read = {
            let mut p = self.0.borrow_mut();
            if store::is_pending(&p.read) {
                p.loaded = false;
                p.generation += 1;
            }
            p.read.take()
        };
        drop(read);
        let text = o.prompt_draft();
        // The dialog can shorten an overlong authored draft; only reject a blank draft.
        if saved_prompt_insert(Some(&text), Some("")).is_empty() {
            return;
        }
        self.clear_edit();
        {
            let mut p = self.0.borrow_mut();
            p.title = Some(String::new());
            p.body = Some(text);
            p.editing = 0;
            p.everywhere = p.repo.is_none();
        }
        self.submit_dialog(o);
    }

    fn edit_inner(&self, o: &mut dyn PromptOwner, row: &Json) {
        if !self.writable(o, "update_prompt") || !self.row_current(o, row) {
            return;
        }
        let id = row.get("id").int_or(0);
        if id <= 0 {
            return;
        }
        // Clone before clearing the retained original, which may itself be this row.
        let original = row.clone();
        self.clear_edit();
        {
            let mut p = self.0.borrow_mut();
            p.title = original.get("title").dup_str();
            p.body = original.get("body").dup_str();
            p.original = Some(original);
            p.editing = id;
        }
        self.submit_dialog(o);
    }

    fn delete_inner(&self, o: &mut dyn PromptOwner, row: &Json) {
        if !self.writable(o, "delete_prompt") || !self.row_current(o, row) {
            return;
        }
        let id = row.get("id").int_or(0);
        if id <= 0 {
            return;
        }
        let copy = row.clone();
        let generation = self.0.borrow().generation;
        let question = format!("Delete the prompt {}?", copy.get("title").str().unwrap_or(""));
        let yes = app::confirm(&question, "This removes the saved prompt from its library.", Some("Delete"), true);
        if yes && self.dialog_current(o, generation) && self.row_current(o, &copy) {
            let mut args = Json::object();
            args.set_num("id", id as f64);
            self.write(o, "delete_prompt", Some(args));
        }
    }

    fn begin_modal(&self, o: &dyn PromptOwner) -> bool {
        if self.0.borrow().modal || !self.current(o) {
            return false;
        }
        self.0.borrow_mut().modal = true;
        true
    }
    fn end_modal(&self, o: &dyn PromptOwner) {
        self.0.borrow_mut().modal = false;
        if !self.0.borrow().retired {
            self.changed(o);
        }
    }

    /// Save the draft as a prompt (C `prompt_picker_save`).
    pub fn save(&self, o: &mut dyn PromptOwner) {
        if self.begin_modal(o) {
            self.save_inner(o);
            self.end_modal(o);
        }
    }
    /// C `prompt_picker_edit`.
    pub fn edit(&self, o: &mut dyn PromptOwner, row: &Json) {
        if self.begin_modal(o) {
            self.edit_inner(o, row);
            self.end_modal(o);
        }
    }
    /// C `prompt_picker_delete`.
    pub fn delete(&self, o: &mut dyn PromptOwner, row: &Json) {
        if self.begin_modal(o) {
            self.delete_inner(o, row);
            self.end_modal(o);
        }
    }

    fn choose_row(&self, rows: &Json, pt: POINT) -> Option<Json> {
        // SAFETY: a menu made here and destroyed by `popup`.
        let menu = unsafe { CreatePopupMenu() }.ok()?;
        for (i, row) in rows.items().iter().enumerate() {
            menu_item(menu, i as i32 + 1, row.get("title").str().unwrap_or(""), row.get("id").int_or(0) > 0);
        }
        let selected = self.popup(menu, pt);
        (selected > 0).then(|| rows.at(selected as usize - 1).clone())
    }

    /// Dispatches a popup's choice against the snapshots taken when it opened (C `prompt_picker_choose`).
    pub fn choose(&self, o: &mut dyn PromptOwner, chosen: i32, rows: Option<&Json>, generation: u32, visibility: u32, pt: POINT) {
        let rows = rows.cloned().unwrap_or(Json::Null);
        // Save authors a new record; a completed list read does not invalidate it.
        if chosen == PICK_SAVE && self.current(o) && self.0.borrow().visibility_generation == visibility {
            self.save_inner(o);
        } else if self.dialog_current(o, generation) {
            if chosen >= PICK_ROW {
                let row = rows.at((chosen - PICK_ROW) as usize).clone();
                self.insert_row(o, &row);
            } else if chosen == PICK_RETRY {
                self.read(o);
            } else if chosen == PICK_RESUME {
                self.submit_dialog(o);
            } else if (chosen == PICK_EDIT || chosen == PICK_DELETE)
                && let Some(row) = self.choose_row(&rows, pt)
                && self.dialog_current(o, generation)
            {
                if chosen == PICK_EDIT {
                    self.edit_inner(o, &row);
                } else {
                    self.delete_inner(o, &row);
                }
            }
        }
    }

    /// Marks the picker modal for a test's own popup.
    #[cfg(test)]
    pub(crate) fn set_modal(&self, modal: bool) {
        self.0.borrow_mut().modal = modal;
    }

    /// The 📚 menu at `pt` (screen coordinates) (C `prompt_picker_open`).
    pub fn open(&self, o: &mut dyn PromptOwner, pt: POINT) {
        self.open_menu(o, pt, true);
    }

    fn open_menu(&self, o: &mut dyn PromptOwner, pt: POINT, wait: bool) {
        if self.0.borrow().modal || !self.current(o) {
            return;
        }
        self.0.borrow_mut().reopen_at = None;
        let epoch = self.state().get("epoch").num_or(0.0);
        if self.0.borrow().epoch != epoch {
            self.0.borrow_mut().loaded = false;
        }
        if !self.0.borrow().loaded && !self.reading() {
            self.read(o);
        }
        // Give the read a short head start before showing the modal Loading menu.
        if wait && self.reading() {
            // SAFETY: this thread owns the timer, and the callback kills it on first dispatch.
            let timer = unsafe { SetTimer(None, 0, OPEN_WAIT_MS, Some(open_timeout)) };
            if timer != 0 {
                OPEN_TIMERS.with(|timers| timers.borrow_mut().insert(timer, self.clone()));
                self.0.borrow_mut().open_at = Some((pt, now(), timer));
                return;
            }
        }
        self.0.borrow_mut().open_at = None;
        let (generation, visibility, rows, notice, error, loaded, editing) = {
            let mut p = self.0.borrow_mut();
            p.modal = true;
            let rows = if p.loaded && p.error.is_none() { p.rows.clone() } else { None };
            (p.generation, p.visibility_generation, rows, p.notice.clone(), p.error.clone(), p.loaded, p.editing)
        };
        // SAFETY: a menu made here and destroyed by `popup`.
        let Ok(menu) = (unsafe { CreatePopupMenu() }) else {
            self.end_modal(o);
            return;
        };
        if let Some(notice) = &notice {
            menu_item(menu, 0, notice, false);
        }
        let state = self.state();
        if state.get("uncertain").bool_is(true) {
            menu_item(menu, 0, "Write outcome unknown. Inspect the refreshed library before reconnecting; do not repeat the write.", false);
        } else if state.get("pending").bool_is(true) {
            menu_item(menu, 0, "Saving prompt...", false);
        }
        let count = rows.as_ref().map_or(0, Json::count);
        let loading = self.reading();
        if loading {
            menu_item(menu, 0, "Loading saved prompts...", false);
        } else if let Some(error) = &error {
            menu_item(menu, 0, error, false);
            menu_item(menu, PICK_RETRY, "Retry", true);
        } else if !loaded {
            menu_item(menu, PICK_RETRY, "Read paused; Retry after the server cooldown", true);
        } else if count == 0 {
            menu_item(menu, 0, "No saved prompts yet", false);
        }
        if let Some(rows) = &rows {
            for (i, r) in rows.items().iter().enumerate() {
                let global = if r.get("repo").str_nonempty().is_some() { "" } else { "\u{1F310} " };
                menu_item(menu, PICK_ROW + i as i32, &format!("{global}{}", r.get("title").str().unwrap_or("")), true);
            }
        }
        // SAFETY: a menu made here.
        unsafe {
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        }
        let nonblank = !saved_prompt_insert(Some(&o.prompt_draft()), Some("")).is_empty();
        if store::supports("create_prompt") {
            menu_item(menu, PICK_SAVE, "Save the message as a prompt...", nonblank && self.writable(o, "create_prompt"));
        }
        if store::supports("update_prompt") {
            menu_item(menu, PICK_EDIT, "Edit a prompt...", count > 0 && self.writable(o, "update_prompt"));
        }
        if store::supports("delete_prompt") {
            menu_item(menu, PICK_DELETE, "Delete a prompt...", count > 0 && self.writable(o, "delete_prompt"));
        }
        if editing >= 0 {
            let op = if editing != 0 { "update_prompt" } else { "create_prompt" };
            menu_item(menu, PICK_RESUME, "Resume unsaved prompt...", self.writable(o, op));
        }
        self.0.borrow_mut().loading_menu = loading.then_some(pt);
        let chosen = self.popup(menu, pt);
        self.0.borrow_mut().loading_menu = None;
        self.choose(o, chosen, rows.as_ref(), generation, visibility, pt);
        self.end_modal(o);
        // The read closed the Loading menu. Once its rows are in, the menu opens again with them; while a busy screen
        // still holds the completion, `read_done` opens it.
        let again = {
            let mut p = self.0.borrow_mut();
            if chosen != 0 || p.retired {
                p.reopen_at = None;
            }
            if p.loaded { p.reopen_at.take() } else { None }
        };
        if let Some(pt) = again
            && self.foreground()
        {
            self.open_menu(o, pt, false);
        }
    }
}
