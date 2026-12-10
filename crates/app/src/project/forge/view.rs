//! Port of app/project_forge_view.c: the Forge tab's layout, the servers down the left and the server on show (or the
//! site open) on the right.

use super::internal::*;
use super::{offered, site_address};
use crate::canvas::text_width;
use crate::doc::{BadgeSpec, ButtonSpec, ButtonStyle, Doc, Paint};
use crate::screens::Cx;
use crate::theme::{Color, DT_END_ELLIPSIS, DT_LEFT, DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK, FontId, px, theme};
use briareus_core::board::safe_web_url;
use briareus_core::json::Json;
use windows::Win32::Foundation::RECT;

/// What a server's row paints.
struct ServerRow {
    name: String,
    detail: String,
    ready: bool,
    selected: bool,
}

fn paint_server(d: &ServerRow, hovered: bool, cv: &mut crate::canvas::Canvas, rc: &RECT) {
    let t = theme();
    if d.selected || hovered {
        cv.fill_round_rect(rc, px(6), t.raise, if d.selected { t.line } else { t.raise });
    }
    if d.selected {
        let bar = RECT { left: rc.left, top: rc.top + px(8), right: rc.left + px(3), bottom: rc.bottom - px(8) };
        cv.fill_rect(&bar, t.accent);
    }
    let x = rc.left + px(8);
    let top = rc.top + px(5);
    let icon = RECT { left: x, top: rc.top, right: x + px(20), bottom: rc.bottom };
    cv.draw_glyph('\u{E753}', &icon, FontId::IconSmall, if d.selected { t.accent } else { t.secondary });
    let mut right = rc.right - px(10);
    cv.draw_status_dot(right - px(4), (rc.top + rc.bottom) / 2, if d.ready { "idle" } else { "waiting" });
    right -= px(16);
    let tx = icon.right + px(6);
    let mut r = RECT { left: tx, top, right, bottom: top + px(20) };
    let font = if d.selected { FontId::SubheadlineSemibold } else { FontId::Subheadline };
    cv.draw_text(&d.name, &mut r, font, t.ink, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
    let mut sub = RECT { left: tx, top: top + px(20), right, bottom: top + px(36) };
    cv.draw_text(&d.detail, &mut sub, FontId::Caption2, t.muted, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
}

/// "a · b · c" from the parts that are set.
fn joined(parts: &[Option<&str>]) -> String {
    parts.iter().flatten().filter(|p| !p.is_empty()).copied().collect::<Vec<_>>().join(" \u{B7} ")
}

/// A server's address, provider and region (C `project_forge_server_detail`).
pub(crate) fn server_detail(server: &Json) -> String {
    joined(&[server.get("ip_address").str(), server.get("provider").str(), server.get("region").str()])
}

fn ends_with_ignore_case(s: &[u8], suffix: &[u8]) -> bool {
    s.len() >= suffix.len() && s[s.len() - suffix.len()..].eq_ignore_ascii_case(suffix)
}

/// Whether a site deploys this project: its repository names `owner/name`.
pub(crate) fn site_is_project(site: &Json, repo: &str) -> bool {
    let r = site.get("repository");
    let names = [r.get("url").str(), r.get("name").str(), r.get("repository").str(), r.str()];
    let repo = repo.as_bytes();
    names.into_iter().flatten().filter(|n| !n.is_empty()).any(|name| {
        // owner/name, as the end of a URL or of git@host:owner/name(.git).
        let mut s = name.as_bytes();
        if s.len() > 4 && ends_with_ignore_case(s, b".git") {
            s = &s[..s.len() - 4];
        }
        let n = s.len();
        let rn = repo.len();
        n >= rn && ends_with_ignore_case(s, repo) && (n == rn || s[n - rn - 1] == b'/' || s[n - rn - 1] == b':')
    })
}

/// A site's state as a badge colour: installed green, failing red, under way blue.
pub(crate) fn state_color(state: &str) -> Color {
    let t = theme();
    if state.is_empty() {
        return t.muted;
    }
    let lower = state.to_ascii_lowercase();
    if lower.contains("fail") || lower.contains("error") {
        return t.danger;
    }
    if ["installed", "deployed", "finished", "success"].contains(&lower.as_str()) {
        return t.ok;
    }
    if lower.contains("ing") || lower == "queued" || lower == "pending" {
        return t.accent;
    }
    t.muted
}

/// A field read as text whatever its type: a string, a number or a boolean.
pub(crate) fn field_text(v: &Json) -> Option<String> {
    if let Some(s) = v.str_nonempty() {
        return Some(s.to_string());
    }
    if let Some(n) = v.num().filter(|n| n.is_finite()) {
        return Some(if n == n.floor() { format!("{n:.0}") } else { format!("{n}") });
    }
    match v.bool_tristate() {
        b if b >= 0 => Some(if b != 0 { "Yes" } else { "No" }.to_string()),
        _ => None,
    }
}

fn labeled_field(doc: &mut Doc, x: i32, w: i32, label: &str, v: &Json) {
    let Some(text) = field_text(v) else { return };
    doc.space(px(4));
    doc.labeled(x, w, label, &text, theme().text);
}

impl ProjectForge {
    /// The servers down the left, grouped by account when the project has more than one.
    fn layout_list(&self, doc: &mut Doc, x: i32, w: i32) {
        let t = theme();
        if let Some(error) = &self.error {
            doc.notice(x, w, error);
            doc.space(px(8));
        }
        let grouped = self.accounts.len() > 1;
        let mut account = -1.0;
        for (i, row) in self.servers.iter().enumerate() {
            let a = row.get("_account").num_or(0.0);
            if grouped && a != account {
                doc.section(x + px(6), w - px(12), row.get("_accountLabel").str().unwrap_or(""));
                account = a;
            }
            let d = ServerRow {
                name: row.get("name").str_nonempty().unwrap_or("Forge server").to_string(),
                detail: server_detail(row),
                ready: !row.get("is_ready").bool_is(false),
                selected: self.selected.as_deref() == Some(server_key(row).as_str()),
            };
            doc.custom(x, w, px(46), Box::new(move |doc, it, cv, rc| paint_server(&d, doc.item_hovered(it), cv, rc)), self.base + A_SERVER, i as isize);
            doc.space(px(2));
        }
        if !self.loaded {
            doc.loading(x, w, Some("Loading Forge servers\u{2026}"));
            return;
        }
        if self.accounts.is_empty() && self.error.is_none() {
            doc.text(
                x + px(6),
                w - px(12),
                "No Forge account is available to this project. Add one, or this project to one, under \u{2699} Settings \u{2192} Forge accounts.",
                FontId::Footnote,
                t.muted,
                DT_WORDBREAK,
            );
        } else if self.servers.is_empty() && self.error.is_none() {
            doc.text(x + px(6), w - px(12), "This project's Forge accounts have no servers.", FontId::Footnote, t.muted, DT_WORDBREAK);
        }
    }

    /// One site: its domain and state, then what Forge says about it, and Open site.
    fn layout_site(&self, doc: &mut Doc, x: i32, w: i32, site: &Json, index: usize) {
        let t = theme();
        let mine = site_is_project(site, &self.repo);
        let bx = doc.box_begin(x, w, px(12), t.elevated, if mine { t.accent } else { t.line }, px(10));
        let ix = x + px(14);
        let iw = w - px(28);
        let name = site.get("name").str_nonempty().unwrap_or("Forge site");
        doc.text(ix, iw, name, FontId::Headline, t.ink, DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS);
        doc.space(px(6));
        let mut badges = Vec::new();
        if let Some(state) = site.get("status").str_nonempty() {
            badges.push(BadgeSpec { glyph: '\0', text: state.to_string(), color: state_color(state), chip: true });
        }
        if let Some(deploy) = site.get("deployment_status").str_nonempty() {
            badges.push(BadgeSpec { glyph: '\u{E895}', text: format!("Deployment {deploy}"), color: state_color(deploy), chip: false });
        }
        if site.get("quick_deploy").bool_is(true) {
            badges.push(BadgeSpec { glyph: '\u{E945}', text: "Quick deploy".to_string(), color: t.ok, chip: false });
        }
        if mine {
            badges.push(BadgeSpec { glyph: '\u{E8F1}', text: "This project".to_string(), color: t.accent, chip: false });
        }
        if !badges.is_empty() {
            doc.badges(ix, iw, &badges, t.elevated);
            doc.space(px(4));
        }
        let repo = site.get("repository");
        labeled_field(doc, ix, iw, "URL", site.get("url"));
        if repo.is_object() {
            let name_v = if repo.get("url").str_nonempty().is_some() { repo.get("url") } else { repo.get("name") };
            labeled_field(doc, ix, iw, "Repository", name_v);
            labeled_field(doc, ix, iw, "Branch", repo.get("branch"));
            labeled_field(doc, ix, iw, "Provider", repo.get("provider"));
        } else {
            labeled_field(doc, ix, iw, "Repository", repo);
        }
        labeled_field(doc, ix, iw, "PHP", site.get("php_version"));
        labeled_field(doc, ix, iw, "App type", site.get("app_type"));
        labeled_field(doc, ix, iw, "Web directory", site.get("web_directory"));
        labeled_field(doc, ix, iw, "Forge id", site.get("id"));
        // The card opens the site's page; Open site opens the site itself.
        let mut buttons = vec![ButtonSpec {
            glyph: '\u{E70F}',
            text: "Deploy script & .env \u{203A}".to_string(),
            style: ButtonStyle::Prominent,
            action: self.base + A_SITE_PAGE,
            arg: index as isize,
            enabled: true,
        }];
        if site.get("url").str().is_some_and(|url| safe_web_url(&site_address(url))) {
            buttons.push(ButtonSpec {
                glyph: '\u{E8A7}',
                text: "Open site".to_string(),
                style: ButtonStyle::Bordered,
                action: self.base + A_OPEN_SITE,
                arg: index as isize,
                enabled: true,
            });
        }
        doc.space(px(10));
        doc.button_row(ix, iw, &buttons);
        doc.box_end(bx, px(12));
        doc.box_action(bx, self.base + A_SITE_PAGE, index as isize);
    }

    /// The server on show and its sites, the project's first.
    fn layout_server(&mut self, cx: &Cx, doc: &mut Doc, x: i32, w: i32) {
        let t = theme();
        let server = self.selected_server().cloned();
        // A site open takes the column, under a way back to the server's sites.
        if let (Some(site), Some(server)) = (&mut self.site, &server) {
            let name = server.get("name").str_nonempty().unwrap_or("this server");
            let back = format!("\u{2039} All sites on {name}");
            let bw = text_width(&back, FontId::Footnote) + px(4);
            let br = RECT { left: x, top: doc.y, right: x + bw, bottom: doc.y + px(22) };
            let bi = doc.text_at(&br, &back, FontId::Footnote, t.accent, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
            if let Some(it) = doc.item_mut(bi) {
                it.action = self.base + A_BACK;
                it.hand = true;
            }
            doc.y = br.bottom + px(8);
            site.layout(cx, doc, x, w);
            return;
        }
        // A wide pane would spread each label and its value apart; the column stops at a reading width.
        let w = w.min(px(820));
        let Some(server) = server else {
            if self.loaded && !self.servers.is_empty() {
                doc.empty_state(x, w, '\u{E753}', "No server picked", Some("Click a server on the left to see its Forge sites."));
            }
            return;
        };
        let name = server.get("name").str_nonempty().unwrap_or("Forge server");
        doc.text(x, w, name, FontId::Title3, t.ink, DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS);
        doc.space(px(4));
        let php = field_text(server.get("php_version")).map(|v| format!("PHP {v}"));
        let ubuntu = field_text(server.get("ubuntu_version")).map(|v| format!("Ubuntu {v}"));
        let line = joined(&[
            server.get("ip_address").str(),
            server.get("provider").str(),
            server.get("region").str(),
            php.as_deref(),
            ubuntu.as_deref(),
            server.get("database_type").str(),
            server.get("_accountLabel").str(),
        ]);
        doc.text(x, w, &line, FontId::Footnote, t.muted, DT_WORDBREAK);
        if server.get("is_ready").bool_is(false) {
            doc.space(px(4));
            doc.text(x, w, "Forge is still provisioning this server.", FontId::Footnote, t.warn, DT_WORDBREAK);
        }
        doc.space(px(14));
        if let Some(error) = &self.sites_error {
            doc.notice(x, w, error);
            doc.space(px(8));
        }
        let Some(sites) = self.selected_sites() else {
            if self.sites_error.is_none() {
                doc.loading(x, w, Some("Loading sites\u{2026}"));
            }
            return;
        };
        let n = sites.len();
        let title = format!("{n} site{}", if n == 1 { "" } else { "s" });
        doc.text(x, w, &title, FontId::CaptionSemibold, t.muted, DT_LEFT | DT_SINGLELINE);
        doc.space(px(8));
        if sites.is_empty() {
            doc.text(x, w, "No sites on this server.", FontId::Footnote, t.muted, DT_LEFT);
            return;
        }
        // The project's own sites first, then the rest in Forge's order.
        for pass in 0..2 {
            for (i, site) in sites.iter().enumerate() {
                if site_is_project(site, &self.repo) != (pass == 0) {
                    continue;
                }
                self.layout_site(doc, x, w, site, i);
                doc.space(px(10));
            }
        }
    }

    /// C `project_forge_layout`.
    pub(crate) fn layout_tab(&mut self, cx: &Cx, doc: &mut Doc, w: i32) {
        let t = theme();
        if !offered() {
            doc.text(
                0,
                w,
                "The Forge servers are read with the Forge accounts in Settings, which needs an Admin token. Ask an admin to issue one on the server with npm run create-token -- --label Desktop --permission admin, then connect with it.",
                FontId::Footnote,
                t.muted,
                DT_WORDBREAK,
            );
            return;
        }
        self.load(cx);
        let top = doc.y;
        // The view's height (C `top + (view.bottom - view.top) - top - px(14)`); a tab without a pane is 240 tall.
        let view_h = cx.pane().map_or(0, |pane| {
            let view = pane.content_rect();
            view.bottom - view.top
        });
        let bottom = (view_h - px(14)).max(top + px(240));
        let lw = px(LIST_W).min(w / 3);
        self.layout_list(doc, 0, lw);
        let list_bottom = doc.y;
        let rule = RECT { left: lw + px(8), top, right: lw + px(9), bottom };
        doc.add(&rule, Paint::Custom(Box::new(|_, _, cv, rc| cv.fill_rect(rc, theme().line))));
        let rx = lw + px(18);
        let rw = w - rx;
        doc.y = top;
        self.layout_server(cx, doc, rx, rw);
        doc.y = list_bottom.max(doc.y).max(bottom);
    }
}
