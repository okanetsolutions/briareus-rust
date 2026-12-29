//! Native presentations of a PR's content tabs. Each presentation uses the same PullScreen state.
use super::internal::*;
use crate::canvas::Canvas;
use crate::pane::Pane;
use crate::screens::{Cx, ScreenRef};
use crate::theme::{FontId, px, theme, theme_apply_control};
use crate::{app, detached, store};
use briareus_core::strutil::utf8_to_wide;
use std::cell::RefCell;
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

type PullLookup = Box<dyn Fn() -> Option<ScreenRef>>;

thread_local! {
    static OPEN_PULLS: RefCell<HashMap<String, PullLookup>> = RefCell::new(HashMap::new());
}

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
    detached::find(&tab_id(s, tab))
}

pub(super) fn existing(id: &str) -> Option<ScreenRef> {
    OPEN_PULLS.with(|pulls| {
        let existing = pulls.borrow().get(id)?()?;
        let main = app::window();
        existing.presentations().iter().any(|view| {
            view.view().is_some() || view.pane().is_some_and(|pane| {
                // SAFETY: a query for the pane's containing top-level window.
                !main.is_invalid() && unsafe { GetAncestor(pane.hwnd(), GA_ROOT) } == main
            })
        }).then_some(existing)
    })
}

pub(super) fn remember(id: &str, screen: &ScreenRef) {
    OPEN_PULLS.with(|pulls| {
        let mut pulls = pulls.borrow_mut();
        pulls.retain(|_, lookup| lookup().is_some());
        pulls.insert(id.to_owned(), Box::new(screen.callback_screen()));
    });
}

pub(super) fn tab_visible(s: &PullScreen, tab: i32) -> bool {
    let main_tab = if s.view_tab.is_some() { s.saved_tab } else { s.tab };
    window_for(s, tab).map_or(main_tab == tab, |pane| pane.is_shown() && pane.depth() == 1)
}

pub(super) fn reveal(pane: &Pane) {
    pane.pop_to_root();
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
            if let Some(window) = window_for(s, tab) {
                return Err(window);
            }
            if s.tab == tab {
                s.tab_scroll.insert(tab, pane.scroll_state());
                hide_content(s, cx);
            } else if tab == PR_TAB_RUN {
                // Serving is the normal effect of explicitly opening Run.
                let main = s.tab;
                super::pull_preview::run_open(s, cx);
                s.tab = main;
            }
            Ok((tab_id(s, tab), pull_id(s), s.tab_scroll.get(&tab).cloned()))
        }) else { return };
        let (id, pr, scroll) = match prepared {
            Ok(prepared) => prepared,
            Err(window) => {
                reveal(&window);
                return;
            }
        };
        let view = screen.share(&id, Some(tab));
        if let Some(window) = detached::open_tab(view.clone(), &at, reattach) {
            remember(&pr, &view);
            if let Some(scroll) = scroll {
                window.restore_scroll(scroll);
            }
        }
        pane.relayout();
    });
}

fn reattach(window: &Pane) -> bool {
    let Some(view) = window.root() else { return false };
    let Some(tab) = view.view() else { return false };
    if view.is_busy() {
        return false;
    }
    let Some(id) = view.with_as::<PullScreen, _>(|s, cx| {
        if window.depth() == 1 {
            s.tab_scroll.insert(tab, window.scroll_state());
        }
        hide_content(s, cx);
        pull_id(s)
    }) else { return false };
    let main_window = app::window();
    let main = match view.presentations().into_iter().find(|top| {
        top.view().is_none() && top.pane().is_some_and(|pane| {
            // SAFETY: a query for the pane's containing top-level window.
            (unsafe { GetAncestor(pane.hwnd(), GA_ROOT) }) == main_window && pane.top().as_ref() == Some(top)
        })
    }) {
        Some(main) => main,
        None => {
            let main = view.share(&id, None);
            app::push_detail(main.clone());
            if main.pane().is_none_or(|pane| pane.top().as_ref() != Some(&main)) {
                return false;
            }
            main
        }
    };
    // Select after the detached pane has gone, so selecting this tab cannot raise its old window.
    let main = main.downgrade();
    store::defer(move || {
        if let Some(main) = main.upgrade() {
            main.with_as::<PullScreen, _>(|s, cx| {
                remember(&id, cx.screen());
                if s.tab != tab {
                    save_scroll(s, cx);
                    hide_content(s, cx);
                }
                s.tab = tab;
                super::pull::activate_tab(s, cx);
                restore_scroll(s, cx);
                if let Some(hwnd) = cx.hwnd() {
                    // SAFETY: the tab has been restored to this pane.
                    let _ = unsafe { SetFocus(Some(hwnd)) };
                }
            });
        }
    });
    true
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
    if s.web_parent == cx.hwnd().unwrap_or_default()
        && let Some(web) = &s.web
    {
        web.show(false);
    }
    if let Some(parent) = cx.hwnd() {
        for control in [s.address.edit(), s.reviews.reason, s.reviews.approvals.note_box].into_iter().flatten() {
            if owned_by(control, parent) {
                // SAFETY: hiding a control owned by this presentation.
                let _ = unsafe { ShowWindow(control, SW_HIDE) };
            }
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
    for control in [s.address.edit(), s.reviews.reason, s.reviews.approvals.note_box].into_iter().flatten() {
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

pub(super) fn command(s: &PullScreen, cx: &Cx, id: i32, code: i32, control: HWND) -> bool {
    if cx.hwnd().and_then(|hwnd| s.tab_buttons.get(&(hwnd.0 as usize))).is_some_and(|buttons| buttons.command(id, code, control)) {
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
        button_key(&detail, BUTTON_BASE + PR_TAB_BODY);
        assert!(detached::find(body_id).as_ref() == Some(&body));

        let other = pull_detail_new(&project, 34, None, None);
        app::show_detail(other.clone());
        assert!(!first.is_live());
        done.expect("pending completion")("completion retained".into());
        let reopened = pull_detail_new(&project, 12, None, None);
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

        // SAFETY: using the native close message on our test's detached window.
        unsafe { SendMessageW(reviews_hwnd, WM_CLOSE, None, None); }
        store::dispatch();
        assert!(detached::find(reviews_id).is_none());
        assert!(other.is_live());
        let returned = detail.top().expect("the reattached pull");
        assert_eq!(returned.id(), Some("pull:example/repo#12"));
        assert_eq!(returned.with_as::<PullScreen, _>(|s, _| s.tab), Some(PR_TAB_CODE_REVIEWS));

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
}
