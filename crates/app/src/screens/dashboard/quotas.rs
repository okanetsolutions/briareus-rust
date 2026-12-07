//! Port of app/screen_dashboard_quotas.c: each provider account's remaining usage, read apart from the ledger.

use super::internal::DashboardScreen;
use crate::doc::Doc;
use crate::screens::Cx;
use crate::store::{self, Request, with_store};
use crate::theme::{DT_LEFT, DT_WORDBREAK, FontId, format_event_time, px, theme};
use briareus_core::api::ApiClient;
use briareus_core::json::Json;
use briareus_core::models::board_date_parse;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Whether a request went out on the client the store holds now.
fn current_client(client: &Option<Arc<ApiClient>>) -> bool {
    with_store(|s| match (&s.client, client) {
        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
        _ => false,
    })
}

fn quotas_supported() -> bool {
    store::supports("settings_providers") && store::supports("provider_status")
}

impl DashboardScreen {
    // MARK: - Reading

    pub(crate) fn quotas_cancel(&mut self) {
        self.accounts_req = None;
        self.status_reqs.iter_mut().for_each(|r| *r = None);
    }

    fn quotas_busy(&self) -> bool {
        store::is_pending(&self.accounts_req) || self.status_reqs.iter().any(store::is_pending)
    }

    fn quotas_note_retry(&mut self, req: &Request) {
        let retry_after = req.error.as_ref().map_or(-1.0, |e| e.retry_after);
        if req.ok || retry_after <= 0.0 {
            return;
        }
        let until = Instant::now() + Duration::from_secs_f64(retry_after.min(1e9));
        if self.quota_retry_until.is_none_or(|u| until > u) {
            self.quota_retry_until = Some(until);
        }
    }

    fn quota_done(&mut self, cx: &Cx, index: usize, client: Option<Arc<ApiClient>>, req: Request) {
        self.status_reqs.get_mut(index).map(|r| r.take());
        if !current_client(&client) {
            return;
        }
        self.quotas_note_retry(&req);
        let status = req.result.as_ref().map(|r| r.get("status")).filter(|s| req.ok && s.is_object()).cloned();
        let error = status.is_none().then(|| req.error_or_unexpected());
        let Some(row) = self.accounts.as_mut().and_then(|a| a.at_mut(index)) else { return };
        match status {
            Some(status) => row.set("status", status),
            None => row.set_str("quotaError", error.as_deref()),
        }
        cx.relayout();
    }

    fn accounts_done(&mut self, cx: &Cx, client: Option<Arc<ApiClient>>, req: Request) {
        self.accounts_req = None;
        if !current_client(&client) {
            return;
        }
        self.quotas_note_retry(&req);
        let rows = req.result.as_ref().map(|r| r.get("providers")).filter(|r| req.ok && r.is_array()).cloned();
        match rows {
            None => self.accounts_error = Some(req.error_or_unexpected()),
            Some(rows) => {
                self.accounts_error = None;
                let n = rows.count();
                self.status_reqs = (0..n).map(|_| None).collect();
                for i in 0..n {
                    let id = rows.at(i).get("id").int_or(0);
                    if id <= 0 {
                        continue;
                    }
                    let mut args = Json::object();
                    args.set_num("id", id as f64);
                    if self.quota_fresh {
                        args.set_num("fresh", 1.0);
                    }
                    let client = with_store(|s| s.client.clone());
                    let done = cx.deliver(move |s: &mut DashboardScreen, cx: &Cx, req: Request| s.quota_done(cx, i, client, req));
                    self.status_reqs[i] = Some(store::call("provider_status", args, 60000, done));
                }
                self.accounts = Some(rows);
            }
        }
        cx.relayout();
    }

    pub(crate) fn quotas_load(&mut self, cx: &Cx, fresh: bool) {
        if !quotas_supported() {
            return;
        }
        if !fresh && (self.quotas_busy() || self.quota_retry_until.is_some_and(|u| Instant::now() < u)) {
            return;
        }
        if fresh {
            self.quotas_cancel();
        }
        self.quota_fresh = fresh;
        let client = with_store(|s| s.client.clone());
        let done = cx.deliver(move |s: &mut DashboardScreen, cx: &Cx, req: Request| s.accounts_done(cx, client, req));
        self.accounts_req = Some(store::call("settings_providers", Json::object(), 60000, done));
    }

    // MARK: - Tiles

    pub(crate) fn quotas_layout(&self, doc: &mut Doc, x: i32, w: i32) {
        let t = theme();
        let bx = doc.box_begin(x, w, px(12), t.raise, t.line, px(12));
        let (ix, iw) = (x + px(14), w - px(28));
        let cols: i32 = if iw >= px(1100) {
            4
        } else if iw >= px(800) {
            3
        } else if iw >= px(520) {
            2
        } else {
            1
        };
        let (mut row_top, mut row_bottom) = (0, 0);
        let flags = DT_LEFT | DT_WORDBREAK;
        doc.text(ix, iw, "Usage per account", FontId::Body, t.ink, flags);
        let independent = "Current account limits across all projects, independent of the spending filters.";
        doc.text(ix, iw, independent, FontId::Caption, t.muted, flags);
        doc.space(px(8));
        if !quotas_supported() {
            let note = "Account usage is unavailable on this server or with this device's permissions.";
            doc.text(ix, iw, note, FontId::Footnote, t.muted, flags);
        } else if let Some(error) = &self.accounts_error {
            doc.notice(ix, iw, error);
        } else if let Some(accounts) = &self.accounts {
            let n = accounts.count();
            if n == 0 {
                doc.text(ix, iw, "No provider accounts configured.", FontId::Footnote, t.muted, flags);
            }
            for i in 0..n {
                let col = (i % cols as usize) as i32;
                let cw = (iw - px(16) * (cols - 1)) / cols;
                let cx = ix + col * (cw + px(16));
                if col == 0 {
                    row_top = doc.y;
                    row_bottom = doc.y;
                }
                doc.y = row_top;
                let row = accounts.at(i);
                let status = row.get("status");
                let (auth, usage) = (status.get("auth"), status.get("usage"));
                let windows = usage.get("windows");
                let fallback = format!("Account #{}", row.get("id").int_or(0));
                let label = row.get("label").str_nonempty().unwrap_or(&fallback);
                let binary = row.get("binary").str_nonempty();
                let email = auth.get("email").str_nonempty();
                let name = auth.get("name").str_nonempty();
                let plan = auth.get("plan").str_nonempty();
                let title = format!(
                    "{label}{}{}",
                    binary.map_or(String::new(), |b| format!(" \u{B7} {b}")),
                    if row.get("active").bool_is(false) { " (disabled)" } else { "" }
                );
                doc.text(cx, cw, &title, FontId::Body, t.ink, flags);
                if email.is_some() || name.is_some() || plan.is_some() {
                    let who = email.or(name);
                    let detail = format!(
                        "{}{}{}",
                        who.unwrap_or(""),
                        if who.is_some() && plan.is_some() { " \u{B7} " } else { "" },
                        plan.unwrap_or("")
                    );
                    doc.text(cx, cw, &detail, FontId::Caption, t.muted, flags);
                }
                for window in windows.items() {
                    let label = window.get("label").str_nonempty().unwrap_or("Quota");
                    doc.space(px(6));
                    match quota_used(window) {
                        Some((used, right)) => doc.quota_bar(cx, cw, label.to_string(), right, used),
                        None => {
                            doc.text(cx, cw, &format!("{label}: Usage unavailable"), FontId::Caption, t.muted, flags);
                        }
                    }
                }
                if windows.count() == 0 {
                    let error = row.get("quotaError").str_nonempty().or_else(|| usage.get("error").str_nonempty());
                    let checking = self.status_reqs.get(i).is_some_and(store::is_pending);
                    let text = error.unwrap_or(if checking { "Checking usage..." } else { "Usage unavailable for this account." });
                    doc.text(cx, cw, text, FontId::Footnote, t.muted, flags);
                }
                row_bottom = row_bottom.max(doc.y);
                doc.y = row_bottom;
                if col == cols - 1 && i + 1 < n {
                    doc.space(px(12));
                }
            }
        } else {
            doc.text(ix, iw, "Loading account usage...", FontId::Footnote, t.muted, flags);
        }
        doc.box_end(bx, px(12));
        doc.space(px(12));
    }
}

/// A window's share used, clamped to 0-100, and what its bar says on the right, as the Mac app words it ("25% used \u{B7}
/// resets 2:13 PM"); `None` when the server sent no usable percentage.
fn quota_used(window: &Json) -> Option<(f64, String)> {
    let used = window.get("usedPct").num().filter(|u| u.is_finite())?.clamp(0.0, 100.0);
    let reset = window.get("resetsAt").str().and_then(board_date_parse).map(format_event_time);
    let right = match reset {
        Some(reset) => format!("{used:.0}% used \u{B7} resets {reset}"),
        None => format!("{used:.0}% used"),
    };
    Some((used, right))
}
