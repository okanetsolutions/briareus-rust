//! Port of app/dialog_action_runtime.c: the modal dialog that picks an errand's runtime (provider, model, effort)
//! through an [`crate::action_runtime::ActionRuntime`].
//!
//! The runtime reads the catalog while the dialog runs; its `changed` callback finds the dialog's state through the
//! dialog window (shared with the callback) and fills the pickers.

use crate::action_runtime::ActionRuntime;
use crate::dialogs::ids::{IDC_EFFORT, IDC_MODEL, IDC_NOTE, IDC_START, IDCANCEL, IDD_ACTION_RUNTIME, IDOK};
use crate::dialogs::{attach_state, dialog_ctl_color, dialog_state, dialog_theme, item, modal_box, send, win};
use crate::pane::Pane;
use crate::screens::ScreenRef;
use crate::store;
use briareus_core::board::BoardAction;
use briareus_core::models::RuntimeChoice;
use briareus_core::strutil::utf8_to_wide;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    EndDialog, IsWindow, SetDlgItemTextW, WM_CLOSE, WM_COMMAND, WM_CTLCOLORBTN, WM_CTLCOLORDLG, WM_CTLCOLOREDIT,
    WM_CTLCOLORSTATIC, WM_DESTROY, WM_INITDIALOG,
};
use windows::core::PCWSTR;

/// The dialog's state (C `ActionDialog`).
struct ActionDialog {
    /// Shared with the runtime's `changed` callback, which reaches this state through it.
    window: Rc<Cell<HWND>>,
    source_window: HWND,
    pane: Option<Pane>,
    source: ScreenRef,
    runtime: Rc<RefCell<ActionRuntime>>,
    out: RefCell<Option<RuntimeChoice>>,
}

impl ActionDialog {
    fn hwnd(&self) -> HWND {
        self.window.get()
    }
    /// The screen that asked is still on top of its pane, in a live window.
    fn source_current(&self) -> bool {
        // SAFETY: IsWindow only checks the handle.
        if !unsafe { IsWindow(Some(self.source_window)) }.as_bool() {
            return false;
        }
        self.pane
            .as_ref()
            .is_some_and(|p| p.contains_screen(&self.source) && p.top().is_some_and(|top| top == self.source))
    }
}

fn end(window: HWND, result: i32) {
    // SAFETY: ends the dialog box this proc runs.
    let _ = unsafe { EndDialog(window, result as isize) };
}

fn enable(window: HWND, id: i32, enabled: bool) {
    // SAFETY: enabling a child control of the dialog.
    let _ = unsafe { EnableWindow(item(window, id), enabled) };
}

fn add(window: HWND, control: i32, text: &str) {
    let wide = utf8_to_wide(text);
    send(item(window, control), win::CB_ADDSTRING, 0, wide.as_ptr() as isize);
}

fn efforts(d: &ActionDialog, runtime: &ActionRuntime) {
    let window = d.hwnd();
    send(item(window, IDC_EFFORT), win::CB_RESETCONTENT, 0, 0);
    let offered = runtime.catalog.efforts(&runtime.choice);
    for (i, effort) in offered.iter().enumerate() {
        add(window, IDC_EFFORT, effort);
        if runtime.choice.effort.as_deref() == Some(effort.as_str()) {
            send(item(window, IDC_EFFORT), win::CB_SETCURSEL, i, 0);
        }
    }
    enable(window, IDC_EFFORT, !offered.is_empty());
}

/// The runtime's state changed: fill the pickers, or give up once the screen that asked is gone.
fn loaded(d: &ActionDialog) {
    let window = d.hwnd();
    if !d.source_current() {
        end(window, IDCANCEL);
        return;
    }
    let Ok(runtime) = d.runtime.try_borrow() else {
        // The runtime is still changing itself: look again once it is done.
        let window = d.window.clone();
        store::defer(move || runtime_changed(&window));
        return;
    };
    let fallback_note = "Start uses the project's action default and runs a paid review. CLI identity is unavailable here; the server validates the review runtime before paid work.";
    let mut note = runtime.error.as_deref().unwrap_or(
        "Starts a paid agent on the PR head. Published comments remain on the pull request after the review session is deleted.",
    );
    if runtime.server_default {
        note = fallback_note;
    }
    let wide = utf8_to_wide(note);
    // SAFETY: `wide` is NUL-terminated and outlives the call.
    let _ = unsafe { SetDlgItemTextW(window, IDC_NOTE, PCWSTR(wide.as_ptr())) };
    send(item(window, IDC_MODEL), win::CB_RESETCONTENT, 0, 0);
    if runtime.server_default {
        let label = format!("Project action default: {}", runtime.catalog.label(&runtime.choice));
        add(window, IDC_MODEL, &label);
        send(item(window, IDC_MODEL), win::CB_SETCURSEL, 0, 0);
        enable(window, IDC_MODEL, false);
        efforts(d, &runtime);
        enable(window, IDC_EFFORT, false);
        enable(window, IDC_START, true);
        return;
    }
    let mut row = 0usize;
    for provider in &runtime.catalog.providers {
        for model in &provider.models {
            add(window, IDC_MODEL, &format!("{} \u{B7} {}", provider.label, model.title()));
            if provider.id == runtime.choice.provider_id && runtime.choice.model.as_deref() == Some(model.id.as_str()) {
                send(item(window, IDC_MODEL), win::CB_SETCURSEL, row, 0);
            }
            row += 1;
        }
    }
    efforts(d, &runtime);
    enable(window, IDC_START, runtime.ready);
}

/// The runtime's `changed` callback: the dialog's state, while the dialog is up.
fn runtime_changed(window: &Rc<Cell<HWND>>) {
    let hwnd = window.get();
    if hwnd.is_invalid() {
        return;
    }
    // SAFETY: the window is this module's dialog, whose state is an `ActionDialog` while it runs.
    if let Some(d) = unsafe { dialog_state::<ActionDialog>(hwnd) } {
        loaded(d);
    }
}

fn select_model(d: &ActionDialog) {
    let selected = send(item(d.hwnd(), IDC_MODEL), win::CB_GETCURSEL, 0, 0);
    let picked = {
        let runtime = d.runtime.borrow();
        let mut rows = runtime.catalog.providers.iter().flat_map(|p| p.models.iter().map(move |m| (p.id, m.id.clone())));
        usize::try_from(selected).ok().and_then(|i| rows.nth(i))
    };
    if let Some((provider, model)) = picked {
        d.runtime.borrow_mut().select(provider, Some(&model), None);
        efforts(d, &d.runtime.borrow());
    }
}

fn select_effort(d: &ActionDialog) {
    let row = send(item(d.hwnd(), IDC_EFFORT), win::CB_GETCURSEL, 0, 0);
    let picked = {
        let runtime = d.runtime.borrow();
        let offered = runtime.catalog.efforts(&runtime.choice);
        usize::try_from(row).ok().and_then(|i| offered.get(i)).map(|e| (runtime.choice.provider_id, runtime.choice.model.clone(), e.clone()))
    };
    if let Some((provider, model, effort)) = picked {
        d.runtime.borrow_mut().select(provider, model.as_deref(), Some(&effort));
    }
}

unsafe extern "system" fn action_proc(window: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> isize {
    if msg == WM_INITDIALOG {
        attach_state(window, lp);
    }
    // SAFETY: this proc runs only the dialog `dialog_action_runtime` starts with an `ActionDialog`.
    let Some(d) = (unsafe { dialog_state::<ActionDialog>(window) }) else { return 0 };
    match msg {
        WM_INITDIALOG => {
            d.window.set(window);
            dialog_theme(window);
            enable(window, IDC_START, false);
            ActionRuntime::load(&d.runtime);
            1
        }
        WM_CTLCOLORDLG | WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT | WM_CTLCOLORBTN => dialog_ctl_color(window, msg, wp, lp).0,
        WM_COMMAND => {
            let code = ((wp.0 >> 16) & 0xFFFF) as u32;
            match (wp.0 & 0xFFFF) as i32 {
                IDC_MODEL => {
                    if code == win::CBN_SELCHANGE {
                        select_model(d);
                    }
                    1
                }
                IDC_EFFORT => {
                    if code == win::CBN_SELCHANGE {
                        select_effort(d);
                    }
                    1
                }
                IDC_START => {
                    if !d.source_current() || !d.runtime.borrow().current() {
                        end(window, IDCANCEL);
                        return 1;
                    }
                    let taken = d.runtime.borrow_mut().take();
                    if let Some(choice) = taken {
                        *d.out.borrow_mut() = Some(choice);
                        end(window, IDOK);
                    }
                    1
                }
                IDCANCEL => {
                    end(window, IDCANCEL);
                    1
                }
                _ => 0,
            }
        }
        WM_CLOSE => {
            end(window, IDCANCEL);
            1
        }
        WM_DESTROY => {
            // The read dies with the dialog; nothing reaches this state once it is gone.
            if let Ok(mut runtime) = d.runtime.try_borrow_mut() {
                runtime.read = None;
            }
            d.window.set(HWND::default());
            1
        }
        _ => 0,
    }
}

/// Picks the runtime an errand starts on: the choice on Start (a confirmed server default is
/// `RuntimeChoice::default()`), `None` when cancelled or when `source` stopped being the screen on show.
pub fn dialog_action_runtime(owner: HWND, source: &ScreenRef, repo: &str, action: &BoardAction) -> Option<RuntimeChoice> {
    let pane = source.pane();
    let source_window = pane.as_ref().map(Pane::hwnd).unwrap_or_default();
    let allow_default = action.advertised
        && action.id == "review"
        && matches!(action.binary.as_deref(), Some("codex" | "claude"));
    let window = Rc::new(Cell::new(HWND::default()));
    let changed: Rc<dyn Fn()> = {
        let window = window.clone();
        Rc::new(move || runtime_changed(&window))
    };
    let runtime = ActionRuntime::new(repo, action.binary.as_deref(), allow_default, Some(changed));
    let state = ActionDialog { window, source_window, pane, source: source.clone(), runtime, out: RefCell::new(None) };
    let (result, state) = modal_box(IDD_ACTION_RUNTIME, owner, Some(action_proc), Box::new(state));
    // Drops the runtime (cancelling its read) before the dialog's state goes.
    state.window.set(HWND::default());
    if let Ok(mut runtime) = state.runtime.try_borrow_mut() {
        runtime.read = None;
        runtime.changed = None;
    }
    if result != IDOK as isize {
        return None;
    }
    state.out.into_inner()
}
