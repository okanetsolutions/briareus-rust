//! Port of app/screen_provider_settings_status.c: the Status tab, and the connection's status read, the login and
//! Test.

use super::controls::clear_edit;
use super::fields::{edit_text, line_count, list_from_text, set_edit_text};
use super::internal::*;
use super::LOGIN_WAITS_MS;
use crate::app;
use crate::canvas::font_height;
use crate::doc::{ButtonStyle, Doc};
use crate::screens::Cx;
use crate::store::{self, Request, request_error_into};
use crate::theme::{DT_END_ELLIPSIS, DT_LEFT, DT_RIGHT, DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK, FontId, open_web_url, px, theme};
use briareus_core::json::Json;
use briareus_core::models::board_date_parse;
use briareus_core::provider_status::provider_login_landed;
use briareus_core::strutil::capitalized;
use windows::Win32::Foundation::{FILETIME, RECT, SYSTEMTIME};
use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows::Win32::UI::WindowsAndMessaging::{KillTimer, SetTimer};

/// Unix seconds as the local wall clock.
fn local_time(when: i64) -> SYSTEMTIME {
    let u = (when as u64).wrapping_mul(10_000_000).wrapping_add(116_444_736_000_000_000);
    let ft = FILETIME { dwLowDateTime: u as u32, dwHighDateTime: (u >> 32) as u32 };
    let (mut utc, mut local) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    // SAFETY: plain structs on the stack.
    unsafe {
        let _ = FileTimeToSystemTime(&ft, &mut utc);
        if SystemTimeToTzSpecificLocalTime(None, &utc, &mut local).is_err() {
            local = utc;
        }
    }
    local
}

/// When a time falls: the clock today, the weekday and the clock on another day, as the dashboard prints resets.
fn format_when(iso: Option<&str>) -> Option<String> {
    let t = board_date_parse(iso?)?;
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    let (when, now) = (local_time(t), local_time(now));
    let today = when.wYear == now.wYear && when.wMonth == now.wMonth && when.wDay == now.wDay;
    let clock = format!("{:02}:{:02}", when.wHour, when.wMinute);
    if today {
        return Some(clock);
    }
    const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    Some(format!("{} {clock}", DAYS[when.wDayOfWeek as usize % 7]))
}

/// The connection at a glance, as the dashboard's status headline: a dot and a sentence. `None` before a status was
/// read.
fn status_headline(status: Option<&Json>) -> Option<(String, &'static str)> {
    let status = status.filter(|s| s.is_object())?;
    let auth = status.get("auth");
    let logged = auth.get("loggedIn");
    let available = !status.get("available").bool_is(false);
    let email = auth.get("email").str_nonempty();
    let detail = auth.get("detail").str_nonempty();
    let dot = if !available || logged.bool_is(false) {
        "failed"
    } else if logged.bool_is(true) {
        "idle"
    } else {
        ""
    };
    let text = if !available {
        "The CLI is not installed on this machine".to_string()
    } else if logged.bool_is(true) {
        email.map_or("Connected".to_string(), |e| format!("Connected: {e}"))
    } else if logged.bool_is(false) {
        detail.map_or("Not connected".to_string(), |d| format!("Not connected: {d}"))
    } else {
        "Connection not checked yet".to_string()
    };
    Some((text, dot))
}

/// A label and its value, in the dashboard's two columns; nothing when there is no value.
fn status_row(doc: &mut Doc, x: i32, w: i32, label: &str, value: Option<&str>, mono: bool) {
    let Some(value) = value.filter(|v| !v.is_empty()) else { return };
    let t = theme();
    let lw = px(150);
    let top = doc.y;
    let l = RECT { left: x, top, right: x + lw, bottom: top + font_height(FontId::Footnote) };
    doc.text_at(&l, label, FontId::Footnote, t.muted, DT_LEFT | DT_SINGLELINE);
    let f = if mono { FontId::Mono } else { FontId::Footnote };
    doc.text(x + lw + px(14), w - lw - px(14), value, f, t.ink, DT_LEFT | DT_WORDBREAK);
    if doc.y < l.bottom {
        doc.y = l.bottom;
    }
    doc.space(px(3));
}

/// A quota window's bar: its label and use above a track filled green, amber past 70%, red past 90%.
fn bar(doc: &mut Doc, x: i32, w: i32, label: String, right: String, pct: f64) {
    let h = font_height(FontId::Caption) + px(9);
    doc.custom(
        x,
        w,
        h,
        Box::new(move |_doc, _item, cv, rc| {
            let t = theme();
            let th = font_height(FontId::Caption);
            let mut l = RECT { left: rc.left, top: rc.top, right: rc.right, bottom: rc.top + th };
            cv.draw_text(&label, &mut l, FontId::Caption, t.muted, DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS);
            let mut l2 = l;
            cv.draw_text(&right, &mut l2, FontId::Caption, t.muted, DT_RIGHT | DT_SINGLELINE);
            let track = RECT { left: rc.left, top: l.bottom + px(4), right: rc.right, bottom: l.bottom + px(9) };
            cv.fill_round_rect(&track, px(3), t.sunken, t.sunken);
            let pct = pct.clamp(0.0, 100.0);
            let mut fill = track;
            fill.right = track.left + ((track.right - track.left) as f64 * pct / 100.0) as i32;
            let c = if pct >= 90.0 {
                t.danger
            } else if pct >= 70.0 {
                t.warn
            } else {
                t.ok
            };
            if fill.right > fill.left {
                cv.fill_round_rect(&fill, px(3), c, c);
            }
        }),
        0,
        0,
    );
}

impl FormScreen {
    pub(crate) fn headline(&self, doc: &mut Doc, x: i32, w: i32) {
        let t = theme();
        let Some((text, dot)) = status_headline(self.status.as_ref()) else {
            let (message, color) = match &self.status_error {
                Some(e) => (e.as_str(), t.danger),
                None => ("Checking the connection\u{2026}", t.muted),
            };
            doc.text(x, w, message, FontId::Footnote, color, DT_LEFT | DT_WORDBREAK);
            return;
        };
        doc.custom(
            x,
            w,
            px(24),
            Box::new(move |_doc, _item, cv, rc| {
                let cy = (rc.top + rc.bottom) / 2;
                cv.draw_status_dot(rc.left + px(4), cy, dot);
                let mut r = RECT { left: rc.left + px(16), top: rc.top, right: rc.right, bottom: rc.bottom };
                cv.draw_text(&text, &mut r, FontId::Subheadline, theme().ink, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
            }),
            0,
            0,
        );
    }

    /// The Status tab: who the provider is logged in as, its plan, where its CLI lives, and the quota windows its
    /// plan meters.
    pub(crate) fn layout_status(&self, doc: &mut Doc, x: i32, w: i32) {
        self.headline(doc, x, w);
        doc.space(px(12));
        if let Some(status) = self.status.as_ref().filter(|s| s.is_object()) {
            let auth = status.get("auth");
            let email = auth.get("email").str_nonempty();
            let name = auth.get("name").str_nonempty();
            let account = match (email, name) {
                (Some(e), Some(n)) => format!("{e} ({n})"),
                (Some(e), None) => e.to_string(),
                (None, Some(n)) => n.to_string(),
                (None, None) => String::new(),
            };
            let plan = auth.get("plan").str_nonempty().map(capitalized).unwrap_or_default();
            let available = !status.get("available").bool_is(false);
            let checked = format_when(auth.get("checkedAt").str());
            status_row(doc, x, w, "Account", Some(&account), false);
            status_row(doc, x, w, "Organization", auth.get("organization").str(), false);
            status_row(doc, x, w, "Plan", Some(&plan), false);
            let logged = auth.get("loggedIn");
            if !logged.is_null() {
                status_row(doc, x, w, "Auth", auth.get("detail").str(), false);
            }
            let bin = if available { status.get("binSource").str() } else { Some("not found") };
            status_row(doc, x, w, "Binary", bin, false);
            status_row(doc, x, w, "Login dir", status.get("loginDir").str(), true);
            status_row(doc, x, w, "Checked", checked.as_deref(), false);
            // Which windows a plan meters is the provider's call, so the bars wear the labels that came with them.
            let windows = status.get("usage").get("windows");
            for win in windows.items() {
                let pct = win.get("usedPct").num().unwrap_or(0.0);
                let reset = format_when(win.get("resetsAt").str());
                let label = win.get("label").str().unwrap_or("").to_string();
                let right = match reset {
                    Some(r) => format!("{pct:.0}% used \u{00B7} resets {r}"),
                    None => format!("{pct:.0}% used"),
                };
                doc.space(px(8));
                bar(doc, x, w, label, right, pct);
            }
            if windows.count() == 0 {
                let why = status.get("usage").get("error").str_nonempty();
                doc.space(px(8));
                let text = why.unwrap_or("Usage unavailable: this account\u{2019}s meter could not be read or is not supported.");
                doc.text(x, w, text, FontId::Footnote, theme().muted, DT_LEFT | DT_WORDBREAK);
            }
            doc.space(px(16));
        }
        let busy = store::is_pending(&self.req_status);
        let label = if busy && self.status_fresh { "Checking usage\u{2026}" } else { "Check usage" };
        doc.button(x, 0, label, ButtonStyle::Bordered, ACT_CHECK, 0, !busy && store::supports("provider_status"));
        doc.space(px(8));
        super::view::note(doc, x, w, "Check usage reads the account and its quota again rather than the server's last answer.");
    }

    // MARK: Status, login and Test

    pub(crate) fn load_status(&mut self, cx: &Cx, fresh: bool) {
        if self.id == 0 || store::is_pending(&self.req_login) || !store::supports("provider_status") {
            return;
        }
        self.req_status = None;
        let mut args = Json::object();
        args.set_num("id", self.id as f64);
        if fresh {
            args.set_num("fresh", 1.0);
        }
        self.status_fresh = fresh;
        self.req_status = Some(store::call(
            "provider_status",
            args,
            0,
            cx.deliver(|s: &mut FormScreen, cx, req: Request| {
                s.req_status = None;
                s.status_done(cx, req);
            }),
        ));
        cx.relayout();
    }

    fn status_done(&mut self, cx: &Cx, req: Request) {
        if !req.ok {
            request_error_into(&mut self.status_error, &req);
        } else {
            let status = req.result.as_ref().map(|r| r.get("status").clone()).filter(|s| !s.is_null());
            self.status = status;
            self.status_error = None;
            // A login that landed shows in the sidebar's own login tag.
            let null = Json::null();
            let from = self.login_from.as_ref().unwrap_or(&null);
            let landed = provider_login_landed(from, self.status.as_ref().unwrap_or(&null));
            if self.device_code.is_some() && landed {
                self.device_code = None;
                settings_providers_changed(false);
            }
        }
        cx.relayout();
    }

    fn kill_login_timer(&self, cx: &Cx) {
        if let Some(hwnd) = cx.hwnd() {
            // SAFETY: a timer of our own on the pane's window.
            unsafe {
                let _ = KillTimer(Some(hwnd), TIMER_LOGIN);
            }
        }
    }

    pub(crate) fn set_login_timer(&self, cx: &Cx, ms: i32) {
        if let Some(hwnd) = cx.hwnd() {
            // SAFETY: a timer of our own on the pane's window; the pane hands WM_TIMER to its top screen.
            unsafe {
                SetTimer(Some(hwnd), TIMER_LOGIN, ms as u32, None);
            }
        }
    }

    fn login_done(&mut self, cx: &Cx, req: Request) {
        if !req.ok {
            request_error_into(&mut self.error, &req);
            cx.relayout();
            if let Some(p) = cx.pane() {
                p.scroll_to_top();
            }
            return;
        }
        self.error = None;
        let result = req.result.unwrap_or_default();
        let url = result.get("url").str_nonempty();
        if self.binary == "claude" {
            // claude.ai shows a code once approved; it comes back here to finish.
            if let Some(url) = url {
                open_web_url(url);
                self.code_wanted = true;
                self.focus_first = Some(F_LOGIN_CODE);
            }
        } else if let Some(url) = url {
            // Device auth prints the URL and waits, so the app opens it; the status is read again a few times to
            // catch the login.
            open_web_url(url);
            self.device_code = result.get("deviceCode").dup_nonempty();
            self.login_wait = 0;
            self.set_login_timer(cx, LOGIN_WAITS_MS[0]);
        } else {
            app::alert("Already logged in", "This entry is already logged in.");
            self.load_status(cx, false);
        }
        cx.relayout();
        if let Some(f) = self.focus_first
            && let Some(edit) = self.edits[f]
        {
            self.focus_first = None;
            // SAFETY: focuses our own child Edit.
            unsafe {
                let _ = SetFocus(Some(edit));
            }
        }
    }

    pub(crate) fn cancel_login(&mut self, cx: &Cx) {
        // Picker changes must preserve the initial read, but discard polls from a login attempt.
        if store::is_pending(&self.req_login) || self.login_from.is_some() || self.device_code.is_some() || self.code_wanted {
            self.req_status = None;
        }
        self.req_login = None;
        self.kill_login_timer(cx);
        self.login_from = None;
        self.device_code = None;
        self.code_wanted = false;
    }

    pub(crate) fn login_start(&mut self, cx: &Cx) {
        if !self.can_log_in() || store::is_pending(&self.req_login) {
            return;
        }
        // Wait for the initial read so a late old login cannot be mistaken for this attempt.
        let status_read = self.status.as_ref().is_some_and(Json::is_object);
        if self.binary == "codex" && (!status_read || store::is_pending(&self.req_status)) {
            return;
        }
        let op = if self.binary == "claude" { "provider_login_start" } else { "provider_login" };
        if !store::supports(op) {
            return;
        }
        self.req_status = None;
        self.kill_login_timer(cx);
        self.login_from = self.status.as_ref().map(|s| s.get("auth").clone()).filter(|a| !a.is_null());
        self.device_code = None;
        self.code_wanted = false;
        let mut args = Json::object();
        args.set_num("id", self.id as f64);
        self.req_login = Some(store::call(
            op,
            args,
            0,
            cx.deliver(|s: &mut FormScreen, cx, req: Request| {
                s.req_login = None;
                s.login_done(cx, req);
            }),
        ));
        cx.relayout();
    }

    fn finish_done(&mut self, cx: &Cx, req: Request) {
        let row = req.result.as_ref().filter(|_| req.ok).map(|r| r.get("provider")).filter(|r| r.is_object());
        let Some(row) = row.cloned() else {
            self.error = Some(req.error_or_unexpected());
            cx.relayout();
            if let Some(p) = cx.pane() {
                p.scroll_to_top();
            }
            return;
        };
        self.error = None;
        self.code_wanted = false;
        clear_edit(self.edits[F_LOGIN_CODE]);
        // The saved row now carries its login; the form keeps any change not saved yet.
        self.row.set_bool("hasLogin", true);
        if let Some(dir) = row.get("loginDir").str() {
            self.row.set_str("loginDir", Some(dir));
        }
        self.load_status(cx, false);
        settings_providers_changed(false);
        let label = row.get("label").str_nonempty().unwrap_or("The provider");
        app::alert("Logged in", &format!("{label} is logged in."));
    }

    pub(crate) fn login_finish(&mut self, cx: &Cx) {
        let Some(edit) = self.edits[F_LOGIN_CODE] else { return };
        if !self.code_wanted || store::is_pending(&self.req_login) || !store::supports("provider_login_finish") {
            return;
        }
        let code = edit_text(edit).trim_matches(|c: char| c.is_ascii_whitespace()).to_string();
        if code.is_empty() {
            self.error = Some("Paste the code from the browser first.".to_string());
            cx.relayout();
            return;
        }
        let mut args = Json::object();
        args.set_num("id", self.id as f64);
        args.set_str("code", Some(&code));
        self.req_login = Some(store::call(
            "provider_login_finish",
            args,
            0,
            cx.deliver(|s: &mut FormScreen, cx, req: Request| {
                s.req_login = None;
                s.finish_done(cx, req);
            }),
        ));
        cx.relayout();
    }

    fn test_done(&mut self, cx: &Cx, req: Request) {
        self.test_failed = !req.ok;
        if !req.ok {
            request_error_into(&mut self.test_result, &req);
            cx.relayout();
            return;
        }
        let result = req.result.unwrap_or_default();
        if let Some(probed) = result.get("probedModel").str_nonempty() {
            self.test_result = Some(format!("OK: no model list route, but a chat call as {probed} answered"));
            cx.relayout();
            return;
        }
        // The endpoint's own model list goes into the Models box, unsaved, so a bad list is one discard away.
        let models = result.get("models");
        let n = models.count();
        let joined = models.items().iter().filter_map(Json::str).collect::<Vec<_>>().join("\n");
        let now = if self.edits[F_MODELS].is_some() { self.field_now(F_MODELS) } else { String::new() };
        let same = now == joined;
        if !same && let Some(edit) = self.edits[F_MODELS] {
            set_edit_text(edit, &joined);
            self.lines[F_MODELS] = line_count(&joined);
            self.form_changed(cx);
        }
        let tail = if same { "; the Models tab already matches" } else { "; they are in the Models tab, save to keep them" };
        self.test_result = Some(format!("OK: the endpoint offers {n} model{}{tail}", if n == 1 { "" } else { "s" }));
        cx.relayout();
    }

    pub(crate) fn test_endpoint(&mut self, cx: &Cx) {
        if store::is_pending(&self.req_test) || !self.uses_token() || !store::supports("test_provider") {
            return;
        }
        let mut args = Json::object();
        args.set_str("binary", Some(&self.binary));
        args.set_str("baseUrl", Some(&self.field_now(F_BASE_URL)));
        args.set_str("apiKey", Some(&self.field_now(F_API_KEY)));
        args.set_str("defaultModel", Some(&self.field_now(F_DEFAULT_MODEL)));
        args.set("models", list_from_text(&self.field_now(F_MODELS)));
        // The saved row's id lets the server probe as the model it resolves for it.
        if self.id != 0 {
            args.set_num("id", self.id as f64);
        }
        self.test_result = Some("Testing\u{2026}".to_string());
        self.test_failed = false;
        self.req_test = Some(store::call(
            "test_provider",
            args,
            0,
            cx.deliver(|s: &mut FormScreen, cx, req: Request| {
                s.req_test = None;
                s.test_done(cx, req);
            }),
        ));
        cx.relayout();
    }
}
