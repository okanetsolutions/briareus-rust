//! Port of app/forge_site_overview.c: the site's Overview (what Forge says about it), and the Deploy script and
//! Environment tabs around their editors.

use super::internal::*;
use crate::doc::{ButtonSpec, ButtonStyle, Doc, ItemPaint};
use crate::theme::{DT_END_ELLIPSIS, DT_LEFT, DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK, FontId, px, theme};
use briareus_core::board::safe_web_url;
use briareus_core::json::Json;
use briareus_core::strutil::{format_g, icontains};

/// A field read as text whatever its type (C `field_text`).
pub fn field_text(j: &Json) -> Option<String> {
    if let Some(t) = j.str_nonempty() {
        return Some(t.to_string());
    }
    if let Some(n) = j.num().filter(|n| n.is_finite()) {
        return Some(if n == n.floor() { format!("{n:.0}") } else { format_g(n, 6) });
    }
    match j.bool_tristate() {
        1 => return Some("Yes".to_string()),
        0 => return Some("No".to_string()),
        _ => {}
    }
    if j.is_array() && j.count() > 0 {
        let parts: Vec<String> = j.items().iter().filter_map(field_text).collect();
        return (!parts.is_empty()).then(|| parts.join(", "));
    }
    None
}

/// Forge's snake_case name as words: "deployment_status" → "Deployment status", "php_version" → "PHP version"
/// (C `field_label`).
pub fn field_label(key: &str) -> String {
    const UPPER: [&str; 10] = ["url", "php", "ip", "ssl", "id", "ssh", "dns", "http", "https", "tls"];
    let mut out = String::new();
    let mut rest = key;
    while !rest.is_empty() {
        let n = rest.find('_').unwrap_or(rest.len());
        let word = &rest[..n];
        let caps = UPPER.iter().any(|u| u.eq_ignore_ascii_case(word));
        let first = out.is_empty();
        if !first {
            out.push(' ');
        }
        if caps {
            out.push_str(&word.to_ascii_uppercase());
        } else if first {
            let mut chars = word.chars();
            if let Some(c) = chars.next() {
                out.push(c.to_ascii_uppercase());
                out.push_str(chars.as_str());
            }
        } else {
            out.push_str(word);
        }
        rest = &rest[n..];
        if let Some(r) = rest.strip_prefix('_') {
            rest = r;
        }
    }
    out
}

/// A URL with the value of its `token` parameter hidden: Forge's deployment trigger URL deploys the site to whoever
/// has it (C `masked_url`).
pub fn masked_url(text: &str) -> String {
    let Some(t) = text.find("token=") else { return text.to_string() };
    let after = &text[t + 6..];
    let end = after.find(['&', '#']).unwrap_or(after.len());
    format!("{}token=\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}{}", &text[..t], &after[end..])
}

fn labeled(doc: &mut Doc, x: i32, w: i32, label: &str, j: &Json, mask: bool) {
    let Some(mut text) = field_text(j) else { return };
    if mask {
        text = masked_url(&text);
    }
    doc.space(px(5));
    doc.labeled(x, w, label, &text, theme().text);
}

/// A tick box with its text (C `CheckData` and `paint_check`).
fn check(doc: &mut Doc, x: i32, w: i32, text: &str, on: bool, action: i32) {
    let owned = text.to_string();
    let paint: ItemPaint = Box::new(move |doc, it, cv, rc| {
        let t = theme();
        let hovered = doc.item_hovered(it);
        let size = px(15);
        let top = rc.top + (rc.bottom - rc.top - size) / 2;
        let b = windows::Win32::Foundation::RECT { left: rc.left, top, right: rc.left + size, bottom: top + size };
        let border = if on { t.accent } else if hovered { t.accent_dim } else { t.line_strong };
        cv.fill_round_rect(&b, px(3), if on { t.accent } else { t.field }, border);
        if on {
            cv.draw_glyph('\u{E73E}', &b, FontId::IconSmall, t.on_accent);
        }
        let mut tr = windows::Win32::Foundation::RECT { left: b.right + px(8), ..*rc };
        cv.draw_text(&owned, &mut tr, FontId::Footnote, t.ink, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
    });
    let item = doc.custom(x, w, px(26), paint, action, 0);
    if let Some(it) = doc.item_mut(item) {
        it.text = Some(text.to_string());
        it.hand = true;
    }
}

impl SiteState {
    fn layout_status(&self, doc: &mut Doc, x: i32, w: i32, ed: usize) {
        if let Some(error) = &self.error[ed] {
            doc.notice_box(x, w, error);
            doc.space(px(10));
        }
        if let Some(notice) = &self.notice[ed] {
            doc.text(x, w, notice, FontId::Footnote, theme().ok, DT_WORDBREAK);
            doc.space(px(10));
        }
    }

    /// The site's address as a safe https URL (C `forge_site_site_url`).
    pub(crate) fn site_url(&self) -> Option<String> {
        let url = self.site.get("url").str()?;
        let out = if !safe_web_url(url) && !url.contains("://") { format!("https://{url}") } else { url.to_string() };
        safe_web_url(&out).then_some(out)
    }

    /// C `forge_site_layout_overview`.
    pub(crate) fn layout_overview(&self, doc: &mut Doc, x: i32, w: i32) {
        let t = theme();
        if let Some(error) = &self.site_error {
            doc.notice_box(x, w, error);
            doc.space(px(10));
        }
        let b = doc.box_begin(x, w, px(12), t.elevated, t.line, px(10));
        if let Some(it) = doc.item_mut(b) {
            it.hover_fill = false;
        }
        let (ix, iw) = (x + px(14), w - px(28));
        doc.text(ix, iw, "Site", FontId::CaptionSemibold, t.muted, DT_LEFT | DT_SINGLELINE);
        labeled(doc, ix, iw, "Domain", self.site.get("name"), false);
        labeled(doc, ix, iw, "Status", self.site.get("status"), false);
        labeled(doc, ix, iw, "URL", self.site.get("url"), false);
        labeled(doc, ix, iw, "Deployment", self.site.get("deployment_status"), false);
        labeled(doc, ix, iw, "Quick deploy", self.site.get("quick_deploy"), false);
        let repo = self.site.get("repository");
        if repo.is_object() {
            doc.space(px(14));
            doc.text(ix, iw, "Repository", FontId::CaptionSemibold, t.muted, DT_LEFT | DT_SINGLELINE);
            for (key, value) in repo.entries() {
                labeled(doc, ix, iw, &field_label(key), value, false);
            }
        }
        doc.box_end(b, px(12));
        // Everything else Forge says about the site, as Forge names it.
        const SHOWN: [&str; 7] = ["name", "status", "url", "deployment_status", "quick_deploy", "repository", "id"];
        doc.space(px(12));
        let b = doc.box_begin(x, w, px(12), t.elevated, t.line, px(10));
        if let Some(it) = doc.item_mut(b) {
            it.hover_fill = false;
        }
        doc.text(ix, iw, "Everything Forge reports", FontId::CaptionSemibold, t.muted, DT_LEFT | DT_SINGLELINE);
        labeled(doc, ix, iw, "Forge id", self.site.get("id"), false);
        for (key, value) in self.site.entries() {
            if SHOWN.contains(&key) || value.is_object() {
                continue;
            }
            labeled(doc, ix, iw, &field_label(key), value, icontains(key, "url"));
        }
        doc.box_end(b, px(12));
        if self.site_url().is_some() {
            doc.space(px(12));
            let b = ButtonSpec { glyph: '\u{E8A7}', text: "Open site".to_string(), style: ButtonStyle::Bordered, action: self.base + A_OPEN_SITE, arg: 0, enabled: true };
            doc.button_row(x, w, &[b]);
        }
        if crate::store::is_pending(&self.req_site) && self.site_error.is_none() {
            doc.space(px(8));
            doc.text(x, w, "Reading the site from Forge\u{2026}", FontId::Caption, t.muted, DT_LEFT);
        }
    }

    /// C `forge_site_layout_script`.
    pub(crate) fn layout_script(&mut self, doc: &mut Doc, x: i32, w: i32) {
        self.layout_status(doc, x, w, ED_SCRIPT);
        if !self.loaded[ED_SCRIPT] {
            if self.error[ED_SCRIPT].is_none() {
                doc.loading(x, w, Some("Reading the deploy script\u{2026}"));
            }
            return;
        }
        doc.text(
            x,
            w,
            "The commands Forge runs on each deployment of this site, from the site's directory. $FORGE_ variables such as $FORGE_SITE_BRANCH and $FORGE_PHP are set.",
            FontId::Footnote,
            theme().muted,
            DT_WORDBREAK,
        );
        doc.space(px(8));
        check(doc, x, w, "Run the script with the site's .env loaded", self.auto_source, self.base + A_AUTO_SOURCE);
        doc.space(px(8));
        self.layout_editor(doc, x, w, ED_SCRIPT);
    }

    /// C `forge_site_layout_env`.
    pub(crate) fn layout_env(&mut self, doc: &mut Doc, x: i32, w: i32) {
        self.layout_status(doc, x, w, ED_ENV);
        if !self.env_wanted {
            doc.space(px(24));
            doc.empty_state(
                x,
                w,
                '\u{E72E}',
                "The .env holds production secrets",
                Some("It is read from Forge only when you ask for it, and shown here in full."),
            );
            doc.space(px(12));
            let b = ButtonSpec { glyph: '\u{E7B3}', text: "Show .env".to_string(), style: ButtonStyle::Prominent, action: self.base + A_REVEAL, arg: 0, enabled: true };
            doc.button_row(x + px(8), w - px(8), &[b]);
            return;
        }
        if !self.loaded[ED_ENV] {
            if self.error[ED_ENV].is_none() {
                doc.loading(x, w, Some("Reading the .env\u{2026}"));
            }
            return;
        }
        // Once saved, the save's own note says what happens next.
        if self.notice[ED_ENV].is_none() {
            doc.text(
                x,
                w,
                "Saving replaces the whole file. Forge writes it to the server shortly after; it does not clear the config cache or restart queue workers.",
                FontId::Footnote,
                theme().muted,
                DT_WORDBREAK,
            );
            doc.space(px(8));
        }
        self.layout_editor(doc, x, w, ED_ENV);
    }
}
