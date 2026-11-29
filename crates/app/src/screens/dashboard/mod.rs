//! Port of app/screen_dashboard*.c: the 📊 Dashboard, every project's spend over a window from the usage ledger
//! (`GET /usage/all`), with the account quotas beside it. See `internal.rs` for what the page shows.
//!
//! screen_dashboard.c is this file; screen_dashboard_breakdown.c, _charts.c, _filters.c, _quotas.c and _tables.c are
//! the submodules of the same names, and screen_dashboard_internal.h is `internal`.

mod breakdown;
mod charts;
mod filters;
pub(crate) mod internal;
mod quotas;
mod tables;

pub use internal::DashboardScreen;

use super::{Cx, HeaderButton, HeaderInfo, Screen, ScreenFlags, ScreenKind, ScreenRef};
use crate::app;
use crate::doc::{ButtonSpec, ButtonStyle, Doc};
use crate::store::{self, Request, with_store};
use crate::theme::{DT_CENTER, DT_LEFT, DT_SINGLELINE, DT_WORDBREAK, FontId, px, theme};
use breakdown::{
    cost_note, cost_or_dash, count_of, duration_or_dash, insights, num, option_key, plural, tiles, tokens_text, window_name,
};
use briareus_core::json::Json;
use briareus_core::models::Session;
use briareus_core::usage::{usage_query_cache_key, usage_window_args, usage_window_label};
use charts::chart;
use internal::{
    ACT_CLEAR, ACT_FILTER, ACT_OPEN_SESSION, ACT_PERIOD, ACT_REFRESH, ACT_ROW, FilterId, ROW_STRIDE, TIMER_POLL,
    cache_store, cache_value, preference,
};
use windows::Win32::Foundation::POINT;

pub const KIND: ScreenKind = ScreenKind::Dashboard;

/// The conversation of a top session.
// TODO(wave3): screens::conversation (C `conversation_screen_new(&ses)`); the placeholder until it is ported.
fn conversation_screen_new(_session: &Session) -> ScreenRef {
    super::conversation::new()
}

impl DashboardScreen {
    fn usage_done(&mut self, cx: &Cx, mut req: Request) {
        self.req = None;
        match req.result.take().filter(|r| req.ok && r.is_object()) {
            Some(result) => {
                if result.get("options").is_object() {
                    self.options = Some(result.get("options").clone());
                }
                if let Some(key) = usage_query_cache_key(&req.args) {
                    cache_store(&result, key);
                }
                self.data = Some(result);
                self.data_key = Some(req.args.serialize(true));
                self.error = None;
            }
            None => self.error = Some(req.error_or_unexpected()),
        }
        let retry_after = req.error.as_ref().map_or(-1.0, |e| e.retry_after);
        self.poller.finished(!req.ok, retry_after);
        cx.relayout();
        cx.header_changed();
    }

    fn load(&mut self, cx: &Cx) {
        self.req = None;
        if !store::supports("usage_all") {
            return;
        }
        let done = cx.deliver(|s: &mut DashboardScreen, cx: &Cx, req: Request| s.usage_done(cx, req));
        self.req = Some(store::call("usage_all", self.query_args(), 60000, done));
    }

    /// A new window or pick: straight to the loader, so the page never reads as the old pick's, and ask again.
    pub(crate) fn repick(&mut self, cx: &Cx) {
        self.error = None;
        cx.relayout();
        cx.header_changed();
        self.load(cx);
    }

    fn restore(&mut self) {
        let args = usage_window_args(&self.window);
        let Some(key) = usage_query_cache_key(&args) else { return };
        let Some(saved) = cache_value(key).filter(Json::is_object) else { return };
        if saved.get("options").is_object() {
            self.options = Some(saved.get("options").clone());
        }
        self.data = Some(saved);
        self.data_key = Some(self.query_key());
    }

    fn open_top_session(&self, cx: &Cx, index: usize) {
        let Some(u) = self.shown() else { return };
        let r = u.get("topSessions").at(index);
        let Some(id) = r.get("key").str_nonempty() else { return };
        // The ledger knows the id, title and project; the conversation reads the rest itself.
        let mut raw = Json::object();
        raw.set("id", id);
        raw.set("status", "idle");
        raw.set_str("repo", r.get("repo").str());
        if let Some(label) = r.get("label").str_nonempty().filter(|l| *l != id) {
            raw.set("title", label);
        }
        if let Some(session) = Session::parse(&raw) {
            app::push_from(cx.screen(), conversation_screen_new(&session));
        }
    }

    fn row_action(&mut self, cx: &Cx, arg: isize) {
        let Some(u) = self.shown() else { return };
        let Some(f) = FilterId::from_index(arg / ROW_STRIDE) else { return };
        let i = (arg % ROW_STRIDE) as usize;
        let list = match f {
            FilterId::Project => "projects",
            FilterId::Activity => "activities",
            FilterId::Provider => "providers",
            _ => "models",
        };
        let r = u.get(list).at(i);
        if r.is_null() {
            return;
        }
        let key = match f {
            FilterId::Activity => r.get("activity").str_nonempty(),
            FilterId::Provider => r.get("provider").str_nonempty(),
            _ => Some(option_key(r)),
        };
        let key = key.unwrap_or("unknown").to_string();
        self.pick_only(f, &key);
        self.repick(cx);
    }

    fn unsupported(&self, doc: &mut Doc, x: i32, w: i32) {
        let (listed, permission) = with_store(|s| {
            let listed = s.routes.iter().any(|r| r.path == "/usage/all" || r.path == "usage/all");
            let permission = if s.has_device && !s.device.permission.is_empty() { s.device.permission.clone() } else { "unknown".into() };
            (listed, permission)
        });
        let why = if listed {
            format!(
                "The dashboard reads every project's spend, which needs an Admin token, and this device's token is {permission}. Create an Admin token on the web dashboard under Settings \u{2192} Devices and clients and connect with it."
            )
        } else {
            "This server does not offer the usage ledger (GET /usage/all) on its client API. Update the server to see the dashboard here.".to_string()
        };
        doc.text(x, w, &why, FontId::Footnote, theme().muted, DT_LEFT | DT_WORDBREAK);
        doc.space(px(12));
    }
}

impl Screen for DashboardScreen {
    fn flags(&self) -> ScreenFlags {
        ScreenFlags { detachable: true, ..Default::default() }
    }

    fn destroy(&mut self, _cx: &Cx) {
        self.poller.stop();
        self.req = None;
        self.quotas_cancel();
    }

    fn layout(&mut self, _cx: &Cx, doc: &mut Doc) {
        let t = theme();
        let (x, w) = (0, doc.width);
        doc.space(px(14));
        if !store::supports("usage_all") {
            self.unsupported(doc, x, w);
            return;
        }
        // The pickers, as the dashboard's selects, and Clear filters.
        let mut buttons: Vec<ButtonSpec> = FilterId::ALL
            .iter()
            .map(|&f| ButtonSpec {
                glyph: '\0',
                text: self.filter_button_text(f),
                style: ButtonStyle::Bordered,
                action: ACT_FILTER,
                arg: f.index() as isize,
                enabled: self.options.is_some(),
            })
            .collect();
        buttons.push(ButtonSpec {
            glyph: '\0',
            text: "Clear filters".into(),
            style: ButtonStyle::Bordered,
            action: ACT_CLEAR,
            arg: 0,
            enabled: self.any_pick(),
        });
        doc.button_row(x, w, &buttons);
        doc.space(px(14));

        self.quotas_layout(doc, x, w);
        let u = self.shown();
        match (&self.error, u) {
            (Some(error), None) => {
                doc.notice_box(x, w, error);
                doc.space(px(12));
                return;
            }
            (None, None) => {
                doc.text(x, w, "Loading the usage ledger\u{2026}", FontId::Footnote, t.muted, DT_CENTER | DT_SINGLELINE);
                doc.space(px(12));
                return;
            }
            (Some(error), Some(_)) => {
                doc.notice(x, w, error);
                doc.space(px(10));
            }
            (None, Some(_)) => {}
        }
        let Some(u) = u else { return };
        if count_of(u, "turns") == 0 {
            // An empty window still lists the projects, at zero: "which projects ran nothing?" is the question left.
            let over = window_name(u, &self.window);
            let line = format!("No usage recorded in {over}{}.", if self.any_pick() { " for these filters" } else { "" });
            doc.space(px(18));
            doc.text(x, w, &line, FontId::Footnote, t.muted, DT_CENTER | DT_WORDBREAK);
            doc.space(px(18));
            insights(doc, x, w, u);
            self.project_card(doc, x, w, u);
            doc.space(px(16));
            return;
        }
        const LABELS: [&str; 4] = ["Cost", "Tokens", "Sessions", "Agent time"];
        let turns = count_of(u, "turns");
        let values = [
            cost_or_dash(u),
            tokens_text(num(u, "totalTokens")),
            count_of(u, "sessions").to_string(),
            duration_or_dash(num(u, "durationMs")),
        ];
        let subs = [
            cost_note(u),
            format!("{} in \u{B7} {} out", tokens_text(num(u, "inputTokens")), tokens_text(num(u, "outputTokens"))),
            format!("{turns} turn{}", plural(turns)),
            "summed over every turn".to_string(),
        ];
        tiles(doc, x, w, &LABELS, &values, &subs);
        let month = u.get("unit").str() == Some("month");
        chart(doc, x, w, u, 0, "totalTokens", if month { "Tokens per month" } else { "Tokens per day" });
        insights(doc, x, w, u);
        self.project_card(doc, x, w, u);
        self.simple_card(doc, x, w, u, FilterId::Activity);
        self.simple_card(doc, x, w, u, FilterId::Provider);
        self.simple_card(doc, x, w, u, FilterId::Model);
        doc.space(px(16));
    }

    fn header(&mut self, _cx: &Cx, info: &mut HeaderInfo) {
        info.title = "\u{1F4CA} Dashboard".to_string();
        if let Some(u) = self.shown() {
            // A filter is said in the subtitle as well as in its picker: these totals are a slice, and this line says
            // which.
            let mut sub = window_name(u, &self.window);
            let mut picked = false;
            for f in FilterId::ALL {
                if self.picks[f.index()].is_empty() {
                    continue;
                }
                sub.push_str(&format!(" \u{B7} only {}", self.picks_label(f)));
                picked = true;
            }
            if !picked {
                let projects = u.get("projects");
                let active = projects.items().iter().filter(|p| count_of(p, "turns") != 0).count() as i32;
                sub.push_str(&format!(" \u{B7} {active} project{} with usage", plural(active)));
            }
            let turns = count_of(u, "turns");
            sub.push_str(&format!(" \u{B7} {turns} turn{}", plural(turns)));
            info.subtitle = sub;
        }
        if !store::supports("usage_all") {
            return;
        }
        info.buttons.push(HeaderButton {
            glyph: '\u{E787}',
            action: ACT_PERIOD,
            enabled: true,
            tip: Some("The window every number on this page is over".into()),
            label: format!("{} \u{25BE}", usage_window_label(&self.window)),
            ..Default::default()
        });
        info.buttons.push(HeaderButton {
            glyph: '\u{E72C}',
            action: ACT_REFRESH,
            enabled: !store::is_pending(&self.req),
            tip: Some("Read the usage ledger again".into()),
            ..Default::default()
        });
    }

    fn action(&mut self, cx: &Cx, action: i32, arg: isize, pt: POINT) {
        match action {
            ACT_PERIOD => self.pick_period(cx, pt),
            ACT_REFRESH => self.refresh(cx),
            ACT_FILTER => {
                if let Some(f) = FilterId::from_index(arg) {
                    self.pick_filter(cx, f, pt);
                }
            }
            ACT_CLEAR => {
                for f in FilterId::ALL {
                    self.picks_clear(f);
                }
                self.repick(cx);
            }
            ACT_OPEN_SESSION => self.open_top_session(cx, arg as usize),
            ACT_ROW => self.row_action(cx, arg),
            _ => {}
        }
    }

    fn timer(&mut self, cx: &Cx, id: usize) {
        if !self.poller.fired(id) {
            return;
        }
        self.quotas_load(cx, false);
        if store::is_pending(&self.req) {
            self.poller.finished(false, -1.0);
        } else {
            self.load(cx);
        }
    }

    fn visible(&mut self, cx: &Cx, shown: bool) {
        if shown {
            if let Some(pane) = cx.pane() {
                self.poller.start(&pane, TIMER_POLL, 60000);
            }
        } else {
            self.poller.stop();
            self.req = None;
            self.quotas_cancel();
        }
    }

    fn refresh(&mut self, cx: &Cx) {
        self.load(cx);
        self.quotas_load(cx, true);
        cx.header_changed();
    }

    fn activated(&mut self, cx: &Cx, active: bool) {
        if active && let Some(pane) = cx.pane() {
            self.poller.start(&pane, TIMER_POLL, 60000);
        }
    }
}

/// The 📊 Dashboard (C `dashboard_screen_new`): the window last picked while the app runs, and its saved payload.
pub fn new() -> ScreenRef {
    let mut s = DashboardScreen { window: preference(), ..Default::default() };
    s.restore();
    ScreenRef::new(Some("dashboard"), s)
}
