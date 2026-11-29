//! Port of app/screen_pulls_issue_activity.c: the issue's timeline, comments in boxes as GitHub draws them and every
//! other event a line beside a round badge, and the main column it closes.

use super::internal::*;
use super::pull_badges::{doc_flow, flow_add, flow_muted, flow_new, flow_ref, flow_strong, paint_event_badge};
use super::pull_conversation::comment_begin;
use crate::doc::{ButtonStyle, Doc};
use crate::screens::Cx;
use crate::store;
use crate::theme::{Color, DT_SINGLELINE, DT_WORDBREAK, FontId, format_relative, open_web_url, px, theme};
use briareus_core::board::{board_link_parse, safe_web_url};
use briareus_core::json::Json;
use briareus_core::markdown::visible_markdown;
use briareus_core::models::board_date_parse;

/// An event as GitHub words it after its actor, with its badge; `None` for a kind this screen does not draw.
fn event_words(e: &Json, repo: &str, f: &mut FlowData) -> Option<(char, Color)> {
    let t = theme();
    let kind = e.get("kind").str().unwrap_or("");
    let mut glyph = '\u{E8EC}';
    let mut color = t.muted;
    let s = |key: &str| e.get(key).str();
    match kind {
        "labeled" | "unlabeled" => {
            let name = e.get("label").get("name").str();
            flow_muted(f, if kind == "labeled" { "added the " } else { "removed the " });
            if let Some(name) = name {
                flow_add(f, name, FontId::CaptionSemibold, t.accent, true);
            }
            flow_muted(f, "label ");
        }
        "assigned" | "unassigned" => {
            let who = s("assignee");
            let actor = s("actor");
            let is_self = match (who, actor) {
                (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
                (None, None) => true,
                _ => false,
            };
            glyph = '\u{E77B}';
            if kind == "assigned" {
                if is_self {
                    flow_muted(f, "self-assigned this ");
                } else {
                    flow_muted(f, "assigned ");
                    flow_strong(f, who);
                }
            } else if is_self {
                flow_muted(f, "removed their assignment ");
            } else {
                flow_muted(f, "unassigned ");
                flow_strong(f, who);
            }
        }
        "milestoned" | "demilestoned" => {
            glyph = '\u{E7C1}';
            flow_muted(f, if kind == "milestoned" { "added this to the " } else { "removed this from the " });
            flow_strong(f, s("milestone"));
            flow_muted(f, "milestone ");
        }
        "renamed" => {
            glyph = '\u{E70F}';
            flow_muted(f, "changed the title ");
            if let Some(from) = s("from") {
                flow_add(f, &format!("\u{201C}{from}\u{201D} "), FontId::Footnote, t.secondary, false);
            }
            flow_muted(f, "to ");
            if let Some(to) = s("to") {
                flow_add(f, &format!("\u{201C}{to}\u{201D} "), FontId::FootnoteSemibold, t.ink, false);
            }
        }
        "closed" => {
            let reason = s("stateReason");
            let aside = matches!(reason, Some("not_planned" | "duplicate"));
            glyph = if aside { '\u{E711}' } else { '\u{E73E}' };
            color = if aside { t.muted } else { t.accent };
            flow_muted(
                f,
                match reason {
                    Some("not_planned") => "closed this as not planned ",
                    Some("duplicate") => "closed this as a duplicate ",
                    Some("completed") => "closed this as completed ",
                    _ => "closed this ",
                },
            );
        }
        "reopened" => {
            glyph = '\u{E72C}';
            color = t.ok;
            flow_muted(f, "reopened this ");
        }
        "cross-referenced" => {
            glyph = '\u{E71B}';
            flow_muted(f, "mentioned this in ");
            flow_ref(f, e.get("source"), repo);
        }
        "connected" | "disconnected" => {
            glyph = '\u{E71B}';
            flow_muted(
                f,
                if kind == "connected" { "linked a pull request that will close this issue " } else { "removed a link to a pull request " },
            );
            flow_ref(f, e.get("source"), repo);
        }
        "referenced" => {
            let commit = e.get("commit");
            glyph = '\u{E8EE}';
            flow_muted(f, "referenced this in commit ");
            if let Some(sha) = commit.get("sha").str() {
                let short: String = sha.chars().take(7).collect();
                flow_add(f, &short, FontId::MonoCaption2, t.accent, true);
            }
            if let Some(message) = commit.get("message").str() {
                flow_add(f, &format!("{message} "), FontId::Footnote, t.ink, false);
            }
        }
        "parent_issue_added" | "parent_issue_removed" => {
            glyph = '\u{E71B}';
            flow_muted(f, if kind == "parent_issue_added" { "added a parent issue " } else { "removed a parent issue " });
            flow_ref(f, e.get("issue"), repo);
        }
        "sub_issue_added" | "sub_issue_removed" => {
            glyph = '\u{E71B}';
            flow_muted(f, if kind == "sub_issue_added" { "added a sub-issue " } else { "removed a sub-issue " });
            flow_ref(f, e.get("issue"), repo);
        }
        "issue_type_added" | "issue_type_removed" | "issue_type_changed" => {
            let (ty, before) = (s("type"), s("previousType"));
            if kind == "issue_type_changed" {
                flow_muted(f, "changed the issue type from ");
                flow_strong(f, before);
                flow_muted(f, "to ");
                flow_strong(f, ty);
            } else {
                flow_muted(f, if kind == "issue_type_added" { "added the " } else { "removed the " });
                flow_strong(f, ty);
                flow_muted(f, "issue type ");
            }
        }
        "added_to_project_v2" | "removed_from_project_v2" | "project_v2_item_status_changed" => {
            let project = s("project");
            let moved = kind == "project_v2_item_status_changed";
            glyph = '\u{E8FD}';
            if moved {
                let (before, after) = (s("previousStatus"), s("status"));
                flow_muted(f, "moved this ");
                if let Some(before) = before {
                    flow_muted(f, "from ");
                    flow_strong(f, Some(before));
                }
                flow_muted(f, "to ");
                flow_strong(f, Some(after.unwrap_or("No status")));
            } else {
                flow_muted(f, if kind == "added_to_project_v2" { "added this to " } else { "removed this from " });
            }
            if let Some(project) = project {
                if moved {
                    flow_muted(f, "in ");
                }
                flow_strong(f, Some(project));
            } else if !moved {
                flow_muted(f, "a project ");
            }
        }
        _ => return None,
    }
    Some((glyph, color))
}

/// Where clicking an event goes: a comment's place on GitHub, the issue, pull request or commit it points to.
fn event_has_target(e: &Json) -> bool {
    if e.get("kind").str() == Some("commented") {
        return e.get("url").str().is_some_and(safe_web_url);
    }
    if e.get("source").get("number").num().is_some() || e.get("issue").get("number").num().is_some() {
        return true;
    }
    e.get("commit").get("url").str().is_some_and(safe_web_url)
}

impl IssueScreen {
    /// Follows an event (C `screen_pulls_event_open`).
    pub(crate) fn event_open(&self, cx: &Cx, e: &Json) {
        if e.get("kind").str() == Some("commented") {
            open_web_url(e.get("url").str().unwrap_or(""));
            return;
        }
        let source = e.get("source");
        let r = if source.is_set() { source } else { e.get("issue") };
        if let Some(link) = board_link_parse(r) {
            if r.get("kind").str() == Some("pull") {
                self.open_pull(cx, &link);
            } else {
                self.open_link(cx, &link);
            }
            return;
        }
        open_web_url(e.get("commit").get("url").str().unwrap_or(""));
    }

    fn layout_activity(&self, doc: &mut Doc, c: Col) {
        // The timeline is read once the issue is; when that read failed, there is none coming.
        if !store::supports("issue_timeline")
            || (self.events.is_none() && !store::is_pending(&self.req_timeline) && self.detail_error.is_some())
        {
            return;
        }
        let t = theme();
        doc.section(c.x, c.w, "Activity");
        if let Some(error) = &self.timeline_error {
            doc.notice(c.x, c.w, error);
            doc.space(px(10));
        }
        let Some(events) = &self.events else {
            if self.timeline_error.is_none() {
                doc.loading(c.x, c.w, Some("Loading the timeline\u{2026}"));
            }
            return;
        };
        let mut drawn = 0;
        for (i, e) in events.items().iter().enumerate() {
            let actor = e.get("actor").str();
            let at = e.get("createdAt").str().and_then(board_date_parse);
            let action = if event_has_target(e) { ACT_ISSUE_EVENT } else { 0 };
            if e.get("kind").str() == Some("commented") {
                if drawn > 0 {
                    doc.space(px(12));
                }
                let when = match at {
                    Some(at) => format!("commented \u{B7} {}", format_relative(at)),
                    None => "commented".to_string(),
                };
                let h = CommentHeadData { author: actor.unwrap_or("ghost").to_string(), when, ..Default::default() };
                let (bx, ix, iw) = comment_begin(doc, c, h, action, i as isize);
                let body = visible_markdown(e.get("body").str().unwrap_or(""));
                if !body.is_empty() {
                    doc.markdown(ix, iw, &body, FontId::Callout);
                } else {
                    doc.text(ix, iw, "No description provided.", FontId::CalloutItalic, t.secondary, DT_WORDBREAK);
                }
                doc.box_end(bx, px(14));
                drawn += 1;
                continue;
            }
            let mut f = flow_new(px(22));
            flow_strong(&mut f, Some(actor.unwrap_or("ghost")));
            let Some((glyph, color)) = event_words(e, &self.project.repo, &mut f) else { continue };
            if let Some(at) = at {
                flow_muted(&mut f, &format_relative(at));
            }
            doc.space(px(if drawn > 0 { 10 } else { 2 }));
            let y = doc.y;
            let bi = doc.custom(c.x + px(14), px(26), px(26), paint_event_badge(EventBadge { glyph, color }), 0, 0);
            doc.items[bi].hover_fill = false;
            doc.y = y + px(2);
            let fi = doc_flow(doc, c.x + px(50), c.w - px(50), 0, f);
            if action != 0 {
                let it = &mut doc.items[fi];
                it.action = action;
                it.arg = i as isize;
                it.hand = true;
            }
            if doc.y < y + px(26) {
                doc.y = y + px(26);
            }
            drawn += 1;
        }
        if drawn == 0 {
            doc.text(c.x, c.w, "No activity yet", FontId::Callout, t.secondary, DT_SINGLELINE);
        }
        if self.next_page != 0 {
            doc.space(px(14));
            let loading = store::is_pending(&self.req_timeline);
            let text = if loading { "Loading\u{2026}" } else { "Show more activity" };
            doc.button(c.x, 0, text, ButtonStyle::Bordered, ACT_ISSUE_MORE, 0, !loading);
        }
    }

    /// The issue, its sub-issues, its conversations and its timeline (C `screen_pulls_issue_layout_main`).
    pub(crate) fn layout_main(&self, _cx: &Cx, doc: &mut Doc, c: Col) {
        self.layout_body(doc, c);
        self.layout_subs(doc, c);
        self.layout_runs(doc, c);
        self.layout_activity(doc, c);
    }
}
