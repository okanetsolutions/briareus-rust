//! Port of app/screen_pulls_pull_preview.c: the Sessions tab and the Run tab (serving the pull request in an embedded
//! browser, its log and profiles).

use crate::project::run::run_browser_bar;
use super::internal::*;
use super::pull_loading::{send, sessions_read};
use crate::canvas::Canvas;
use crate::common::doc_session_row;
use crate::doc::{ButtonStyle, Doc, Item, Paint};
use crate::screens::Cx;
use crate::store::{self, Request};
use crate::theme::{DT_END_ELLIPSIS, DT_NOPREFIX, DT_SINGLELINE, DT_WORDBREAK, FontId, blend, px, theme};
use briareus_core::board::{
    run_log_add, run_log_add_events, run_log_clear, run_profiles_parse, run_session_preparing, run_session_serving, safe_web_url,
};
use briareus_core::json::{Json, NULL};
use briareus_core::strutil::utf8_to_wide;
use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, KillTimer, MF_CHECKED, MF_STRING, SetTimer, TPM_LEFTALIGN, TPM_RETURNCMD,
    TPM_TOPALIGN, TrackPopupMenu,
};
use windows::core::PCWSTR;

pub(crate) fn set_timer(cx: &Cx, id: usize, ms: u32) {
    if let Some(hwnd) = cx.hwnd() {
        // SAFETY: a timer on the pane's own window; the screen kills it, and the window ignores it once destroyed.
        unsafe { SetTimer(Some(hwnd), id, ms, None) };
    }
}

pub(crate) fn kill_timer(cx: &Cx, id: usize) {
    if let Some(hwnd) = cx.hwnd() {
        // SAFETY: a timer this screen set on its pane's window.
        let _ = unsafe { KillTimer(Some(hwnd), id) };
    }
}

/// The 🗑 of a session row, painted in `rc`: muted, red with a tint under the pointer, an ellipsis while deleting
/// (C `screen_pulls_paint_delete_run`); also drawn by the Run tab's header.
pub(crate) fn paint_delete_run(doc: &Doc, item: &Item, cv: &mut Canvas, rc: &RECT) {
    let t = theme();
    let deleting = item.data.is_some();
    let hovered = item.action != 0 && doc.item_hovered(item);
    if hovered {
        let tint = blend(t.danger, t.elevated, 0.14);
        cv.fill_round_rect(rc, px(6), tint, tint);
    }
    if deleting {
        let mut r = *rc;
        cv.draw_text("\u{2026}", &mut r, FontId::Caption, t.muted, crate::theme::DT_CENTER | crate::theme::DT_VCENTER | DT_SINGLELINE);
    } else {
        let color = if hovered { t.danger } else if item.action != 0 { t.muted } else { t.line_strong };
        cv.draw_glyph('\u{E74D}', rc, FontId::IconSmall, color);
    }
}

/// The Sessions tab: the conversations on this pull request, each with its 🗑 (C `screen_pulls_layout_runs`).
pub(crate) fn layout_runs(s: &PullScreen, doc: &mut Doc, c: Col) {
    let t = theme();
    if let Some(error) = &s.run_error {
        doc.notice(c.x, c.w, error);
        doc.space(px(8));
    }
    if s.runs.is_empty() {
        doc.text(c.x, c.w, "No conversations on this pull request", FontId::Callout, t.secondary, DT_SINGLELINE);
        return;
    }
    let deletable = store::supports("delete");
    let bw = px(28);
    for (i, run) in s.runs.iter().enumerate() {
        let bx = doc_session_row(doc, c.x, c.w, run, ACT_OPEN_RUN, i as isize, false, t.elevated, if deletable { bw + px(8) } else { 0 });
        if deletable {
            // Laid after the row, so it is the topmost item there and takes the click instead of the row.
            let row = doc.items[bx].rc;
            let mid = (row.top + row.bottom) / 2;
            let br = RECT { left: row.right - px(10) - bw, top: mid - bw / 2, right: row.right - px(10), bottom: mid + bw / 2 };
            let di = doc.add(&br, Paint::Custom(Box::new(paint_delete_run)));
            let mine = s.deleting_run.as_deref() == Some(run.id());
            let it = &mut doc.items[di];
            // The marker of the pending deletion.
            it.data = if mine { Some(Box::new(())) } else { None };
            if s.deleting_run.is_none() {
                it.action = ACT_DELETE_RUN;
                it.arg = i as isize;
                it.hand = true;
            }
        }
        doc.space(px(6));
    }
}

/// The Run tab's session was deleted, and the workspace serving it with it: the tab forgets it and gives way to the PR
/// body; opening it again prepares a new one.
pub(super) fn run_forget(s: &mut PullScreen, cx: &Cx) {
    s.req_run = None;
    s.preview_record = Default::default();
    s.req_log = None;
    s.run_busy = false;
    s.run_pending = false;
    s.run_session = None;
    s.run_url = None;
    s.run_profile = None;
    s.run_asked = None;
    s.serve_error = None;
    s.log_session = None;
    run_log_clear(&mut s.log);
    s.web = None;
    crate::project::run::run_address_free(&mut s.address);
    if super::pull_tabs_window::window_for(s, PR_TAB_RUN).is_none() {
        let docked = if s.view_tab.is_some() { &mut s.saved_tab } else { &mut s.tab };
        if *docked == PR_TAB_RUN {
            *docked = PR_TAB_BODY;
        }
    }
    if cx.pane().is_some() {
        kill_timer(cx, TIMER_RUN_LOG);
        cx.header_changed();
    }
}

/// A session deleted from the Sessions tab, or the Run tab's (C `screen_pulls_delete_run_done`).
pub(crate) fn delete_run_done(s: &mut PullScreen, cx: &Cx, req: Request) {
    let id = req.args.get("sessionId").str().unwrap_or("").to_string();
    if req.ok {
        s.run_error = None;
        if s.run_session.as_deref() == Some(id.as_str()) || s.log_session.as_deref() == Some(id.as_str()) {
            run_forget(s, cx);
        }
        // The sidebar drops the row now instead of at its next poll, and so does this list.
        crate::screens::projects::sessions_forget(Some(&s.project.repo), &id);
        if let Some(i) = s.runs.iter().position(|r| r.id() == id) {
            s.runs.remove(i);
        }
    } else {
        store::request_error_into(&mut s.run_error, &req);
    }
    s.deleting_run = None;
    // A list read while the delete was in flight may still hold the row: read it again.
    if store::supports("sessions") {
        s.req_sessions = None;
        sessions_read(s, cx);
    }
    cx.relayout();
}

/// The run profile the Run tab shows: the one picked, the one served, else the default (C `screen_pulls_run_shown_profile`).
pub(crate) fn run_shown_profile(s: &PullScreen) -> Option<&str> {
    s.run_want.as_deref().or(s.run_profile.as_deref()).or(s.profiles.first().map(String::as_str))
}

/// The Run tab: the browser's area under its address bar, down to the bottom of the pane, with what is happening
/// written in it until the page is up. The tab itself is the run profile dropdown (C `screen_pulls_layout_run`).
pub(crate) fn layout_run(s: &mut PullScreen, cx: &Cx, doc: &mut Doc, w: i32) {
    let t = theme();
    let view = cx.pane().map(|p| p.content_rect()).unwrap_or_default();
    if let Some(error) = &s.run_error {
        doc.notice(px(4), w - px(8), error);
        doc.space(px(10));
    }
    if store::supports("sessionsPreview") {
        s.preview_record.layout(doc, px(4), w - px(8), ACT_RUN_PREVIEW);
    }
    let page = s.run_url.is_some() && !s.run_busy && s.web.as_ref().is_some_and(|w| w.ready());
    if page && let Some(error) = &s.serve_error {
        doc.text(px(4), w - px(8), error, FontId::Footnote, t.danger, DT_SINGLELINE | DT_END_ELLIPSIS);
        doc.space(px(10));
    }
    if s.run_url.is_some() && !s.run_busy {
        let actions = [ACT_WEB_BACK, ACT_WEB_FORWARD, ACT_WEB_RELOAD, ACT_WEB_BROWSER];
        run_browser_bar(doc, w, s.web.as_ref(), s.run_url.as_deref(), actions, &mut s.address);
    }
    let area = doc.y;
    let h = ((view.bottom - view.top) - area - px(12)).max(px(320));
    s.web_rc = RECT { left: 0, top: area, right: w, bottom: area + h };
    if page {
        doc.y = area + h;
        return;
    }
    let error: Option<String> = if s.run_busy {
        None
    } else if s.run_url.is_none() {
        s.serve_error.clone()
    } else {
        s.web.as_ref().and_then(|w| w.error()).map(str::to_string)
    };
    let text: Option<String> = if let Some(error) = &error {
        Some(error.clone())
    } else if s.run_busy && s.run_url.is_some() {
        Some(match &s.run_asked {
            Some(asked) => format!("Restarting with profile {asked}\u{2026}"),
            None => "Serving it again\u{2026}".to_string(),
        })
    } else if s.run_url.is_some() {
        Some("Starting the browser\u{2026}".to_string())
    } else if s.run_busy && s.run_session.is_some() {
        Some("Serving it\u{2026}".to_string())
    } else if !s.run_busy && !s.run_pending {
        Some("No workspace is serving this pull request.".to_string())
    } else if s.log.count() > 0 {
        // Once the setup's console has lines it says what is happening; until then, a line saying what is coming.
        None
    } else {
        Some(
            "Preparing a workspace for this pull request and serving it with the project\u{2019}s run commands. This can take a few minutes\u{2026}"
                .to_string(),
        )
    };
    if let Some(text) = &text {
        doc.text(px(4), w - px(8), text, FontId::Body, if error.is_some() { t.danger } else { t.muted }, DT_WORDBREAK);
    }
    if s.run_url.is_none() && !s.run_busy && !s.run_pending && store::supports("serve_pull") {
        doc.space(px(10));
        let label = if s.serve_error.is_some() { "▶ Try again" } else { "▶ Start Run" };
        doc.button(px(4), 0, label, ButtonStyle::Bordered, ACT_RUN_RETRY, 0, true);
    } else if error.is_some() && s.run_url.is_some() {
        doc.space(px(8));
        let i = doc.text(px(4), w - px(8), "Open in your browser instead \u{2197}", FontId::Body, t.accent, DT_SINGLELINE);
        doc.items[i].action = ACT_WEB_BROWSER;
        doc.items[i].hand = true;
    }
    // The setup as it happens, its latest lines filling what is left of the area, as a terminal does.
    if s.log.count() > 0 && (s.run_busy || s.run_url.is_none()) {
        doc.space(px(12));
        let line = px(17);
        let room = area + h - doc.y - px(24);
        let fit = if room > line { (room / line) as usize } else { 1 };
        let first = s.log.count().saturating_sub(fit);
        let bx = doc.box_begin(px(4), w - px(8), px(10), t.sunken, t.line, px(6));
        doc.items[bx].hover_fill = false;
        for i in first..s.log.count() {
            let color = if s.log.errors[i] { t.danger } else { t.secondary };
            doc.text(px(16), w - px(32), &s.log.lines[i], FontId::MonoSmall, color, DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX);
        }
        doc.box_end(bx, px(10));
    }
    if doc.y < area + h {
        doc.y = area + h;
    }
}

fn log_follow(s: &mut PullScreen, session: &str) {
    if s.log_session.as_deref() == Some(session) {
        return;
    }
    s.log_session = Some(session.to_string());
    run_log_clear(&mut s.log);
}

fn log_events_done(s: &mut PullScreen, cx: &Cx, req: Request) {
    if !req.ok || req.args.get("sessionId").str() != s.log_session.as_deref() {
        return;
    }
    let events = req.result.as_ref().unwrap_or(&NULL).get("events");
    if run_log_add_events(&mut s.log, events) {
        relayout_run(s, cx);
    }
}

/// While `serve_pull` prepares the session, its id is not known yet: the newest ▶ Run session on this pull request is it.
fn log_find_done(s: &mut PullScreen, req: Request) {
    if !req.ok || s.run_session.is_some() {
        return;
    }
    if let Some(id) = run_session_preparing(req.result.as_ref().unwrap_or(&NULL), s.number) {
        log_follow(s, &id);
    }
}

/// The Run tab's log timer: the transcript of the session being served, read past what was read (C
/// `screen_pulls_run_log_tick`).
pub(crate) fn run_log_tick(s: &mut PullScreen, cx: &Cx) {
    if !s.run_busy {
        kill_timer(cx, TIMER_RUN_LOG);
        return;
    }
    if s.req_log.is_some() {
        return;
    }
    if let Some(session) = s.run_session.clone() {
        log_follow(s, &session);
    }
    if let Some(session) = s.log_session.clone()
        && store::supports("session")
    {
        let mut args = Json::object();
        args.set_str("sessionId", Some(&session));
        args.set_num("since", s.log.cursor);
        s.req_log = Some(send(
            "session",
            args,
            0,
            TAG_RUN_LOG,
            cx.deliver(|s: &mut PullScreen, cx, req: Request| {
                s.req_log = None;
                log_events_done(s, cx, req);
            }),
        ));
    } else if s.run_session.is_none() && store::supports("sessions") {
        let mut args = Json::object();
        args.set_str("repo", Some(&s.project.repo));
        s.req_log = Some(send(
            "sessions",
            args,
            0,
            TAG_RUN_LOG,
            cx.deliver(|s: &mut PullScreen, _cx, req: Request| {
                s.req_log = None;
                log_find_done(s, req);
            }),
        ));
    }
}

/// C `screen_pulls_run_changed`.
pub(crate) fn run_changed(cx: &Cx) {
    cx.relayout();
    cx.header_changed();
}

/// Log and browser events repaint only the visible pane that owns Run.
fn relayout_run(s: &PullScreen, cx: &Cx) {
    let pane = if let Some(detached) = super::pull_tabs_window::window_for(s, PR_TAB_RUN) {
        (detached.depth() == 1).then_some(detached)
    } else {
        let docked_tab = if s.view_tab.is_some() { s.saved_tab } else { s.tab };
        if docked_tab != PR_TAB_RUN {
            return;
        }
        cx.screen().presentations().into_iter().filter(|view| view.view().is_none()).find_map(|view| {
            view.pane().filter(|pane| pane.top().as_ref() == Some(&view))
        })
    };
    if let Some(pane) = pane.filter(crate::pane::Pane::is_shown) {
        pane.relayout();
    }
}

/// The browser can finish loading after its view has been covered or moved to another pane.
pub(crate) fn web_changed(cx: &Cx) -> Box<dyn Fn()> {
    let target = cx.screen().callback_screen();
    Box::new(move || {
        if let Some(screen) = target() {
            screen.call(|s, cx| {
                if let Some(s) = s.as_any_mut().downcast_mut::<PullScreen>() {
                    relayout_run(s, cx);
                }
            });
        }
    })
}

/// Shows the served address in the Run tab, starting the browser again when the address changed.
fn show_run(s: &mut PullScreen, cx: &Cx, url: &str) {
    if s.run_url.as_deref() != Some(url) {
        s.web = None;
        s.run_url = Some(url.to_string());
    }
    run_changed(cx);
}

fn profiles_done(s: &mut PullScreen, cx: &Cx, req: Request) {
    if !req.ok {
        return;
    }
    s.profiles_read = true;
    s.profiles = run_profiles_parse(req.result.as_ref().unwrap_or(&NULL), &s.project.repo);
    run_changed(cx);
}

pub(crate) fn read_preview(s: &mut PullScreen, cx: &Cx) {
    if let Some(id) = s.run_session.as_deref().filter(|_| store::supports("sessionsPreview")) {
        let args = crate::screens::preview::session_args(id);
        s.preview_record.request = Some(store::call("sessionsPreview", args, 0, cx.deliver(
            |s: &mut PullScreen, cx, req| {
                s.preview_record.done(req);
                run_changed(cx);
            },
        )));
    }
}

fn run_done(s: &mut PullScreen, cx: &Cx, req: Request) {
    s.run_busy = false;
    let switched = req.args.get("sessionId").str().is_some();
    let asked = s.run_asked.take();
    if !req.ok {
        store::request_error_into(&mut s.serve_error, &req);
        let gone = req.error.as_ref().is_some_and(|e| e.status == 404 || e.message.as_deref().is_some_and(|m| m.contains("no live workspace")));
        if switched && gone {
            // The session closed or expired, and its page with it: the next try prepares a new one.
            s.run_session = None;
            s.preview_record = Default::default();
            s.run_url = None;
            s.web = None;
        } else if switched {
            // A refused switch leaves the app serving what it served.
            s.run_want = s.run_profile.clone();
        }
    } else {
        let result = req.result.as_ref().unwrap_or(&NULL);
        if let Some(id) = result.get("session").get("id").str() {
            s.run_session = Some(id.to_string());
        }
        read_preview(s, cx);
        s.run_profile = result.get("profile").dup_str();
        match result.get("url").str() {
            Some(url) if safe_web_url(url) => {
                let same = s.run_url.as_deref() == Some(url);
                show_run(s, cx, url);
                // The same address after a restart is a new app behind it.
                if same && let Some(web) = &mut s.web {
                    web.reload();
                }
            }
            _ => s.serve_error = Some("The server did not say where it serves the pull request.".to_string()),
        }
        // A profile picked while this request was out, or a new session served with the default.
        if s.run_want.is_some() && s.run_session.is_some() && s.run_want != asked && s.run_want != s.run_profile {
            run_start(s, cx);
            return;
        }
        if store::supports("sessions") {
            s.req_sessions = None;
            sessions_read(s, cx);
        }
    }
    run_changed(cx);
}

/// Serves the pull request: the run's session again, with the picked profile, when there is one; else a new session,
/// which the server serves with the project's default profile (switched afterwards when another was picked)
/// (C `screen_pulls_run_start`).
pub(crate) fn run_start(s: &mut PullScreen, cx: &Cx) {
    if s.run_busy {
        return;
    }
    s.run_busy = true;
    s.serve_error = None;
    let mut args = Json::object();
    let op = match s.run_session.clone() {
        Some(session) if store::supports("serve") => {
            args.set_str("sessionId", Some(&session));
            if let Some(want) = &s.run_want {
                args.set_str("profile", Some(want));
            }
            s.run_asked = s.run_want.clone();
            "serve"
        }
        _ => {
            args.set_str("repo", Some(&s.project.repo));
            args.set_num("prNumber", s.number as f64);
            "serve_pull"
        }
    };
    s.req_run = Some(send(
        op,
        args,
        170000,
        TAG_RUN,
        cx.deliver(|s: &mut PullScreen, cx, req: Request| {
            s.req_run = None;
            run_done(s, cx, req);
        }),
    ));
    if let Some(asked) = &s.run_asked {
        run_log_add(&mut s.log, &format!("\u{25B6} Switching to profile {asked}"), false);
    }
    if cx.pane().is_some() {
        if let Some(pane) = super::pull_tabs_window::window_for(s, PR_TAB_RUN) {
            // SAFETY: starting the log timer on the pane which currently owns Run.
            unsafe { SetTimer(Some(pane.hwnd()), TIMER_RUN_LOG, 1500, None) };
        } else {
            set_timer(cx, TIMER_RUN_LOG, 1500);
        }
    }
    run_changed(cx);
}

/// A Run already serving this pull request (one of its sessions with serve links) is shown as it is.
fn run_adopt(s: &mut PullScreen, cx: &Cx) -> bool {
    let rows = Json::Array(s.runs.iter().map(|r| r.raw.clone()).collect());
    let Some((id, url)) = run_session_serving(&rows, s.number) else { return false };
    s.run_session = Some(id);
    show_run(s, cx, &url);
    read_preview(s, cx);
    true
}

/// C `screen_pulls_run_resume`.
pub(crate) fn run_resume(s: &mut PullScreen, cx: &Cx) {
    if s.run_url.is_none() && !s.run_busy && s.serve_error.is_none() && !run_adopt(s, cx) {
        run_start(s, cx);
    }
}

/// The Run tab was opened: reads the project's run profiles once (C `screen_pulls_profiles_load`).
pub(crate) fn profiles_load(s: &mut PullScreen, cx: &Cx) {
    if !s.profiles_read && s.req_profiles.is_none() && store::supports("projects") && store::supports("serve_pull") {
        s.req_profiles = Some(send(
            "projects",
            Json::object(),
            0,
            TAG_PROFILES,
            cx.deliver(|s: &mut PullScreen, cx, req: Request| {
                s.req_profiles = None;
                profiles_done(s, cx, req);
            }),
        ));
    }
}

/// Opens the Run tab, serving the pull request unless it is served (C `screen_pulls_run_open`).
pub(crate) fn run_open(s: &mut PullScreen, cx: &Cx) {
    s.tab = PR_TAB_RUN;
    read_preview(s, cx);
    profiles_load(s, cx);
    // Until the Sessions list is read, a Run serving this pull request may be in it.
    if store::supports("sessions") && !s.runs_read {
        s.run_pending = true;
    } else {
        run_resume(s, cx);
    }
    run_changed(cx);
}

/// The Run tab's profile menu at `pt` (C `screen_pulls_run_pick_profile`).
pub(crate) fn run_pick_profile(s: &mut PullScreen, cx: &Cx, pt: POINT) {
    if s.profiles.is_empty() {
        return;
    }
    let Some(hwnd) = cx.hwnd() else { return };
    let shown = run_shown_profile(s).map(str::to_string);
    // SAFETY: a popup menu built, tracked and destroyed here, its strings outliving the calls that read them.
    let chosen = unsafe {
        let Ok(menu) = CreatePopupMenu() else { return };
        for (i, profile) in s.profiles.iter().enumerate() {
            let label = if i > 0 { profile.clone() } else { format!("{profile} (default)") };
            let wide = utf8_to_wide(&label);
            let checked = if shown.as_deref() == Some(profile.as_str()) { MF_CHECKED } else { Default::default() };
            let _ = AppendMenuW(menu, MF_STRING | checked, 1 + i, PCWSTR(wide.as_ptr()));
        }
        let chosen = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_LEFTALIGN | TPM_TOPALIGN, pt.x, pt.y, None, hwnd, None);
        let _ = DestroyMenu(menu);
        chosen.0
    };
    if chosen < 1 || chosen as usize > s.profiles.len() || shown.as_deref() == Some(s.profiles[chosen as usize - 1].as_str()) {
        return;
    }
    s.run_want = Some(s.profiles[chosen as usize - 1].clone());
    // While a request is out, its answer switches to the new pick.
    if !s.run_busy {
        run_start(s, cx);
    }
    run_changed(cx);
}
