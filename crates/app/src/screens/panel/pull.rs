//! Port of app/screen_panel_pull.c: the panel's pull request section, with its commits and reviews.

use super::internal::{ACT_COMMITS, ACT_COMMIT_URL, ACT_OPEN_PR, ACT_VIEW_PR, PanelScreen};
use crate::canvas::text_width;
use crate::doc::{BadgeSpec, ButtonStyle, Doc};
use crate::theme::{DT_END_ELLIPSIS, DT_LEFT, DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK, FontId, px, theme};
use briareus_core::board::safe_web_url;
use windows::Win32::Foundation::RECT;

/// `text-[12px] tracking-wide text-muted`, the panel's section labels; the folding ones carry ▸/▾.
fn section_label(doc: &mut Doc, w: i32, text: &str, fold_action: i32, open: bool) {
    doc.space(px(10));
    doc.rule(0, w);
    doc.space(px(10));
    let label = if fold_action != 0 {
        format!("{} {text}", if open { '\u{25BE}' } else { '\u{25B8}' })
    } else {
        text.to_string()
    };
    let i = doc.text(0, w, &label, FontId::Caption, theme().muted, DT_SINGLELINE | DT_END_ELLIPSIS);
    if fold_action != 0 {
        doc.items[i].action = fold_action;
        doc.items[i].hand = true;
    }
    doc.space(px(4));
}

fn link(doc: &mut Doc, i: usize, action: i32, arg: isize) {
    let it = &mut doc.items[i];
    it.action = action;
    it.arg = arg;
    it.hand = true;
}

const LINE: u32 = DT_LEFT | DT_VCENTER | DT_SINGLELINE;

/// C `screen_panel_pr_layout`.
pub(crate) fn pr_layout(s: &PanelScreen, doc: &mut Doc, w: i32) {
    let t = theme();
    doc.text(0, w, "Pull request", FontId::Caption, t.muted, DT_SINGLELINE);
    doc.space(px(12));
    if let Some(error) = s.error.as_deref().filter(|_| s.pr.is_null()) {
        doc.notice(0, w, error);
        doc.space(px(8));
    }
    if s.pr.is_null() {
        if s.error.is_none() {
            doc.loading(0, w, Some("Loading\u{2026}"));
        }
        return;
    }
    let pr = &s.pr;
    let linked = safe_web_url(pr.get("url").str_or(""));
    let fallback = format!("Pull request #{}", s.number);
    let ti = doc.text(0, w, pr.get("title").str().unwrap_or(&fallback), FontId::BodySemibold, t.ink, DT_WORDBREAK);
    if linked {
        link(doc, ti, ACT_OPEN_PR, 0);
    }
    doc.space(px(6));
    // `#70` and the state tag.
    let number = format!("#{}", s.number);
    let nw = text_width(&number, FontId::Caption);
    let y = doc.y;
    let nr = RECT { left: 0, top: y, right: nw + 2, bottom: y + px(20) };
    let ni = doc.text_at(&nr, &number, FontId::Caption, t.muted, LINE);
    if linked {
        link(doc, ni, ACT_OPEN_PR, 0);
    }
    let state = pr.get("state").str();
    let draft = pr.get("draft").bool_is(true);
    let state_text = if draft && state == Some("open") { "draft" } else { state.unwrap_or("open") };
    let state_color = match state {
        Some("merged") => t.accent,
        Some("closed") => t.danger,
        _ if draft => t.muted,
        _ => t.ok,
    };
    doc.y = y + px(1);
    let badge = BadgeSpec { glyph: '\0', text: state_text.to_string(), color: state_color, chip: false };
    doc.badges(nw + px(8), w - nw - px(8), &[badge], t.sidebar);
    doc.y = y + px(20);
    // `+1579 −129 · 8 files · 11 commits`
    let (add, del) = (pr.get("additions").num(), pr.get("deletions").num());
    let files = pr.get("changedFiles").num_or(0.0);
    let commits = pr.get("commits").num_or(0.0);
    if add.is_some() || del.is_some() {
        let y = doc.y;
        let a = format!("+{}", add.unwrap_or(0.0) as i32);
        let d = format!("\u{2212}{}", del.unwrap_or(0.0) as i32);
        let rest = format!(" \u{B7} {} files \u{B7} {} commits", files as i32, commits as i32);
        let aw = text_width(&a, FontId::Caption);
        let dw = text_width(&d, FontId::Caption);
        let mut x = 0;
        doc.text_at(&RECT { left: x, top: y, right: x + aw + 2, bottom: y + px(20) }, &a, FontId::Caption, t.ok, LINE);
        x += aw + px(4);
        doc.text_at(&RECT { left: x, top: y, right: x + dw + 2, bottom: y + px(20) }, &d, FontId::Caption, t.danger, LINE);
        x += dw;
        let rr = RECT { left: x, top: y, right: w, bottom: y + px(20) };
        doc.text_at(&rr, &rest, FontId::Caption, t.muted, LINE | DT_END_ELLIPSIS);
        doc.y = y + px(20);
    }
    doc.space(px(6));
    doc.button(0, 0, "View PR", ButtonStyle::Bordered, ACT_VIEW_PR, 0, true);
    // Commits (N)
    let commit_list = pr.get("commitList");
    if commit_list.count() > 0 {
        let n = if commits > 0.0 { commits as i32 } else { commit_list.count() as i32 };
        section_label(doc, w, &format!("Commits ({n})"), ACT_COMMITS, s.commits_open);
        if s.commits_open {
            for (i, cm) in commit_list.items().iter().enumerate() {
                let sha = cm.get("sha").str_or("");
                let short: String = sha.chars().take(7).collect();
                let sw = text_width(&short, FontId::MonoCaption2);
                let y = doc.y;
                let sr = RECT { left: 0, top: y, right: sw + 2, bottom: y + px(20) };
                doc.text_at(&sr, &short, FontId::MonoCaption2, t.muted, LINE);
                let mr = RECT { left: sw + px(6), top: y, right: w, bottom: y + px(20) };
                let mi = doc.text_at(&mr, cm.get("message").str_or(""), FontId::Caption, t.muted, LINE | DT_END_ELLIPSIS);
                if safe_web_url(cm.get("url").str_or("")) {
                    link(doc, mi, ACT_COMMIT_URL, i as isize);
                }
                doc.y = y + px(20);
            }
        }
    }
    // Reviews
    section_label(doc, w, "Reviews", 0, false);
    let reviews = pr.get("reviews");
    for r in reviews.items() {
        let st = r.get("state").str_or("");
        let mark = match st {
            "approved" => '\u{2713}',
            "changes_requested" => '\u{2717}',
            _ => '\u{25CB}',
        };
        // The C picks a colour for the mark but draws the line muted.
        let line = format!("{mark} {}", st.replace('_', " "));
        doc.text(0, w, &line, FontId::Caption, t.muted, DT_SINGLELINE | DT_END_ELLIPSIS);
        doc.space(px(2));
    }
    if reviews.count() == 0 {
        doc.text(0, w, "\u{25CB} none yet", FontId::Caption, t.muted, DT_SINGLELINE);
    }
}
