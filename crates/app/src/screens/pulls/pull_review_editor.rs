//! Port of app/screen_pulls_pull_review_editor.c: the handling bar and the finding editor with its reason box.
//! TODO(pulls): port. The signatures below are the family's contract; the bodies are stand-ins. Callers pass a clone of
//! the review (`review` is not borrowed from `s`).

#[allow(unused_imports)]
use super::internal::*;
use crate::doc::Doc;
use crate::screens::Cx;
use briareus_core::json::Json;
use windows::Win32::Foundation::{HWND, RECT};

/// The review's Mark handled / Reopen bar (C `screen_pulls_review_handling`).
pub(crate) fn review_handling(_s: &mut PullScreen, _cx: &Cx, _doc: &mut Doc, _c: Col, _review: &Json) {}

/// The editor on the selected finding (C `screen_pulls_review_editor`).
pub(crate) fn review_editor(_s: &mut PullScreen, _cx: &Cx, _doc: &mut Doc, _c: Col, _review: &Json) {}

/// Shows the reason box where the editor laid it, or hides it (C `screen_pulls_review_editor_place`).
pub(crate) fn review_editor_place(_s: &mut PullScreen, _cx: &Cx, _content: &RECT, _scroll_y: i32) {}

/// The reason box's notifications (C `screen_pulls_review_editor_command`).
pub(crate) fn review_editor_command(_s: &mut PullScreen, _cx: &Cx, _control: HWND, _code: i32) {}
