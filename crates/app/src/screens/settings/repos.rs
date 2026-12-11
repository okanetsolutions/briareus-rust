//! Port of app/screen_settings_repos.c: the Projects tick list of the Forge and GitHub account forms.

use super::internal::ReposMatch;
use super::settings_project_rows;
use crate::canvas::Canvas;
use crate::doc::{Doc, Item, ItemPaint};
use crate::theme::{DT_END_ELLIPSIS, DT_LEFT, DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK, FontId, px, theme};
use briareus_core::json::Json;
use windows::Win32::Foundation::RECT;

/// One project's tick box (C `ForgeCheck`).
#[derive(Clone, Debug, Default)]
pub struct ForgeCheck {
    pub text: String,
    pub on: bool,
    pub gone: bool,
    pub enabled: bool,
}

fn repos_match(a: Option<&str>, b: Option<&str>, m: ReposMatch) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => match m {
            ReposMatch::IgnoreCase => a.eq_ignore_ascii_case(b),
            ReposMatch::Exact => a == b,
        },
        (None, None) => true,
        _ => false,
    }
}

fn repos_has(repos: &Json, repo: Option<&str>, m: ReposMatch) -> bool {
    repos.items().iter().any(|r| repos_match(r.str(), repo, m))
}

/// Whether two project lists hold the same projects, in any order.
pub fn repos_same(a: &Json, b: &Json, m: ReposMatch) -> bool {
    a.count() == b.count() && a.items().iter().all(|r| repos_has(b, r.str(), m))
}

/// What the Projects list offers: every project, then any ticked one that is no longer a project (the server refuses
/// it on save, so it stays visible to be unticked).
pub fn repos_choices(repos: &Json, m: ReposMatch) -> Json {
    let mut out = Json::array();
    let rows = settings_project_rows().unwrap_or_default();
    for row in rows.items() {
        if let Some(repo) = row.get("repo").str_nonempty()
            && !repos_has(&out, Some(repo), m)
        {
            out.push(Json::string(repo));
        }
    }
    for r in repos.items() {
        if let Some(repo) = r.str()
            && !repos_has(&out, Some(repo), m)
        {
            out.push(Json::string(repo));
        }
    }
    out
}

pub(super) fn paint_forge_check(d: &ForgeCheck, doc: &Doc, it: &Item, cv: &mut Canvas, rc: &RECT) {
    let t = theme();
    let hovered = d.enabled && doc.item_hovered(it);
    let size = px(15);
    let top = rc.top + (rc.bottom - rc.top - size) / 2;
    let b = RECT { left: rc.left, top, right: rc.left + size, bottom: top + size };
    let border = if d.on { t.accent } else if hovered { t.accent_dim } else { t.line_strong };
    cv.fill_round_rect(&b, px(3), if d.on { t.accent } else { t.field }, border);
    if d.on {
        cv.draw_glyph('\u{E73E}', &b, FontId::IconSmall, t.on_accent);
    }
    let mut tr = RECT { left: b.right + px(8), ..*rc };
    cv.draw_text(&d.text, &mut tr, FontId::Footnote, if d.gone || !d.enabled { t.muted } else { t.ink }, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
}

/// The projects the account is available to, one tick box each, as the web form's multiple select. A tick is
/// `action` with its index among [`repos_choices`]; 0 shows them read-only.
pub fn repos_layout(doc: &mut Doc, x: i32, w: i32, repos: &Json, action: i32, hint: Option<&str>, m: ReposMatch) {
    let t = theme();
    doc.field_label(x, w, "Projects", t.ink, hint);
    doc.space(px(6));
    let choices = repos_choices(repos, m);
    let rows = settings_project_rows().unwrap_or_default();
    for (i, choice) in choices.items().iter().enumerate() {
        let repo = choice.str().unwrap_or("");
        let listed = rows.items().iter().any(|r| repos_match(r.get("repo").str(), Some(repo), m));
        let d = ForgeCheck {
            on: repos_has(repos, Some(repo), m),
            gone: !listed,
            enabled: action != 0,
            text: if listed { repo.to_string() } else { format!("{repo} (not a project)") },
        };
        let painted = d.clone();
        let paint: ItemPaint = Box::new(move |doc, it, cv, rc| paint_forge_check(&painted, doc, it, cv, rc));
        let item = doc.custom(x, w, px(28), paint, action, i as isize);
        if let Some(it) = doc.item_mut(item) {
            it.text = Some(d.text.clone());
            it.hand = action != 0;
            it.data = Some(Box::new(d));
        }
    }
    if choices.count() == 0 {
        doc.text(x, w, "No projects yet. Add one under Projects first.", FontId::Footnote, t.muted, DT_LEFT | DT_WORDBREAK);
    }
    doc.space(px(14));
}

/// Ticks or unticks choice `index` of [`repos_choices`]; false when there is no such choice.
pub fn repos_toggle(repos: &mut Json, index: usize, m: ReposMatch) -> bool {
    let choices = repos_choices(repos, m);
    let Some(repo) = choices.at(index).str().map(str::to_string) else { return false };
    let mut next = Json::array();
    for r in repos.items() {
        if let Some(r) = r.str()
            && !repos_match(Some(r), Some(&repo), m)
        {
            next.push(Json::string(r));
        }
    }
    if !repos_has(repos, Some(&repo), m) {
        next.push(Json::string(repo));
    }
    *repos = next;
    true
}
