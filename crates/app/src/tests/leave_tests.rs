//! Port of tests/app_leave_tests.c: leave guards (`can_leave`) that ask, and a stack or pane torn down while one of
//! them asks; plus the pane's stack lifecycle the guards rely on (push, pop, set_root, take_root, contains_screen,
//! destroy deferred while a screen runs).
//!
//! The C suite drives the real settings forms and the Forge site editor through a modal driver. Those are not ported
//! yet, so the forms here are test screens with the same shape: an Edit child control, a dirty flag set by its
//! EN_CHANGE, and a guard that asks a scripted "dialog" (Cancel keeps the changes, Discard drops them), which may run
//! a hook while it is "open", as the modal driver's `_during` variant does.
//!
//! None of these lay the pane out (Doc is not ported in this worktree): relayout only invalidates. Tests that need a
//! layout are `#[ignore]`d until doc.rs is merged.

use crate::doc::Doc;
use crate::pane::Pane;
use crate::screens::{Cx, HeaderInfo, Screen, ScreenRef};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, EN_CHANGE, FindWindowExW, GetDlgCtrlID, HMENU, IsWindow, SW_SHOWNA, SetWindowTextW,
    ShowWindow, WINDOW_EX_STYLE, WS_CHILD, WS_POPUP, WS_VISIBLE,
};
use windows::core::w;

// MARK: - Fixture (tests/screen_fixture.h's screen_fixture_pane)

/// A hidden-ish WS_POPUP STATIC parent holding one pane, as `screen_fixture_pane` makes them.
struct Fixture {
    parent: HWND,
    pane: Option<Pane>,
}

impl Fixture {
    fn new() -> Fixture {
        // SAFETY: a top-level STATIC window owned by the test, destroyed in Drop.
        let parent = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                w!("Screen test controls"),
                WS_POPUP,
                0,
                0,
                900,
                2000,
                None,
                None,
                GetModuleHandleW(None).ok().map(Into::into),
                None,
            )
            .expect("parent window")
        };
        let pane = Pane::create(parent, false);
        assert!(!pane.hwnd().is_invalid());
        pane.set_bounds(&RECT { left: 0, top: 0, right: 900, bottom: 2000 });
        // SAFETY: showing the test's own window without activating it.
        unsafe {
            let _ = ShowWindow(parent, SW_SHOWNA);
        }
        pane.show(true);
        Fixture { parent, pane: Some(pane) }
    }
    fn pane(&self) -> Pane {
        self.pane.clone().expect("pane")
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if let Some(p) = self.pane.take() {
            p.destroy();
        }
        // SAFETY: the test's own window.
        unsafe {
            let _ = DestroyWindow(self.parent);
        }
    }
}

fn is_window(hwnd: HWND) -> bool {
    // SAFETY: a plain query.
    !hwnd.is_invalid() && unsafe { IsWindow(Some(hwnd)) }.as_bool()
}
fn find_edit(pane: &Pane) -> HWND {
    // SAFETY: a plain query.
    unsafe { FindWindowExW(Some(pane.hwnd()), None, w!("EDIT"), None).unwrap_or_default() }
}
fn edit_control(parent: HWND, id: i32) -> HWND {
    // SAFETY: a child Edit control of the pane, destroyed by its owner.
    unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("EDIT"),
            w!(""),
            WS_CHILD | WS_VISIBLE,
            0,
            0,
            200,
            24,
            Some(parent),
            Some(HMENU(id as isize as *mut _)),
            GetModuleHandleW(None).ok().map(Into::into),
            None,
        )
        .unwrap_or_default()
    }
}
fn destroy_window(hwnd: HWND) {
    if is_window(hwnd) {
        // SAFETY: a control the test screen made.
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }
}
fn set_text(hwnd: HWND, text: &str) {
    let w = briareus_core::strutil::utf8_to_wide(text);
    // SAFETY: w is NUL-terminated and lives for the call.
    unsafe {
        let _ = SetWindowTextW(hwnd, windows::core::PCWSTR(w.as_ptr()));
    }
}
fn dlg_id(hwnd: HWND) -> i32 {
    // SAFETY: a plain query.
    unsafe { GetDlgCtrlID(hwnd) }
}

// MARK: - The scripted leave dialog (tests/modal_driver.h)

/// The answer the next leave prompt gets, and what runs while it is "open".
struct Prompt {
    discard: bool,
    during: Option<Box<dyn FnOnce()>>,
}

thread_local! {
    static PROMPT: RefCell<Option<Prompt>> = const { RefCell::new(None) };
    static PROMPTS: Cell<usize> = const { Cell::new(0) };
}

/// The guard's confirmation: true to discard the changes.
fn leave_prompt() -> bool {
    PROMPTS.with(|n| n.set(n.get() + 1));
    let prompt = PROMPT.with(|p| p.borrow_mut().take()).expect("a scripted answer");
    if let Some(during) = prompt.during {
        during();
    }
    prompt.discard
}

/// The screen that navigates: its action asks the pane's guards, as `check_leave` does.
struct Navigation {
    pane: Pane,
    result: Rc<Cell<Option<bool>>>,
}
impl Screen for Navigation {
    fn layout(&mut self, _cx: &Cx, _doc: &mut Doc) {}
    fn action(&mut self, _cx: &Cx, _action: i32, _arg: isize, _pt: POINT) {
        self.result.set(Some(self.pane.can_leave()));
    }
}

/// `modal_driver_action(_during)`: the navigation's action runs while the leave prompt answers `discard`.
fn navigate(navigation: &ScreenRef, discard: bool, during: Option<Box<dyn FnOnce()>>) {
    PROMPT.with(|p| *p.borrow_mut() = Some(Prompt { discard, during }));
    navigation.with(|s, cx| s.action(cx, 0, 0, POINT::default())).expect("navigation not busy");
    // An unanswered prompt would leak into the next step.
    PROMPT.with(|p| *p.borrow_mut() = None);
}

// MARK: - Settings forms

/// A settings form: one Edit control, made when it is first shown; EN_CHANGE makes it dirty.
struct Form {
    edit: HWND,
    dirty: Rc<Cell<bool>>,
}
const ID_FORM_EDIT: i32 = 0x501;
impl Screen for Form {
    fn layout(&mut self, _cx: &Cx, _doc: &mut Doc) {}
    fn header(&mut self, _cx: &Cx, info: &mut HeaderInfo) {
        info.title = "Settings".into();
    }
    fn visible(&mut self, cx: &Cx, shown: bool) {
        if shown
            && self.edit.is_invalid()
            && let Some(hwnd) = cx.hwnd()
        {
            self.edit = edit_control(hwnd, ID_FORM_EDIT);
        }
    }
    fn command(&mut self, _cx: &Cx, id: i32, code: i32, _control: HWND) {
        if id == ID_FORM_EDIT && code == EN_CHANGE as i32 {
            self.dirty.set(true);
        }
    }
    fn can_leave(&mut self, _cx: &Cx) -> bool {
        if !self.dirty.get() {
            return true;
        }
        // Cancel keeps the draft and the form; Discard drops the draft.
        if !leave_prompt() {
            return false;
        }
        self.dirty.set(false);
        true
    }
    fn destroy(&mut self, _cx: &Cx) {
        destroy_window(self.edit);
        self.edit = HWND::default();
    }
}

fn edit_draft(form: &ScreenRef, edit: HWND, text: &str) {
    set_text(edit, text);
    form.with(|s, cx| s.command(cx, dlg_id(edit), EN_CHANGE as i32, edit)).expect("form not busy");
}

/// C `settings_leave_lifetime`: Cancel keeps the form and its controls; Discard lets it go; a stack emptied (or a pane
/// destroyed) while the prompt is open makes the guard fail, and the form's controls live until the prompt returns.
#[test]
fn settings_leave_confirmations_survive_stack_and_pane_teardown() {
    // The C suite runs four forms through the same steps; here two instances of the test form stand for them.
    for _kind in 0..2 {
        for (i, discard) in [false, true].into_iter().enumerate() {
            let mut f = Fixture::new();
            let pane = f.pane();
            let dirty = Rc::new(Cell::new(false));
            let form = ScreenRef::new(Some("settings"), Form { edit: HWND::default(), dirty: dirty.clone() });
            pane.push(form.clone());
            let edit = find_edit(&pane);
            assert!(!edit.is_invalid());
            edit_draft(&form, edit, "unsaved fixture draft");
            let result = Rc::new(Cell::new(None));
            let navigation = ScreenRef::new(None, Navigation { pane: pane.clone(), result: result.clone() });

            navigate(&navigation, false, None);
            assert_eq!(result.get(), Some(false));
            assert_eq!(pane.top(), Some(form.clone()));
            assert!(is_window(edit));
            // A second prompt proves Cancel retained the dirty state, while Discard clears it.
            navigate(&navigation, true, None);
            assert_eq!(result.get(), Some(true));
            assert!(pane.can_leave());

            edit_draft(&form, edit, "another unsaved fixture draft");
            let destroy_pane = i != 0;
            let retired = pane.clone();
            let retire_owner = Box::new(move || {
                // Connection rebuilding clears the stack; detached-window teardown also destroys the pane.
                if destroy_pane {
                    retired.destroy();
                } else {
                    retired.set_root(None);
                    assert!(retired.top().is_none());
                    // With a surviving pane, the owner and its controls live until confirmation returns.
                    assert!(is_window(edit));
                }
            });
            navigate(&navigation, discard, Some(retire_owner));
            assert_eq!(result.get(), Some(false));
            assert!(!is_window(edit));
            assert!(!form.is_live());
            assert!(!pane.contains_screen(&form));
            if destroy_pane {
                f.pane = None;
            }
        }
    }
}

// MARK: - The Forge site editor

/// The Forge site editor as its host screen holds it (C `ForgeSite`): Edit controls and their changed flags.
struct Site {
    edits: [HWND; 2],
    changed: [bool; 2],
}
const ED_SCRIPT: usize = 0;
const ED_ENV: usize = 1;
impl Site {
    fn new(parent: HWND) -> Site {
        Site { edits: [edit_control(parent, 0x601), edit_control(parent, 0x602)], changed: [false; 2] }
    }
    /// C `forge_site_can_leave`.
    fn can_leave(&mut self) -> bool {
        if !self.changed.iter().any(|&c| c) {
            return true;
        }
        if !leave_prompt() {
            return false;
        }
        self.changed = [false; 2];
        true
    }
    /// C `forge_site_free`.
    fn free(&mut self) {
        for e in self.edits {
            destroy_window(e);
        }
    }
}

/// A screen hosting the editor: its guard is the editor's; its destroy frees it.
struct SiteHost {
    site: Rc<RefCell<Option<Site>>>,
}
impl Screen for SiteHost {
    fn layout(&mut self, _cx: &Cx, _doc: &mut Doc) {}
    fn header(&mut self, _cx: &Cx, _info: &mut HeaderInfo) {}
    fn can_leave(&mut self, _cx: &Cx) -> bool {
        self.site.borrow_mut().as_mut().is_none_or(Site::can_leave)
    }
    fn destroy(&mut self, _cx: &Cx) {
        if let Some(mut site) = self.site.borrow_mut().take() {
            site.free();
        }
    }
}

/// C `forge_site_leave_lifetime`.
#[test]
fn forge_site_leave_confirmation_survives_host_teardown() {
    for (i, discard) in [false, true].into_iter().enumerate() {
        let mut f = Fixture::new();
        let pane = f.pane();
        let site: Rc<RefCell<Option<Site>>> = Rc::new(RefCell::new(None));
        let host = ScreenRef::new(None, SiteHost { site: site.clone() });
        pane.push(host.clone());
        *site.borrow_mut() = Some(Site::new(pane.hwnd()));
        let edit = site.borrow().as_ref().unwrap().edits[ED_SCRIPT];
        assert!(is_window(edit));
        site.borrow_mut().as_mut().unwrap().changed[ED_SCRIPT] = true;
        let result = Rc::new(Cell::new(None));
        let navigation = ScreenRef::new(None, Navigation { pane: pane.clone(), result: result.clone() });

        navigate(&navigation, false, None);
        assert_eq!(result.get(), Some(false));
        assert!(site.borrow().as_ref().unwrap().changed[ED_SCRIPT]);
        navigate(&navigation, true, None);
        assert_eq!(result.get(), Some(true));
        assert!(!site.borrow().as_ref().unwrap().changed[ED_SCRIPT]);

        site.borrow_mut().as_mut().unwrap().changed[ED_ENV] = true;
        let destroy_pane = i != 0;
        let retired = pane.clone();
        let retire_owner = Box::new(move || {
            if destroy_pane {
                retired.destroy();
            } else {
                retired.set_root(None);
                assert!(retired.top().is_none());
                assert!(is_window(edit));
            }
        });
        navigate(&navigation, discard, Some(retire_owner));
        assert_eq!(result.get(), Some(false));
        assert!(!is_window(edit));
        assert!(site.borrow().is_none());
        if destroy_pane {
            f.pane = None;
        }
    }
}

// MARK: - The stack

type Log = Rc<RefCell<Vec<String>>>;
type Hook = Box<dyn FnMut(&Cx, &Log)>;

/// A screen that records its callbacks; `on_action` and `on_leave` run inside them.
struct Recorder {
    name: &'static str,
    log: Log,
    leave: bool,
    on_action: Option<Hook>,
    on_leave: Option<Hook>,
}
impl Recorder {
    fn screen(name: &'static str, log: &Log) -> ScreenRef {
        Self::with(name, log, true, None, None)
    }
    fn with(name: &'static str, log: &Log, leave: bool, on_action: Option<Hook>, on_leave: Option<Hook>) -> ScreenRef {
        ScreenRef::new(Some(name), Recorder { name, log: log.clone(), leave, on_action, on_leave })
    }
    fn push(&self, what: String) {
        self.log.borrow_mut().push(what);
    }
}
impl Screen for Recorder {
    fn layout(&mut self, _cx: &Cx, _doc: &mut Doc) {
        self.push(format!("{}.layout", self.name));
    }
    fn header(&mut self, _cx: &Cx, info: &mut HeaderInfo) {
        info.title = self.name.to_string();
        self.push(format!("{}.header", self.name));
    }
    fn visible(&mut self, _cx: &Cx, shown: bool) {
        self.push(format!("{}.visible({shown})", self.name));
    }
    fn destroy(&mut self, cx: &Cx) {
        self.push(format!("{}.destroy(pane={})", self.name, cx.pane().is_some()));
    }
    fn can_leave(&mut self, cx: &Cx) -> bool {
        self.push(format!("{}.can_leave", self.name));
        if let Some(hook) = self.on_leave.as_mut() {
            hook(cx, &self.log);
        }
        self.leave
    }
    fn action(&mut self, cx: &Cx, _action: i32, _arg: isize, _pt: POINT) {
        self.push(format!("{}.action", self.name));
        if let Some(hook) = self.on_action.as_mut() {
            hook(cx, &self.log);
        }
        self.push(format!("{}.action.end", self.name));
    }
}

fn take(log: &Log) -> Vec<String> {
    std::mem::take(&mut *log.borrow_mut())
}

#[test]
fn push_pop_and_set_root_tell_screens_and_track_ownership() {
    let f = Fixture::new();
    let pane = f.pane();
    let log: Log = Rc::default();
    let a = Recorder::screen("a", &log);
    let b = Recorder::screen("b", &log);
    pane.push(a.clone());
    pane.push(b.clone());
    assert_eq!(pane.depth(), 2);
    assert_eq!(pane.top(), Some(b.clone()));
    assert_eq!(pane.root(), Some(a.clone()));
    assert_eq!(a.pane(), Some(pane.clone()));
    assert!(pane.contains_screen(&a) && pane.contains_screen(&b));
    assert_eq!(take(&log), ["a.visible(true)", "a.visible(false)", "b.visible(true)"]);

    pane.pop();
    assert_eq!(take(&log), ["b.can_leave", "b.visible(false)", "b.destroy(pane=true)", "a.visible(true)"]);
    assert!(!b.is_live());
    assert!(b.pane().is_none());
    assert!(!pane.contains_screen(&b));
    assert_eq!(pane.top(), Some(a.clone()));
    // The root is never popped.
    pane.pop();
    assert_eq!(pane.depth(), 1);
    assert!(take(&log).is_empty());

    let c = Recorder::screen("c", &log);
    pane.set_root(Some(c.clone()));
    assert_eq!(take(&log), ["a.visible(false)", "a.destroy(pane=true)", "c.visible(true)"]);
    assert_eq!(pane.depth(), 1);
    pane.set_root(None);
    assert_eq!(take(&log), ["c.visible(false)", "c.destroy(pane=true)"]);
    assert_eq!(pane.depth(), 0);
    assert!(pane.top().is_none() && pane.root().is_none());
}

#[test]
fn take_root_hands_the_screen_over_alive() {
    let f = Fixture::new();
    let pane = f.pane();
    let log: Log = Rc::default();
    let a = Recorder::screen("a", &log);
    let b = Recorder::screen("b", &log);
    pane.push(a.clone());
    pane.push(b.clone());
    // Only a pane holding just its root gives it up.
    assert!(pane.take_root().is_none());
    pane.pop();
    take(&log);
    let taken = pane.take_root().expect("the root");
    assert_eq!(taken, a);
    assert_eq!(take(&log), ["a.visible(false)"]);
    assert!(taken.is_live());
    assert!(taken.pane().is_none());
    assert_eq!(pane.depth(), 0);
    assert!(!pane.contains_screen(&taken));
    assert!(pane.take_root().is_none());

    // Another pane shows it.
    let g = Fixture::new();
    let other = g.pane();
    other.set_root(Some(taken.clone()));
    assert_eq!(taken.pane(), Some(other.clone()));
    assert!(other.contains_screen(&taken));
    assert_eq!(take(&log), ["a.visible(true)"]);
}

#[test]
fn can_leave_asks_from_the_top_down_and_a_refusal_keeps_the_stack() {
    let f = Fixture::new();
    let pane = f.pane();
    let log: Log = Rc::default();
    let a = Recorder::screen("a", &log);
    let b = Recorder::with("b", &log, false, None, None);
    pane.push(a.clone());
    pane.push(b.clone());
    take(&log);
    assert!(!pane.can_leave());
    assert_eq!(take(&log), ["b.can_leave"]);
    pane.pop();
    pane.pop_to_root();
    assert_eq!(pane.depth(), 2);
    assert!(b.is_live());
    assert_eq!(take(&log), ["b.can_leave", "b.can_leave"]);

    let c = Recorder::screen("c", &log);
    pane.push(c.clone());
    take(&log);
    // c lets go, b refuses: a is not asked.
    assert!(!pane.can_leave());
    assert_eq!(take(&log), ["c.can_leave", "b.can_leave"]);
}

#[test]
fn can_leave_fails_when_the_stack_changes_inside_a_guard() {
    let f = Fixture::new();
    let pane = f.pane();
    let log: Log = Rc::default();
    let a = Recorder::screen("a", &log);
    let weak = pane.downgrade();
    // b's guard lets go, but a screen pushed meanwhile changed the stack.
    let pushes: Hook = Box::new(move |_cx, log| {
        if let Some(p) = weak.upgrade() {
            p.push(Recorder::screen("d", log));
        }
    });
    let b = Recorder::with("b", &log, true, None, Some(pushes));
    pane.push(a.clone());
    pane.push(b.clone());
    take(&log);
    assert!(!pane.can_leave());
    assert_eq!(pane.depth(), 3);
    assert!(!take(&log).contains(&"a.can_leave".to_string()));

    // A guard that empties its own pane: the screen it runs in is destroyed once it returns, not inside it.
    let g = Fixture::new();
    let pane = g.pane();
    let weak = pane.downgrade();
    let empties: Hook = Box::new(move |_cx, log| {
        if let Some(p) = weak.upgrade() {
            p.set_root(None);
        }
        log.borrow_mut().push("e.guard.end".into());
    });
    let e = Recorder::with("e", &log, true, None, Some(empties));
    pane.push(e.clone());
    take(&log);
    assert!(!pane.can_leave());
    assert_eq!(take(&log), ["e.can_leave", "e.guard.end", "e.visible(false)", "e.destroy(pane=true)"]);
    assert!(!e.is_live());
}

#[test]
fn a_screen_popping_itself_is_destroyed_after_its_callback() {
    let f = Fixture::new();
    let pane = f.pane();
    let log: Log = Rc::default();
    let a = Recorder::screen("a", &log);
    let pops: Hook = Box::new(|cx, log| {
        let pane = cx.pane().expect("in a pane");
        pane.pop();
        // Still alive and still owning its pane inside its own callback.
        assert!(cx.screen().pane().is_some());
        log.borrow_mut().push(format!("b.depth={}", pane.depth()));
    });
    let b = Recorder::with("b", &log, true, Some(pops), None);
    pane.push(a.clone());
    pane.push(b.clone());
    take(&log);
    b.with(|s, cx| s.action(cx, 1000, 0, POINT::default())).expect("not busy");
    // The busy screen is not asked to leave: it is the one navigating. Its visible(false) and destroy wait for it.
    assert_eq!(
        take(&log),
        ["b.action", "a.visible(true)", "b.depth=1", "b.action.end", "b.visible(false)", "b.destroy(pane=true)"]
    );
    assert!(!b.is_live());
    assert!(b.pane().is_none());
    assert_eq!(pane.top(), Some(a));
}

#[test]
fn a_screen_destroying_its_pane_inside_a_callback_survives_until_it_returns() {
    let mut f = Fixture::new();
    let pane = f.pane();
    let log: Log = Rc::default();
    let destroys: Hook = Box::new(|cx, log| {
        let pane = cx.pane().expect("in a pane");
        pane.destroy();
        log.borrow_mut().push(format!("a.contained={}", pane.contains_screen(cx.screen())));
    });
    let a = Recorder::with("a", &log, true, Some(destroys), None);
    pane.push(a.clone());
    take(&log);
    let hwnd = pane.hwnd();
    a.with(|s, cx| s.action(cx, 1000, 0, POINT::default())).expect("not busy");
    assert_eq!(take(&log), ["a.action", "a.contained=false", "a.action.end", "a.visible(false)", "a.destroy(pane=true)"]);
    assert!(!is_window(hwnd));
    assert!(pane.hwnd().is_invalid());
    assert!(!pane.contains_screen(&a));
    // Destroying again does nothing.
    pane.destroy();
    f.pane = None;
}

#[test]
fn header_changed_from_a_busy_screen_waits_for_the_next_ask() {
    let f = Fixture::new();
    let pane = f.pane();
    let log: Log = Rc::default();
    let asks: Hook = Box::new(|cx, _log| cx.header_changed());
    let a = Recorder::with("a", &log, true, Some(asks), None);
    pane.push(a.clone());
    take(&log);
    a.with(|s, cx| s.action(cx, 1000, 0, POINT::default())).expect("not busy");
    // Its own header cannot be asked while it runs.
    assert_eq!(take(&log), ["a.action", "a.action.end"]);
    pane.header_changed();
    assert_eq!(take(&log), ["a.header"]);
}

#[test]
fn chrome_setters_keep_their_values() {
    let f = Fixture::new();
    let pane = f.pane();
    assert!(pane.selected_id().is_none());
    pane.set_selected_id(Some("conversation:1"));
    assert_eq!(pane.selected_id().as_deref(), Some("conversation:1"));
    pane.set_selected_id(None);
    assert!(pane.selected_id().is_none());
    let called = Rc::new(Cell::new(0));
    let c = called.clone();
    pane.set_root_back(true, Some(Rc::new(move || c.set(c.get() + 1))));
    pane.set_edges(true, false);
    assert_eq!(pane.content_width(), 900 - 2 * crate::theme::px(crate::tokens::LAYOUT_PANE_MARGIN));
    assert_eq!(called.get(), 0);
}

// MARK: - Needing a layout (Doc is a stub in this worktree)

#[test]
#[ignore = "needs doc.rs; un-ignore at merge"]
fn layout_now_lays_out_the_top_screen_once() {
    let f = Fixture::new();
    let pane = f.pane();
    let log: Log = Rc::default();
    pane.push(Recorder::screen("a", &log));
    take(&log);
    pane.layout_now();
    assert_eq!(take(&log), ["a.header", "a.layout"]);
    pane.layout_now();
    assert!(take(&log).is_empty());
    pane.relayout();
    pane.layout_now();
    assert_eq!(take(&log), ["a.header", "a.layout"]);
}

/// A tall page: the scroll offsets set before its layout are clamped to it after.
struct Tall;
impl Screen for Tall {
    fn layout(&mut self, _cx: &Cx, doc: &mut Doc) {
        doc.space(10_000);
    }
}

#[test]
#[ignore = "needs doc.rs; un-ignore at merge"]
fn scroll_offsets_set_before_a_layout_are_clamped_to_its_page() {
    let f = Fixture::new();
    let pane = f.pane();
    pane.push(ScreenRef::new(None, Tall));
    // Pending layout: the bottom sentinel waits for the page.
    pane.scroll_to_bottom();
    pane.layout_now();
    assert!(pane.at_bottom());
    assert!(pane.scroll_y() > 0 && pane.scroll_y() < 0x3fffffff);
    pane.relayout();
    pane.scroll_after_layout(500);
    assert_eq!(pane.scroll_y(), 500);
    pane.layout_now();
    assert_eq!(pane.scroll_y(), 500);
    pane.relayout();
    pane.scroll_after_layout(1_000_000);
    pane.layout_now();
    assert!(pane.at_bottom());
    pane.scroll_to_top();
    assert_eq!(pane.scroll_y(), 0);
}

#[test]
#[ignore = "needs doc.rs; un-ignore at merge"]
fn a_screen_laying_out_may_call_its_pane() {
    struct Calls;
    impl Screen for Calls {
        fn layout(&mut self, cx: &Cx, doc: &mut Doc) {
            let pane = cx.pane().expect("in a pane");
            // The doc being written is out of the pane: these do not deadlock or panic.
            pane.relayout();
            let _ = pane.content_rect();
            let _ = pane.with_doc(|d| d.count());
            doc.space(10);
        }
    }
    let f = Fixture::new();
    let pane = f.pane();
    pane.push(ScreenRef::new(None, Calls));
    pane.layout_now();
    assert_eq!(pane.with_doc(|d| d.height()), 10);
}
