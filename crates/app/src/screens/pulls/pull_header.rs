//! Port of app/screen_pulls_pull_header.c: the title, state and toolbar, and the tab row: `tabnav` with Sessions, PR
//! Body, Conversation, Files changed, Code reviews and Run with their counts, and the diffstat at the right.

use super::internal::*;
use super::pull_badges::{doc_flow, doc_pill, doc_stack_pill, flow_add, flow_new, layout_stack_overview};
use super::pull_loading::{board_row, is_open};
use super::pull_preview::{paint_delete_run, run_shown_profile};
use super::pull_reviews::reviews_sync;
use crate::canvas::{font_height, text_width};
use crate::common::{doc_tab, tabnav_width};
use super::pull_tabs_window::{BUTTON_SLOT, tab_name, window_for};
use crate::doc::{ButtonSpec, ButtonStyle, Doc, Paint};
use crate::screens::Cx;
use crate::store::{is_pending, supports};
use crate::theme::{DT_LEFT, DT_SINGLELINE, DT_VCENTER, FontId, format_relative, px, theme};
use briareus_core::board::{safe_web_url, stack_position_label};
use briareus_core::json::Json;
use briareus_core::pull_conversation::pull_conversation_count;
use windows::Win32::Foundation::RECT;

/// The width a row of toolbar buttons takes (C `screen_pulls_toolbar_width`).
pub(crate) fn toolbar_width(buttons: &[ButtonSpec]) -> i32 {
    buttons
        .iter()
        .enumerate()
        .map(|(i, b)| px(10) * 2 + text_width(&b.text, FontId::Footnote) + 2 + if i > 0 { px(6) } else { 0 })
        .sum()
}

/// Who opened it (C `screen_pulls_pull_author`).
pub(crate) fn pull_author(s: &PullScreen) -> Option<&str> {
    s.pr.get("author").str().or_else(|| board_row(s).and_then(|r| r.author.as_deref())).or(s.body_author.as_deref())
}

fn pull_commit_count(s: &PullScreen) -> i32 {
    s.pr.get("commits").int_or(s.pr.get("commitList").count() as i32)
}

/// Its description: `pull`'s, else the one `pull_files` read (C `screen_pulls_pull_body`). `None` until it is read: an
/// edit starts from it.
pub(crate) fn pull_body(s: &PullScreen) -> Option<&str> {
    s.pr.get("body").str().or(s.body.as_deref())
}

fn button(text: &str, style: ButtonStyle, action: i32, enabled: bool) -> ButtonSpec {
    ButtonSpec { glyph: '\0', text: text.to_string(), style, action, arg: 0, enabled }
}

/// The title block (C `screen_pulls_layout_header`), `gh-header`: the title with its muted number and the buttons beside
/// it, then the state and `author wants to merge N commits into base from head`.
pub(crate) fn layout_header(s: &mut PullScreen, _cx: &Cx, doc: &mut Doc, c: Col) {
    let s: &PullScreen = s;
    let t = theme();
    let row = board_row(s);
    let pr = &s.pr;
    let open_state = pr.get("state").str() == Some("open");
    let has_refs = pr.get("headSha").str().is_some() && pr.get("baseRef").str().is_some();
    let can_merge = supports("merge_pull") && open_state && pr.get("draft").bool_tristate() != 1 && has_refs;
    let can_update_branch = supports("update_pull_branch") && open_state && has_refs;
    let mut buttons = vec![button("\u{27F3} Refresh", ButtonStyle::Bordered, ACT_RELOAD, !is_pending(&s.req_pull))];
    if supports("update_pull") && is_open(s) {
        let text = if s.editing { "Saving\u{2026}" } else { "Edit" };
        buttons.push(button(text, ButtonStyle::Bordered, ACT_EDIT, !s.editing && pull_body(s).is_some()));
    }
    if can_update_branch {
        let text = if s.updating_branch { "Updating\u{2026}" } else { "Update branch" };
        buttons.push(button(text, ButtonStyle::Bordered, ACT_UPDATE_BRANCH, !s.updating_branch && !s.merging));
    }
    if can_merge {
        let text = if s.merging { "Merging\u{2026}" } else { "Merge" };
        buttons.push(button(text, ButtonStyle::Prominent, ACT_MERGE, !s.merging && !s.busy));
    }
    if pr.get("url").str().is_some_and(safe_web_url) {
        buttons.push(button("Open in GitHub \u{2197}", ButtonStyle::Bordered, ACT_OPEN_URL, true));
    }
    let tw = toolbar_width(&buttons) + px(2);
    let title_line = font_height(FontId::Title) + px(6);
    // Beside the title when there is room, above it when there is not.
    let beside = c.iw - tw - px(16) >= px(320);
    let top = doc.y;
    let mut buttons_bottom = top;
    if beside {
        doc.y = top + px(3);
        doc.button_row(c.ix + c.iw - tw, tw, &buttons);
        buttons_bottom = doc.y;
        doc.y = top;
    } else {
        doc.button_row(c.ix, c.iw, &buttons);
        doc.space(px(12));
    }
    let title = pr.get("title").str().or(row.map(|r| r.title.as_str()));
    let mut tf = flow_new(title_line);
    flow_add(&mut tf, &format!("{} ", title.unwrap_or("Pull request")), FontId::Title, t.ink, false);
    flow_add(&mut tf, &format!("#{}", s.number), FontId::Title, t.muted, false);
    doc_flow(doc, c.ix, if beside { c.iw - tw - px(16) } else { c.iw }, 0, tf);
    if doc.y < buttons_bottom {
        doc.y = buttons_bottom;
    }
    doc.space(px(10));

    // The state pill, then the sentence GitHub writes under the title.
    let draft = pr.get("draft").bool_tristate() == 1 || (pr.is_null() && row.is_some_and(|r| r.draft));
    let state = pr.get("state").str();
    let state_text = if draft && is_open(s) {
        "draft"
    } else if let Some(state) = state {
        state
    } else if row.is_some() {
        "open"
    } else {
        "loading"
    };
    let state_color = match state {
        Some("merged") => t.accent,
        Some("closed") => t.danger,
        _ if draft => t.muted,
        _ => t.ok,
    };
    let y = doc.y;
    let mut pw = doc_pill(doc, c.ix, y, state_text, state_color);
    if let Some(stack) = &s.stack {
        let label = stack_position_label(stack, s.number);
        pw += px(8) + doc_stack_pill(doc, c.ix + pw + px(8), y, &label, s.stack_open);
    }
    let head = pr.get("headRef").str().or(row.map(|r| r.branch.as_str()).filter(|b| !b.is_empty()));
    let base_ref = pr.get("baseRef").str().or(row.map(|r| r.base_branch.as_str()).filter(|b| !b.is_empty()));
    let author = pull_author(s);
    let commits = pull_commit_count(s);
    let mut f = flow_new(px(26));
    if let Some(author) = author {
        flow_add(&mut f, &format!("{author} "), FontId::FootnoteSemibold, t.ink, false);
    }
    if head.is_some() || base_ref.is_some() || commits > 0 {
        let done = state == Some("merged");
        let mut verb = String::from(if done && author.is_none() {
            "Merged "
        } else if done {
            "merged "
        } else if author.is_some() {
            "wants to merge "
        } else {
            "Wants to merge "
        });
        if commits > 0 {
            verb.push_str(&format!("{commits} commit{} ", if commits == 1 { "" } else { "s" }));
        }
        if base_ref.is_some() || head.is_some() {
            verb.push_str("into ");
        }
        flow_add(&mut f, &verb, FontId::Footnote, t.muted, false);
        if base_ref.is_some() || head.is_some() {
            flow_add(&mut f, base_ref.unwrap_or("main"), FontId::MonoCaption2, t.accent, true);
        }
        if let Some(head) = head {
            flow_add(&mut f, "from ", FontId::Footnote, t.muted, false);
            flow_add(&mut f, head, FontId::MonoCaption2, t.accent, true);
        }
    }
    if let Some(row) = row {
        if row.mergeable == "conflicting" {
            let w = format!("\u{00B7} \u{26A0} conflicts with {} ", base_ref.unwrap_or("its base"));
            flow_add(&mut f, &w, FontId::Footnote, t.warning, false);
        }
        if let Some(at) = row.updated_at {
            flow_add(&mut f, &format!("\u{00B7} updated {}", format_relative(at)), FontId::Footnote, t.muted, false);
        }
    }
    if !f.runs.is_empty() {
        doc_flow(doc, c.ix + pw + px(10), c.iw - pw - px(10), 0, f);
    }
    if doc.y < y + px(26) {
        doc.y = y + px(26);
    }
    if s.stack.is_some() && s.stack_open {
        doc.space(px(10));
        layout_stack_overview(s, doc, c);
    }
    if let Some(e) = &s.merge_error {
        doc.space(px(8));
        doc.notice(c.ix, c.iw, e);
    }
    if let Some(e) = &s.edit_error {
        doc.space(px(8));
        doc.notice(c.ix, c.iw, e);
    }
    if let Some(note) = &s.branch_note {
        doc.space(px(8));
        doc.label(c.ix, c.iw, '\u{E895}', note, FontId::Footnote, t.secondary);
    }
}

/// Every conversation list it can read was read once (C `screen_pulls_conv_read`).
pub(crate) fn conv_read(s: &PullScreen) -> bool {
    (0..CONV_FEEDS).all(|k| !supports(CONV_FEED_KINDS[k].op) || s.conv[k].read)
}

/// The diffstat's `+n −n` and its five squares.
#[derive(Clone, Copy)]
struct DiffStatData {
    additions: i32,
    deletions: i32,
}

impl DiffStatData {
    fn texts(&self) -> (String, String) {
        (format!("+{}", self.additions), format!("\u{2212}{}", self.deletions))
    }
    fn width(&self) -> i32 {
        let (add, del) = self.texts();
        text_width(&add, FontId::CaptionSemibold) + px(4) + text_width(&del, FontId::CaptionSemibold) + px(6) + 5 * px(10)
    }
}

fn paint_diffstat(d: DiffStatData, cv: &mut crate::canvas::Canvas, rc: &RECT) {
    let t = theme();
    let (add, del) = d.texts();
    let mut x = rc.left;
    let mid = rc.bottom - px(2);
    let aw = text_width(&add, FontId::CaptionSemibold);
    let dw = text_width(&del, FontId::CaptionSemibold);
    let flags = DT_LEFT | DT_VCENTER | DT_SINGLELINE;
    let mut a = RECT { left: x, top: rc.top, right: x + aw, bottom: mid };
    cv.draw_text(&add, &mut a, FontId::CaptionSemibold, t.success, flags);
    x += aw + px(4);
    let mut r = RECT { left: x, top: rc.top, right: x + dw, bottom: mid };
    cv.draw_text(&del, &mut r, FontId::CaptionSemibold, t.danger, flags);
    x += dw + px(6);
    // `.diffstat-block-*`: five squares split by the share of lines added and deleted.
    let total = d.additions as i64 + d.deletions as i64;
    let green = if total != 0 { (5 * d.additions as i64 / total) as i32 } else { 0 };
    let red = if total != 0 { (5 * d.deletions as i64 / total) as i32 } else { 0 };
    let sq = px(8);
    let top = rc.top + (mid - rc.top - sq) / 2;
    for i in 0..5 {
        let b = RECT { left: x, top, right: x + sq, bottom: top + sq };
        let color = if i < green {
            t.success
        } else if i < green + red {
            t.danger
        } else {
            t.line
        };
        cv.fill_round_rect(&b, px(2), color, color);
        x += sq + px(2);
    }
}

/// The session the Run tab follows: the one serving it, else the one preparing it (C `screen_pulls_run_target`).
pub(crate) fn run_target(s: &PullScreen) -> Option<&str> {
    s.run_session.as_deref().or(s.log_session.as_deref())
}

/// The tab row (C `screen_pulls_layout_tabs`).
pub(crate) fn layout_tabs(s: &mut PullScreen, cx: &Cx, doc: &mut Doc, c: Col) {
    // The C syncs the reviews just before their tab; nothing laid out before it reads them.
    reviews_sync(s);
    let h = px(42);
    let mut slots = Vec::new();
    if let Some(tab) = cx.screen().view() {
        let mut x = c.ix;
        let mut y = doc.y;
        let title = if tab == PR_TAB_RUN && !s.profiles.is_empty() {
            format!("Run · {} ▾", run_shown_profile(s).unwrap_or_default())
        } else {
            tab_name(tab).to_string()
        };
        doc_tab(doc, &mut x, &mut y, c.ix, c.ix + c.iw, h, '\0', &title, None, true, ACT_PR_TAB, tab as isize);
        let tab_index = doc.count() - 1;
        if tab == PR_TAB_RUN && !s.profiles.is_empty() {
            let item = &mut doc.items[tab_index];
            item.action = ACT_RUN_PROFILE;
            item.hand = true;
            item.tip = Some(format!("Run profile · {}", run_shown_profile(s).unwrap_or_default()));
        }
        if tab == PR_TAB_RUN {
            layout_run_delete(s, doc, tab_index);
            x = doc.items[tab_index].rc.right;
        }
        let dock_width = px(80);
        let x = (c.ix + c.iw - dock_width).max(x + px(8));
        let rc = RECT { left: x, top: y + px(8), right: x + dock_width, bottom: y + h - px(8) };
        doc.add(&rc, Paint::None);
        if let Some(hwnd) = cx.hwnd() {
            s.tab_buttons.entry(hwnd.0 as usize).or_default().add(-1, rc, false);
        }
        doc.y = y + h;
        doc.rule(c.x, c.w);
        return;
    }
    let mut x = c.ix;
    let mut y = doc.y;
    let mut right = c.ix + c.iw;
    let diff = match (s.pr.get("additions").num(), s.pr.get("deletions").num()) {
        (Some(a), Some(d)) => Some(DiffStatData { additions: a as i32, deletions: d as i32 }),
        _ => None,
    };
    let dsw = diff.map_or(0, |d| d.width());
    if diff.is_some() {
        right -= dsw + px(16);
    }
    let mut tab = |doc: &mut Doc, x: &mut i32, y: &mut i32, glyph, title: &str, count: Option<&str>, key| {
        let extra = px(BUTTON_SLOT);
        let opened = window_for(s, key).is_some();
        doc_tab(doc, x, y, c.ix, right - extra, h, glyph, title, count, s.tab == key && !opened, ACT_PR_TAB, key as isize);
        let index = doc.count() - 1;
        let rc = RECT { left: *x, top: *y + px(9), right: *x + extra - px(4), bottom: *y + h - px(9) };
        *x += extra;
        slots.push((key, rc, opened));
        index
    };
    let row = board_row(s);
    if !s.runs.is_empty() || window_for(s, PR_TAB_SESSIONS).is_some() {
        let count = s.runs.len().to_string();
        tab(doc, &mut x, &mut y, '\u{E8F2}', "Sessions", Some(&count), PR_TAB_SESSIONS);
    }
    tab(doc, &mut x, &mut y, '\u{E7C3}', "PR Body", None, PR_TAB_BODY);
    if supports(CONV_FEED_KINDS[CONV_COMMENTS].op) || window_for(s, PR_TAB_CONVERSATION).is_some() {
        // The messages once they are read; until then the board's count of conversation comments.
        let null = Json::Null;
        let items = |k: usize| s.conv[k].items.as_ref().unwrap_or(&null);
        let comments = if conv_read(s) {
            Some(pull_conversation_count(items(CONV_COMMENTS), items(CONV_REVIEWS), items(CONV_REVIEW_COMMENTS)) as f64)
        } else {
            row.and_then(|r| r.raw.get("comments").num())
        };
        let count = comments.map(|n| (n as i32).to_string());
        tab(doc, &mut x, &mut y, '\u{E8BD}', "Conversation", count.as_deref(), PR_TAB_CONVERSATION);
    }
    let files = s.pr.get("changedFiles").num().map(|n| (n as i32).to_string());
    // The files are a tab here, or GitHub's page when the server cannot list them.
    if supports("pull_files") || window_for(s, PR_TAB_FILES).is_some() {
        tab(doc, &mut x, &mut y, '\u{E8A5}', "Files changed", files.as_deref(), PR_TAB_FILES);
    } else if s.pr.get("url").str().is_some_and(safe_web_url) {
        doc_tab(doc, &mut x, &mut y, c.ix, right, h, '\u{E8A5}', "Files changed", files.as_deref(), false, ACT_OPEN_URL, 1);
    }
    let reviews = s.reviews.items.as_ref().filter(|_| s.reviews.error.is_none()).map(|items| items.count().to_string());
    tab(doc, &mut x, &mut y, '\u{E8A5}', "Code reviews", reviews.as_deref(), PR_TAB_CODE_REVIEWS);
    if s.tab == PR_TAB_CODE_REVIEWS && s.reviews.open {
        // Open on a review's findings, the tab leads back to the table of reviews.
        if let Some(tab) = doc.items.last_mut() {
            tab.action = ACT_PR_TAB;
            tab.arg = PR_TAB_CODE_REVIEWS as isize;
            tab.hand = true;
        }
    }
    if supports("serve_pull") || s.run_url.is_some() || window_for(s, PR_TAB_RUN).is_some() {
        // With run profiles, the tab names the one chosen and, once open, picks another.
        let on = s.tab == PR_TAB_RUN && window_for(s, PR_TAB_RUN).is_none();
        let title = if s.profiles.is_empty() {
            "Run".to_string()
        } else {
            format!("Run \u{00B7} {} \u{25BE}", run_shown_profile(s).unwrap_or(""))
        };
        if on && run_target(s).is_some() && supports("delete")
            && x > c.ix && x + tabnav_width(&title, None) + px(BUTTON_SLOT + 28) > right
        {
            x = c.ix;
            y += h;
        }
        let tab_index = tab(doc, &mut x, &mut y, '\u{E768}', &title, None, PR_TAB_RUN);
        if on && !s.profiles.is_empty() {
            let tab = &mut doc.items[tab_index];
            tab.action = ACT_RUN_PROFILE;
            tab.hand = true;
        }
        if on && layout_run_delete(s, doc, tab_index) {
            if let Some((_, rc, _)) = slots.last_mut() {
                rc.left += px(28);
                rc.right += px(28);
            }
        }
    }
    for (key, rc, opened) in slots {
        doc.add(&rc, Paint::None);
        if let Some(hwnd) = cx.hwnd() {
            s.tab_buttons.entry(hwnd.0 as usize).or_default().add(key, rc, opened);
        }
    }
    if let Some(d) = diff {
        doc.y = y;
        doc.custom(c.ix + c.iw - dsw, dsw, h, Box::new(move |_, _, cv, rc| paint_diffstat(d, cv, rc)), 0, 0);
    }
    doc.y = y + h;
    doc.rule(c.x, c.w);
}

fn layout_run_delete(s: &PullScreen, doc: &mut Doc, tab_index: usize) -> bool {
    let Some(target) = run_target(s).filter(|_| supports("delete")) else { return false };
    let slot = px(28);
    let tab = &mut doc.items[tab_index];
    let br = RECT { left: tab.rc.left, top: tab.rc.top, right: tab.rc.left + slot, bottom: tab.rc.bottom };
    tab.rc.left += slot;
    tab.rc.right += slot;
    doc.content_width = doc.content_width.max(tab.rc.right);
    let i = doc.add(&br, Paint::Custom(Box::new(paint_delete_run_tab)));
    let it = &mut doc.items[i];
    if s.deleting_run.as_deref() == Some(target) {
        it.data = Some(Box::new(true));
    }
    if s.deleting_run.is_none() {
        it.action = ACT_DELETE_SERVED;
        it.hand = true;
    }
    true
}

/// The trash button at the left end of the open Run tab: the button, with the tab's underline running on beneath it.
fn paint_delete_run_tab(doc: &Doc, it: &crate::doc::Item, cv: &mut crate::canvas::Canvas, rc: &RECT) {
    let t = theme();
    let u = RECT { left: rc.left + px(4), top: rc.bottom - px(2), right: rc.right + px(12), bottom: rc.bottom };
    cv.fill_round_rect(&u, px(1), t.accent, t.accent);
    let bh = px(26);
    let top = rc.top + (rc.bottom - px(2) - rc.top - bh) / 2;
    let b = RECT { left: rc.left + px(4), top, right: rc.left + px(4) + px(28), bottom: top + bh };
    paint_delete_run(doc, it, cv, &b);
}
