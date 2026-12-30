//! Native presentations of a PR's content tabs. Each presentation uses the same PullScreen state.
use super::internal::*;
use crate::canvas::Canvas;
use crate::pane::{Pane, WeakPane};
use crate::screens::{Cx, ScreenRef};
use crate::theme::{FontId, px, theme, theme_apply_control};
use crate::{app, detached, store};
use briareus_core::strutil::utf8_to_wide;
use std::collections::HashMap;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{
    DRAWITEMSTRUCT, ODS_FOCUS, ODS_SELECTED, TOOLTIPS_CLASSW, TTF_IDISHWND, TTF_SUBCLASS, TTM_ADDTOOLW,
    TTM_UPDATETIPTEXTW, TTTOOLINFOW, TTS_ALWAYSTIP, TTS_NOPREFIX,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, SetFocus, VK_SHIFT, VK_TAB};
use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, PWSTR, w};

const BUTTON_BASE: i32 = 1170;
const BUTTON_DOCK: i32 = BUTTON_BASE + 9;
pub(super) const BUTTON_SLOT: i32 = 28;

pub(super) fn tab_name(tab: i32) -> &'static str {
    match tab {
        PR_TAB_SESSIONS => "Sessions",
        PR_TAB_BODY => "PR Body",
        PR_TAB_CONVERSATION => "Conversation",
        PR_TAB_FILES => "Files changed",
        PR_TAB_RUN => "Run",
        PR_TAB_CODE_REVIEWS => "Code reviews",
        _ => unreachable!("unknown PR tab"),
    }
}

pub(super) fn pull_id(s: &PullScreen) -> String {
    format!("pull:{}#{}", s.project.repo, s.number)
}

fn tab_id(s: &PullScreen, tab: i32) -> String {
    format!("{}:tab:{tab}", pull_id(s))
}

pub(super) fn window_for(s: &PullScreen, tab: i32) -> Option<Pane> {
    s.detached_tabs.get(&tab).and_then(crate::pane::WeakPane::upgrade).filter(detached::pane)
}

pub(super) fn detached_tab(id: &str, tab: i32) -> Option<Pane> {
    detached::find(&format!("{id}:tab:{tab}"))
}

pub(super) fn detached_pull(id: &str, source: Option<&Pane>) -> Option<ScreenRef> {
    [PR_TAB_BODY, PR_TAB_CONVERSATION, PR_TAB_SESSIONS, PR_TAB_FILES, PR_TAB_CODE_REVIEWS, PR_TAB_RUN]
        .into_iter().filter_map(|tab| detached_tab(id, tab).and_then(|pane| pane.root()))
        .find(|tab| source.is_none_or(|pane| full_view(tab).and_then(|full| full.pane()).as_ref() == Some(pane)))
}

pub(super) fn tab_visible(s: &PullScreen, tab: i32) -> bool {
    let main_tab = if s.view_tab.is_some() { s.saved_tab } else { s.tab };
    window_for(s, tab).map_or(main_tab == tab, |pane| pane.is_shown() && pane.depth() == 1)
}

pub(super) fn full_view(tab: &ScreenRef) -> Option<ScreenRef> {
    tab.presentations().into_iter().find(|view| view.view().is_none())
}

pub(super) fn reveal(pane: &Pane) {
    detached::raise(pane);
}

pub(super) fn toggle(cx: &Cx, tab: Option<i32>) {
    let source = cx.screen().downgrade();
    store::defer(move || {
        let Some(screen) = source.upgrade() else { return };
        let Some(pane) = screen.pane().filter(|pane| pane.top().as_ref() == Some(&screen)) else { return };
        let Some(tab) = tab else {
            detached::close(&pane);
            return;
        };
        let mut at = RECT::default();
        // SAFETY: a query of our own pane bounds.
        unsafe { let _ = GetWindowRect(pane.hwnd(), &mut at); }
        let Some(prepared) = screen.with_as::<PullScreen, _>(|s, cx| {
            if let Some(window) = detached_tab(&pull_id(s), tab) {
                return Err(window);
            }
            if s.tab == tab {
                if tab == PR_TAB_RUN {
                    s.address.capture_move_draft();
                }
                s.tab_scroll.insert(tab, pane.scroll_state());
                hide_content(s, cx);
            }
            let start_run = tab == PR_TAB_RUN && s.tab != tab;
            Ok((tab_id(s, tab), s.tab_scroll.get(&tab).cloned(), start_run))
        }) else { return };
        let (id, scroll, start_run) = match prepared {
            Ok(prepared) => prepared,
            Err(window) => {
                reveal(&window);
                return;
            }
        };
        let view = screen.share(&id, Some(tab));
        let origin = pane.downgrade();
        if let Some(window) = detached::open_tab(view.clone(), &at, Box::new(move |window| reattach(window, &origin))) {
            view.with_as::<PullScreen, _>(|s, cx| {
                s.detached_tabs.insert(tab, window.downgrade());
                if start_run {
                    super::pull_preview::run_open(s, cx);
                }
                super::pull::activate_tab(s, cx);
            });
            if let Some(scroll) = scroll {
                window.restore_scroll(scroll);
            }
        }
        pane.relayout();
    });
}

fn reattach(window: &Pane, origin: &WeakPane) -> Option<HWND> {
    let view = window.root()?;
    let tab = view.view()?;
    if view.is_busy() {
        return None;
    }
    let full = full_view(&view);
    if full.as_ref().is_some_and(|full| full.pane().is_none_or(|pane| !pane.contains_screen(full))) {
        return None;
    }
    let id = view.with_as::<PullScreen, _>(|s, cx| {
        if window.depth() == 1 {
            s.tab_scroll.insert(tab, window.scroll_state());
        }
        if tab == PR_TAB_RUN {
            s.address.capture_move_draft();
        }
        hide_content(s, cx);
        pull_id(s)
    })?;
    let main = if let Some(full) = full {
        full
    } else {
        let full = view.share(&id, None);
        if let Some(origin) = origin.upgrade().filter(detached::pane) {
            origin.push(full.clone());
        } else {
            app::dock_pull_detail(full.clone());
        }
        full
    };
    let host = main.pane().filter(|pane| pane.contains_screen(&main))?;
    // SAFETY: querying the destination pane's own top-level window.
    let root = unsafe { GetAncestor(host.hwnd(), GA_ROOT) };
    // Select after the detached pane has gone, so selecting this tab cannot raise its old window.
    let main = main.downgrade();
    store::defer(move || {
        if let Some(main) = main.upgrade() {
            let current = main.pane().is_some_and(|pane| pane.top().as_ref() == Some(&main));
            main.with_as::<PullScreen, _>(|s, cx| {
                if !current {
                    // The tab is back in its host. Leave the page above it, and its controls, alone.
                    s.tab = tab;
                    return;
                }
                if s.tab != tab {
                    save_scroll(s, cx);
                    hide_content(s, cx);
                }
                s.tab = tab;
                super::pull::activate_tab(s, cx);
                restore_scroll(s, cx);
            });
            if current && root == app::window() {
                app::reveal_detail();
            }
            if current && let Some(hwnd) = main.pane().filter(Pane::is_shown).map(|pane| pane.hwnd()) {
                // SAFETY: the tab has been restored to this pane.
                let _ = unsafe { SetFocus(Some(hwnd)) };
            }
        }
    });
    Some(root)
}

pub(super) fn save_scroll(s: &mut PullScreen, cx: &Cx) {
    if let Some(pane) = cx.pane()
        && (cx.screen().view().is_some() || window_for(s, s.tab).is_none())
    {
        s.tab_scroll.insert(s.tab, pane.scroll_state());
    }
}

pub(super) fn restore_scroll(s: &PullScreen, cx: &Cx) {
    if let Some(pane) = cx.pane() {
        let scroll = s.tab_scroll.get(&s.tab).cloned().unwrap_or_default();
        pane.restore_scroll(scroll);
    }
}

fn owned_by(control: HWND, parent: HWND) -> bool {
    // SAFETY: querying the parent of an existing control.
    unsafe { GetParent(control).ok() == Some(parent) }
}

pub(super) fn hide_content(s: &mut PullScreen, cx: &Cx) {
    hide_inactive_content(s, cx, None);
}

pub(super) fn hide_inactive_content(s: &mut PullScreen, cx: &Cx, tab: Option<i32>) {
    let Some(parent) = cx.hwnd() else { return };
    if tab != Some(PR_TAB_RUN) {
        s.retry.hide(parent);
        if s.web_parent == parent && let Some(web) = &s.web {
            web.show(false);
        }
    }
    for (control, owner) in [
        (s.address.edit(), PR_TAB_RUN),
        (s.reviews.reason, PR_TAB_CODE_REVIEWS),
        (s.reviews.approvals.note_box, PR_TAB_CODE_REVIEWS),
    ] {
        if tab != Some(owner) && let Some(control) = control.filter(|&control| owned_by(control, parent)) {
            // SAFETY: hiding a control owned by this presentation.
            let _ = unsafe { ShowWindow(control, SW_HIDE) };
        }
    }
}

pub(super) fn release_view(s: &mut PullScreen, cx: &Cx) {
    let Some(parent) = cx.hwnd() else { return };
    s.tab_buttons.remove(&(parent.0 as usize));
    if cx.screen().presentations().is_empty() {
        return;
    }
    // Keep native editor text, selection, and browser state alive when the old pane is destroyed.
    hide_content(s, cx);
    let parking = app::window();
    if s.web_parent == parent && let Some(web) = &s.web {
        web.set_parent(parking);
        s.web_parent = parking;
    }
    if s.reviews.reason.is_some_and(|reason| owned_by(reason, parent)) {
        super::pull_review_editor::release_reason(s);
    }
    for control in [s.address.edit(), s.reviews.approvals.note_box].into_iter().flatten() {
        if owned_by(control, parent) {
            // SAFETY: temporarily parenting our hidden control to the main application window.
            let _ = unsafe { SetParent(control, Some(parking)) };
        }
    }
}

#[derive(Default)]
pub(super) struct TabButtons {
    slots: Vec<(i32, RECT, bool)>,
    controls: HashMap<i32, HWND>,
    tooltip: HWND,
}

impl Drop for TabButtons {
    fn drop(&mut self) {
        if !self.tooltip.is_invalid() {
            // SAFETY: the tooltip belongs to this presentation.
            let _ = unsafe { DestroyWindow(self.tooltip) };
        }
        for &control in self.controls.values() {
            // SAFETY: controls created by this presentation.
            let _ = unsafe { DestroyWindow(control) };
        }
    }
}

impl TabButtons {
    pub(super) fn run_move_button(&self, detached: bool) -> Option<HWND> {
        self.controls.get(&if detached { -1 } else { PR_TAB_RUN }).copied()
    }

    pub(super) fn clear_layout(&mut self) {
        self.slots.clear();
    }

    pub(super) fn add(&mut self, tab: i32, rc: RECT, opened: bool) {
        self.slots.push((tab, rc, opened));
    }

    pub(super) fn hide(&self) {
        for &control in self.controls.values() {
            // SAFETY: controls created by this presentation.
            let _ = unsafe { ShowWindow(control, SW_HIDE) };
        }
    }

    pub(super) fn place(&mut self, pane: &Pane, content: &RECT, scroll_y: i32) {
        if self.tooltip.is_invalid() {
            // SAFETY: a tooltip owned by our pane, with no custom data.
            self.tooltip = unsafe {
                CreateWindowExW(
                    WS_EX_TOPMOST, TOOLTIPS_CLASSW, None, WS_POPUP | WINDOW_STYLE(TTS_ALWAYSTIP | TTS_NOPREFIX),
                    0, 0, 0, 0, Some(pane.hwnd()), None, GetModuleHandleW(None).ok().map(Into::into), None,
                ).unwrap_or_default()
            };
        }
        for (&tab, &control) in &self.controls {
            if !self.slots.iter().any(|&(key, _, _)| key == tab) {
                // SAFETY: this presentation owns the control.
                let _ = unsafe { ShowWindow(control, SW_HIDE) };
            }
        }
        for &(tab, rc, opened) in &self.slots {
            let id = if tab < 0 { BUTTON_DOCK } else { BUTTON_BASE + tab };
            let name = if tab < 0 {
                "Dock tab in main window".to_string()
            } else if opened {
                format!("Show {} window", tab_name(tab))
            } else {
                format!("Open {} in a window", tab_name(tab))
            };
            let mut wide = utf8_to_wide(&name);
            // SAFETY: the parent is our pane and the label has a trailing NUL.
            let control = unsafe {
                if let Some(&control) = self.controls.get(&tab) {
                    let mut old = [0u16; 96];
                    let len = GetWindowTextW(control, &mut old).max(0) as usize;
                    if old[..len] != wide[..wide.len() - 1] {
                        let _ = SetWindowTextW(control, PCWSTR(wide.as_ptr()));
                        tooltip_text(self.tooltip, pane.hwnd(), control, TTM_UPDATETIPTEXTW, &mut wide);
                    }
                    control
                } else {
                    let instance = GetModuleHandleW(None).ok().map(Into::into);
                    let Ok(control) = CreateWindowExW(
                        WINDOW_EX_STYLE(0), w!("BUTTON"), PCWSTR(wide.as_ptr()),
                        WS_CHILD | WS_TABSTOP | WINDOW_STYLE(BS_OWNERDRAW as u32), 0, 0, 0, 0,
                        Some(pane.hwnd()), Some(HMENU(id as isize as _)), instance, None,
                    ) else { continue };
                    let _ = SetWindowSubclass(control, Some(button_proc), 1, 0);
                    theme_apply_control(control);
                    tooltip_text(self.tooltip, pane.hwnd(), control, TTM_ADDTOOLW, &mut wide);
                    self.controls.insert(tab, control);
                    control
                }
            };
            pane.place_doc_control(control, &rc, content, scroll_y);
        }
    }

    pub(super) fn command(&self, id: i32, code: i32, control: HWND) -> bool {
        let tab = if id == BUTTON_DOCK { -1 } else { id - BUTTON_BASE };
        code == BN_CLICKED as i32 && self.controls.get(&tab) == Some(&control)
    }

    pub(super) fn focus(&self, reverse: bool) -> bool {
        self.focus_next(HWND::default(), reverse)
    }

    fn focus_next(&self, from: HWND, reverse: bool) -> bool {
        let mut buttons: Vec<_> = self.slots.iter().filter_map(|&(tab, _, _)| self.controls.get(&tab).copied())
            // SAFETY: these controls belong to this presentation.
            .filter(|&button| unsafe { IsWindowVisible(button) }.as_bool()).collect();
        if reverse {
            buttons.reverse();
        }
        let index = buttons.iter().position(|&button| button == from).map_or(0, |i| i + 1);
        buttons.get(index).is_some_and(|&button| {
            // SAFETY: focus moves to a visible child of our pane.
            let _ = unsafe { SetFocus(Some(button)) };
            true
        })
    }

    pub(super) fn draw(&self, item: &DRAWITEMSTRUCT) -> bool {
        let Some((&tab, _)) = self.controls.iter().find(|&(_, &control)| control == item.hwndItem) else { return false };
        let Some(mut cv) = Canvas::begin_dc(item.hDC, &item.rcItem) else { return true };
        let t = theme();
        let mut rc = RECT { left: 0, top: 0, right: item.rcItem.right - item.rcItem.left, bottom: item.rcItem.bottom - item.rcItem.top };
        let focused = item.itemState.0 & ODS_FOCUS.0 != 0;
        let pressed = item.itemState.0 & ODS_SELECTED.0 != 0;
        let fill = if pressed { t.accent_dim } else { t.raise };
        cv.fill_rect(&rc, t.canvas);
        cv.fill_round_rect(&rc, px(4), fill, if focused { t.accent } else { t.line });
        let opened = self.slots.iter().any(|&(key, _, opened)| key == tab && opened);
        if tab < 0 {
            cv.draw_text("Dock tab", &mut rc, FontId::Footnote, t.ink, crate::theme::DT_CENTER | crate::theme::DT_SINGLELINE | crate::theme::DT_VCENTER);
        } else {
            cv.draw_glyph(if opened { '\u{E737}' } else { '\u{E8A7}' }, &rc, FontId::IconSmall, t.ink);
        }
        cv.end_dc();
        true
    }
}

pub(super) fn command(s: &mut PullScreen, cx: &Cx, id: i32, code: i32, control: HWND) -> bool {
    if cx.hwnd().and_then(|hwnd| s.tab_buttons.get(&(hwnd.0 as usize))).is_some_and(|buttons| buttons.command(id, code, control)) {
        if s.tab == PR_TAB_RUN
            && (id == BUTTON_DOCK || (id == BUTTON_BASE + PR_TAB_RUN && detached_tab(&pull_id(s), PR_TAB_RUN).is_none()))
        {
            s.address.capture_move_draft();
        }
        if let Some(hwnd) = cx.hwnd() {
            // SAFETY: returning focus to the button's owning pane before its window loses activation.
            let _ = unsafe { SetFocus(Some(hwnd)) };
        }
        toggle(cx, (id != BUTTON_DOCK).then_some(id - BUTTON_BASE));
        return true;
    }
    false
}

fn tooltip_text(tooltip: HWND, parent: HWND, control: HWND, message: u32, wide: &mut [u16]) {
    if tooltip.is_invalid() {
        return;
    }
    let info = TTTOOLINFOW {
        cbSize: (size_of::<TTTOOLINFOW>() - size_of::<usize>()) as u32,
        uFlags: TTF_IDISHWND | TTF_SUBCLASS,
        hwnd: parent,
        uId: control.0 as usize,
        lpszText: PWSTR(wide.as_mut_ptr()),
        ..Default::default()
    };
    // SAFETY: the tooltip copies the supplied text during the message.
    unsafe { SendMessageW(tooltip, message, None, Some(LPARAM(&info as *const _ as isize))); }
}

unsafe extern "system" fn button_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM, _id: usize, _data: usize) -> LRESULT {
    // SAFETY: these messages come from Win32 for a subclass of our own button.
    unsafe {
        if matches!(msg, WM_SETFOCUS | WM_KILLFOCUS) {
            if msg == WM_KILLFOCUS
                && let Some(screen) = GetParent(hwnd).ok().and_then(Pane::from_hwnd).and_then(|pane| pane.top())
            {
                screen.with_as::<PullScreen, _>(|s, _| s.address.cancel_move_candidate(hwnd));
            }
            let result = DefSubclassProc(hwnd, msg, wp, lp);
            let _ = windows::Win32::Graphics::Gdi::InvalidateRect(Some(hwnd), None, false);
            return result;
        }
        if msg == WM_KEYDOWN && wp.0 == VK_TAB.0 as usize
            && let Ok(parent) = GetParent(hwnd)
        {
            let reverse = GetKeyState(VK_SHIFT.0 as i32) < 0;
            let handled = Pane::from_hwnd(parent).and_then(|pane| pane.top()).and_then(|screen| {
                screen.with_as::<PullScreen, _>(|s, _| s.tab_buttons.get(&(parent.0 as usize)).is_some_and(|buttons| buttons.focus_next(hwnd, reverse)))
            }).unwrap_or(false);
            if !handled {
                let _ = SetFocus(Some(parent));
            }
            return LRESULT(0);
        }
        if msg == WM_CHAR && matches!(wp.0, 0x09 | 0x0D) {
            return LRESULT(0);
        }
        if msg == WM_KEYDOWN && wp.0 == 0x0D && let Ok(parent) = GetParent(hwnd) {
            let id = GetDlgCtrlID(hwnd);
            SendMessageW(parent, WM_COMMAND, Some(WPARAM(id as usize)), Some(LPARAM(hwnd.0 as isize)));
            return LRESULT(0);
        }
        if msg == WM_KEYDOWN && wp.0 != 0x20 && let Ok(parent) = GetParent(hwnd) {
            SendMessageW(parent, msg, Some(wp), Some(lp));
            return LRESULT(0);
        }
        DefSubclassProc(hwnd, msg, wp, lp)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screens::pulls::pull_detail_new;
    use crate::testing::ScreenFixture;
    use briareus_core::models::Project;
    use briareus_core::json::Json;

    struct MainWindow;

    impl Drop for MainWindow {
        fn drop(&mut self) {
            app::close_test_window();
        }
    }

    fn button_key(pane: &Pane, id: i32) {
        pane.layout_now();
        // SAFETY: sending Enter to a native button created by the pane.
        unsafe {
            let button = GetDlgItem(Some(pane.hwnd()), id).expect("the native tab button");
            SendMessageW(button, WM_KEYDOWN, Some(WPARAM(0x0D)), None);
        }
        store::dispatch();
    }

    fn review_reason(pane: &Pane, prepare: bool) -> HWND {
        use briareus_core::code_reviews::CodeReviewFindingEdit;
        let screen = pane.top().unwrap();
        screen.with_as::<PullScreen, _>(|s, cx| {
            s.shown = true;
            s.reviews.open = true;
            if prepare {
                let row = Json::parse_str(r#"{"id":12}"#).unwrap();
                s.reviews.editing = Some(CodeReviewFindingEdit::new(&row, &row));
            }
            s.reviews.reason_laid = true;
            s.reviews.reason_rc = RECT { left: 20, top: 400, right: 200, bottom: 460 };
            super::super::pull_review_editor::review_editor_place_in(s, cx, Some(&pane.content_rect()), 0);
            s.reviews.reason.unwrap()
        }).unwrap()
    }

    fn enter_reason(hwnd: HWND, reason: &str) {
        let wide = utf8_to_wide(reason);
        // SAFETY: the edit is owned by the test PR, and the text is NUL-terminated.
        unsafe {
            use windows::Win32::UI::Controls::{EM_REPLACESEL, EM_SETSEL};
            SendMessageW(hwnd, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
            SendMessageW(hwnd, EM_REPLACESEL, Some(WPARAM(1)), Some(LPARAM(wide.as_ptr() as isize)));
        }
    }

    #[test]
    fn two_native_tab_windows_follow_their_pull_and_reattach() {
        let _fixture = ScreenFixture::new(vec![]);
        let main = app::open_test_window(1200, 900);
        let _main_window = MainWindow;
        // SAFETY: showing this test's window on the test desktop.
        unsafe { let _ = ShowWindow(main, SW_SHOWNOACTIVATE); }

        let project = Project { repo: "example/repo".into(), ..Default::default() };
        let first = pull_detail_new(&project, 12, None, None);
        app::show_detail(first.clone());
        let detail = app::detail_pane().expect("main detail pane");
        let lookup = first.callback_screen();
        let mut done = None;
        first.with_as::<PullScreen, _>(|s, cx| {
            s.pr = Json::parse_str(r#"{"title":"First PR","state":"open","body":"Body for PR 12"}"#).unwrap();
            s.body = Some("Body for PR 12".into());
            s.pr.set("body", "Body paragraph.\n\n".repeat(100));
            done = Some(cx.deliver(|s: &mut PullScreen, _, text| s.body_author = Some(text)));
        });

        button_key(&detail, BUTTON_BASE + PR_TAB_BODY);
        button_key(&detail, BUTTON_BASE + PR_TAB_CODE_REVIEWS);
        let body_id = "pull:example/repo#12:tab:0";
        let reviews_id = "pull:example/repo#12:tab:8";
        let body = detached::find(body_id).expect("detached body");
        let reviews = detached::find(reviews_id).expect("detached reviews");
        // SAFETY: querying the top-level windows for both panes.
        let (body_hwnd, reviews_hwnd) = unsafe { (GetAncestor(body.hwnd(), GA_ROOT), GetAncestor(reviews.hwnd(), GA_ROOT)) };
        assert_ne!(body_hwnd, reviews_hwnd);
        assert_ne!(body_hwnd, main);
        assert_ne!(reviews_hwnd, main);
        assert!(!body_hwnd.is_invalid() && !reviews_hwnd.is_invalid());
        body.layout_now();
        // SAFETY: sending Page Down to the test pane's dock button exercises pane key forwarding.
        unsafe {
            let dock = GetDlgItem(Some(body.hwnd()), BUTTON_DOCK).unwrap();
            let page_down = windows::Win32::UI::Input::KeyboardAndMouse::VK_NEXT.0 as usize;
            SendMessageW(dock, WM_KEYDOWN, Some(WPARAM(page_down)), None);
        }
        let scroll = body.scroll_y();
        assert!(scroll > 0);
        button_key(&detail, BUTTON_BASE + PR_TAB_BODY);
        body.layout_now();
        assert_eq!(body.scroll_y(), scroll);
        assert!(detached::find(body_id).as_ref() == Some(&body));

        // A link in a different detached page keeps its full PR view independent.
        let foreign_root = crate::screens::placeholder_screen_new();
        let foreign = detached::open(foreign_root.clone(), None, false).unwrap();
        let independent = pull_detail_new(&project, 12, None, None);
        app::push_from(&foreign_root, independent.clone());
        assert_eq!(foreign.top().as_ref(), Some(&independent));
        crate::testing::action(&independent, ACT_PR_TAB, PR_TAB_CODE_REVIEWS as isize);
        assert_eq!(first.with_as::<PullScreen, _>(|s, _| s.tab), Some(PR_TAB_BODY));

        // A Security or Status link goes to the existing detached reviews table.
        reviews.root().unwrap().with_as::<PullScreen, _>(|s, _| s.reviews.open = true);
        app::push_from(&foreign_root, super::super::pull::pull_code_reviews_new(&project, 12));
        store::dispatch();
        assert_eq!(foreign.top().as_ref(), Some(&independent));
        assert_eq!(reviews.root().unwrap().with_as::<PullScreen, _>(|s, _| s.reviews.open), Some(false));

        let other = pull_detail_new(&project, 34, None, None);
        app::show_detail(other.clone());
        assert!(!first.is_live());
        done.expect("pending completion")("completion retained".into());
        let reopened = super::super::pull::prepare_navigation(pull_detail_new(&project, 12, None, None), None).unwrap();
        assert_eq!(reopened.presentations().len(), 3);
        reopened.destroy();
        for (pane, tab) in [(&body, PR_TAB_BODY), (&reviews, PR_TAB_CODE_REVIEWS)] {
            pane.root().unwrap().with_as::<PullScreen, _>(|s, _| {
                assert_eq!((s.number, s.tab), (12, tab));
                assert_eq!(s.body.as_deref(), Some("Body for PR 12"));
                assert_eq!(s.body_author.as_deref(), Some("completion retained"));
            }).unwrap();
        }
        assert_eq!(detail.top().as_ref(), Some(&other));
        let old_edit = review_reason(&reviews, true);
        enter_reason(old_edit, "Before docking");

        // SAFETY: using the native close message on our test's detached window.
        unsafe { SendMessageW(reviews_hwnd, WM_CLOSE, None, None); }
        store::dispatch();
        assert!(detached::find(reviews_id).is_none());
        assert!(other.is_live());
        let returned = detail.top().expect("the reattached pull");
        assert_eq!(returned.id(), Some("pull:example/repo#12"));
        assert_eq!(returned.with_as::<PullScreen, _>(|s, _| s.tab), Some(PR_TAB_CODE_REVIEWS));
        // SAFETY: the old EDIT died with its original pane before a new one is created.
        assert!(!unsafe { IsWindow(Some(old_edit)) }.as_bool());
        let new_edit = review_reason(&detail, false);
        assert_eq!(crate::review_approvals_card::edit_plain_text(new_edit), "Before docking");
        enter_reason(new_edit, "After docking");
        assert_eq!(returned.with_as::<PullScreen, _>(|s, _| s.reviews.editing.as_ref().unwrap().reason.clone()).as_deref(), Some("After docking"));

        button_key(&body, BUTTON_DOCK);
        // The button posts the same WM_CLOSE as the title-bar button.
        let mut message = MSG::default();
        // SAFETY: dispatching the close message addressed to this test's own window.
        unsafe {
            assert!(PeekMessageW(&mut message, Some(body_hwnd), WM_CLOSE, WM_CLOSE, PM_REMOVE).as_bool());
            DispatchMessageW(&message);
        }
        store::dispatch();
        assert!(detached::find(body_id).is_none());
        assert_eq!(detail.top().as_ref(), Some(&returned));
        assert_eq!(returned.with_as::<PullScreen, _>(|s, _| s.tab), Some(PR_TAB_BODY));
        assert!(lookup().is_some());
    }
    #[test]
    fn docking_reveals_narrow_detail_and_replaces_a_placeholder() {
        let _fixture = ScreenFixture::new(vec![]);
        let main = app::open_test_window(840, 900);
        let _main_window = MainWindow;
        // SAFETY: showing this test's own window.
        unsafe { let _ = ShowWindow(main, SW_SHOWNOACTIVATE); }
        let project = Project { repo: "example/narrow".into(), ..Default::default() };
        let detail = app::detail_pane().unwrap();
        app::show_detail(pull_detail_new(&project, 12, None, None));
        for clear in [false, true] {
            button_key(&detail, BUTTON_BASE + PR_TAB_BODY);
            let body = detached::find("pull:example/narrow#12:tab:0").unwrap();
            if clear {
                app::clear_detail();
                assert!(detail.root().unwrap().has_id("placeholder"));
            } else {
                // SAFETY: Backspace in the narrow detail returns to the sidebar, retaining the root.
                unsafe {
                    SendMessageW(detail.hwnd(), WM_KEYDOWN, Some(WPARAM(0x08)), None);
                    SendMessageW(main, WM_SIZE, None, None);
                }
                assert!(!detail.is_shown());
            }
            // SAFETY: sending the native close message to the detached tab.
            unsafe { SendMessageW(GetAncestor(body.hwnd(), GA_ROOT), WM_CLOSE, None, None); }
            store::dispatch();
            assert!(detail.is_shown());
            assert_eq!(detail.depth(), 1);
            assert!(detail.top().unwrap().has_id("pull:example/narrow#12"));
        }
    }

    #[test]
    fn docking_busy_run_arms_its_log_timer_and_deleted_run_has_a_start_action() {
        use briareus_core::models::Route;
        let _fixture = ScreenFixture::new(vec![Route {
            method: "POST".into(), path: "/pulls/{prNumber}/serve".into(), access: "manage".into(),
        }]);
        assert!(store::supports("serve_pull"), "the Run fixture must grant the real route");
        let main = app::open_test_window(1200, 900);
        let _main_window = MainWindow;
        // SAFETY: showing this test's own window.
        unsafe { let _ = ShowWindow(main, SW_SHOWNOACTIVATE); }
        let project = Project { repo: "example/run".into(), ..Default::default() };
        let screen = pull_detail_new(&project, 12, None, None);
        screen.with_as::<PullScreen, _>(|s, _| {
            s.tab = PR_TAB_RUN;
            s.run_busy = true;
        });
        app::show_detail(screen.clone());
        let detail = app::detail_pane().unwrap();
        button_key(&detail, BUTTON_BASE + PR_TAB_RUN);
        let run = detached::find("pull:example/run#12:tab:7").unwrap();
        // SAFETY: simulate the obsolete docked timer being stopped while the tab is away.
        unsafe {
            let _ = KillTimer(Some(detail.hwnd()), TIMER_RUN_LOG);
            SendMessageW(GetAncestor(run.hwnd(), GA_ROOT), WM_CLOSE, None, None);
        }
        store::dispatch();
        // SAFETY: this timer must now be armed again on the destination pane.
        assert!(unsafe { KillTimer(Some(detail.hwnd()), TIMER_RUN_LOG) }.is_ok());
        button_key(&detail, BUTTON_BASE + PR_TAB_RUN);
        let run = detached::find("pull:example/run#12:tab:7").unwrap().root().unwrap();
        run.with_as::<PullScreen, _>(super::super::pull_preview::run_forget).unwrap();
        let doc = crate::testing::draw(&run);
        assert!(doc.items.iter().any(|item| item.action == ACT_RUN_RETRY));
        assert!(crate::testing::find(&doc, "No workspace is serving this pull request.").is_some());
    }

    #[test]
    fn session_window_keeps_its_conversation_and_docks_into_its_origin() {
        let _fixture = ScreenFixture::new(vec![]);
        let main = app::open_test_window(1200, 900);
        let _main_window = MainWindow;
        // SAFETY: showing this test's own window.
        unsafe { let _ = ShowWindow(main, SW_SHOWNOACTIVATE); }
        let project = Project { repo: "example/origin".into(), ..Default::default() };
        let detail = app::detail_pane().unwrap();
        let main_pull = pull_detail_new(&project, 34, None, None);
        app::show_detail(main_pull.clone());

        let origin_root = crate::screens::placeholder_screen_new();
        let origin = detached::open(origin_root.clone(), None, false).unwrap();
        let full = pull_detail_new(&project, 12, None, None);
        let sessions = Json::parse_str(r#"{"sessions":[{"id":"example-session","status":"completed","title":"Draft fixture"}]}"#).unwrap();
        full.with_as::<PullScreen, _>(|s, _| s.runs = briareus_core::models::sessions_parse(&sessions).unwrap());
        app::push_from(&origin_root, full.clone());
        button_key(&origin, BUTTON_BASE + PR_TAB_SESSIONS);
        let window = detached::find("pull:example/origin#12:tab:2").unwrap();
        let tab = window.root().unwrap();
        crate::testing::action(&tab, ACT_OPEN_RUN, 0);
        let conversation = window.top().unwrap();
        assert!(conversation.has_id("conversation:example-session"));
        button_key(&origin, BUTTON_BASE + PR_TAB_SESSIONS);
        assert_eq!(window.top().as_ref(), Some(&conversation));
        assert!(conversation.is_live());

        app::show_detail(pull_detail_new(&project, 12, None, None));
        store::dispatch();
        assert_eq!(detail.top().as_ref(), Some(&main_pull));
        window.pop();
        // SAFETY: closing this test's Sessions window through its native handler.
        unsafe { SendMessageW(GetAncestor(window.hwnd(), GA_ROOT), WM_CLOSE, None, None); }
        store::dispatch();
        assert_eq!(detail.top().as_ref(), Some(&main_pull));
        assert_eq!(origin.top().as_ref(), Some(&full));
        assert_eq!(full.presentations(), vec![full.clone()]);
        assert_eq!(full.with_as::<PullScreen, _>(|s, _| s.tab), Some(PR_TAB_SESSIONS));
    }

    #[test]
    fn reopening_a_board_card_reuses_its_detached_pull_and_docking_reveals_detail() {
        let _fixture = ScreenFixture::new(vec![]);
        let main = app::open_test_window(1440, 900);
        let _main_window = MainWindow;
        // SAFETY: showing this test's own window.
        unsafe { let _ = ShowWindow(main, SW_SHOWNOACTIVATE); }
        let project = Project { repo: "example/board".into(), ..Default::default() };
        app::show_detail(crate::screens::pulls::new(&project));
        let detail = app::detail_pane().unwrap();
        let first = pull_detail_new(&project, 12, None, None);
        assert!(app::set_overlay(Some(first.clone())));
        let panel = first.pane().unwrap();
        first.with_as::<PullScreen, _>(|s, _| s.body = Some("Kept board state".into()));
        button_key(&panel, BUTTON_BASE + PR_TAB_BODY);
        let body = detached::find("pull:example/board#12:tab:0").unwrap();
        assert!(app::set_overlay(None));
        assert!(app::set_overlay(Some(pull_detail_new(&project, 12, None, None))));
        let reopened = panel.top().unwrap();
        assert!(reopened.presentations().contains(&body.root().unwrap()));
        assert_eq!(reopened.with_as::<PullScreen, _>(|s, _| s.body.clone()).flatten().as_deref(), Some("Kept board state"));

        assert!(app::set_overlay(None));
        app::set_browser(Some(crate::screens::placeholder_screen_new()));
        app::set_browser_expanded(true);
        assert!(!detail.is_shown());
        // SAFETY: closing this test's Body window through its native handler.
        unsafe { SendMessageW(GetAncestor(body.hwnd(), GA_ROOT), WM_CLOSE, None, None); }
        store::dispatch();
        assert!(!app::browser_expanded());
        assert!(detail.is_shown());
        assert!(detail.top().unwrap().has_id("pull:example/board#12"));
    }

    #[test]
    fn links_reveal_a_covered_pull_and_docking_keeps_the_covering_page() {
        let _fixture = ScreenFixture::new(vec![]);
        let main = app::open_test_window(1200, 900);
        let _main_window = MainWindow;
        // SAFETY: showing this test's window.
        unsafe { let _ = ShowWindow(main, SW_SHOWNOACTIVATE); }
        let project = Project { repo: "example/covered".into(), ..Default::default() };
        let detail = app::detail_pane().unwrap();
        let pull = pull_detail_new(&project, 12, None, None);
        app::show_detail(pull.clone());
        button_key(&detail, BUTTON_BASE + PR_TAB_BODY);

        let cover = pull_detail_new(&project, 34, None, None);
        app::push_detail(cover.clone());
        app::push_from(&cover, pull_detail_new(&project, 12, None, None));
        store::dispatch();
        assert_eq!(detail.top().as_ref(), Some(&pull));
        assert_eq!(detail.depth(), 1);

        button_key(&detail, BUTTON_BASE + PR_TAB_CODE_REVIEWS);
        let cover = pull_detail_new(&project, 56, None, None);
        app::push_detail(cover.clone());
        let reviews = detached_tab("pull:example/covered#12", PR_TAB_CODE_REVIEWS).unwrap();
        // SAFETY: sending the close message to the test's own detached window.
        unsafe { SendMessageW(GetAncestor(reviews.hwnd(), GA_ROOT), WM_CLOSE, None, None); }
        store::dispatch();
        assert!(detached_tab("pull:example/covered#12", PR_TAB_CODE_REVIEWS).is_none());
        assert_eq!(detail.top().as_ref(), Some(&cover));
        assert_eq!(detail.depth(), 2);
        assert_eq!(pull.with_as::<PullScreen, _>(|s, _| s.tab), Some(PR_TAB_CODE_REVIEWS));
        detail.pop();
        assert_eq!(detail.top().as_ref(), Some(&pull));
    }

    #[test]
    fn board_run_targets_the_covered_full_pull_in_its_own_window() {
        let fixture = ScreenFixture::new(vec![briareus_core::models::Route {
            method: "POST".into(), path: "/pulls/{prNumber}/serve".into(), access: "manage".into(),
        }]);
        assert!(store::supports("serve_pull"));
        fixture.state().block_write = true;
        let main = app::open_test_window(1200, 900);
        let _main_window = MainWindow;
        // SAFETY: showing this test's window.
        unsafe { let _ = ShowWindow(main, SW_SHOWNOACTIVATE); }
        let project = Project { repo: "example/board-run".into(), ..Default::default() };
        let board = crate::screens::pulls::new(&project);
        app::show_detail(board.clone());
        let root = crate::screens::placeholder_screen_new();
        let origin = detached::open(root.clone(), None, false).unwrap();
        let pull = super::super::pull::pull_code_reviews_new(&project, 12);
        app::push_from(&root, pull.clone());
        button_key(&origin, BUTTON_BASE + PR_TAB_BODY);
        let cover = pull_detail_new(&project, 34, None, None);
        app::push_from(&pull, cover.clone());
        assert_eq!(origin.top().as_ref(), Some(&cover));

        board.with_as::<PullsScreen, _>(|s, cx| {
            let rows = Json::parse_str(r#"[{"number":12,"title":"Workspace fixture"}]"#).unwrap();
            s.pulls = briareus_core::board::pull_summaries_parse(&rows);
            super::super::pull::board_open_run(s, cx, 0);
        }).unwrap();
        store::dispatch();
        assert_eq!(origin.top().as_ref(), Some(&pull));
        assert_eq!(pull.with_as::<PullScreen, _>(|s, _| s.tab), Some(PR_TAB_RUN));
        assert_eq!(app::detail_pane().unwrap().top().as_ref(), Some(&board));
        fixture.resume().set();
        fixture.pump(1);
        assert_eq!(fixture.writes(), 1);
        assert!(fixture.state().url.as_deref().is_some_and(|url| url.contains("/pulls/12/serve")));
    }

    #[test]
    fn run_events_do_not_interrupt_a_click_on_another_tab() {
        let mut fixture = ScreenFixture::new(vec![briareus_core::models::Route {
            method: "GET".into(), path: "/sessions/{sessionId}".into(), access: "read".into(),
        }]);
        assert!(store::supports("session"));
        fixture.state().read_response = Some(r#"{"events":[{"seq":1,"kind":"setup","text":"Workspace log line"}]}"#.into());
        let project = Project { repo: "example/input".into(), ..Default::default() };
        let screen = pull_detail_new(&project, 12, None, None);
        screen.with_as::<PullScreen, _>(|s, _| {
            s.run_busy = true;
            s.run_session = Some("setup-session".to_string());
            s.pr = Json::parse_str(r#"{"title":"Input fixture","state":"open"}"#).unwrap();
        });
        let pane = fixture.mount(&screen);
        pane.set_root(Some(screen.clone()));
        pane.layout_now();
        let item = pane.with_doc(|doc| doc.items.iter().find(|item| {
            item.action == ACT_PR_TAB && item.arg == PR_TAB_CODE_REVIEWS as isize
        }).unwrap().rc);
        let offset = pane.to_content(0, 0);
        let x = (item.left + item.right) / 2 - offset.x;
        let y = (item.top + item.bottom) / 2 - offset.y;
        let point = LPARAM((x | (y << 16)) as isize);
        // SAFETY: sending the mouse press to the fixture's own pane.
        unsafe { SendMessageW(pane.hwnd(), WM_LBUTTONDOWN, Some(WPARAM(1)), Some(point)); }
        assert!(pane.with_doc(|doc| doc.pressed.is_some()));
        let web_changed = screen.with(|_, cx| super::super::pull_preview::web_changed(cx)).unwrap();
        web_changed();
        screen.with_as::<PullScreen, _>(super::super::pull_preview::run_log_tick).unwrap();
        fixture.pump(1);
        pane.layout_now();
        // SAFETY: releasing the mouse on the same document tab.
        unsafe { SendMessageW(pane.hwnd(), WM_LBUTTONUP, None, Some(point)); }
        assert_eq!(screen.with_as::<PullScreen, _>(|s, _| s.tab), Some(PR_TAB_CODE_REVIEWS));
        assert_eq!(screen.with_as::<PullScreen, _>(|s, _| s.log.count()), Some(1));
        crate::testing::action(&screen, ACT_PR_TAB, PR_TAB_RUN as isize);
        pane.layout_now();
        assert!(pane.with_doc(|doc| crate::testing::find(doc, "Workspace log line").is_some()));

        fixture.state().read_response = Some(r#"{"events":[{"seq":2,"kind":"setup","text":"Run remains live"}]}"#.into());
        screen.with_as::<PullScreen, _>(super::super::pull_preview::run_log_tick).unwrap();
        fixture.pump(1);
        pane.layout_now();
        assert!(pane.with_doc(|doc| crate::testing::find(doc, "Run remains live").is_some()));
    }

}
