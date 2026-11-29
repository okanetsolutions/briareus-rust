//! Port of app/screen_pulls_pull_conversation.c: the description and the Conversation tab's timeline, in GitHub's
//! comment boxes. TODO(pulls): port. The signatures below are the family's contract; the bodies are stand-ins.

#[allow(unused_imports)]
use super::internal::*;
use crate::doc::Doc;
use crate::screens::Cx;

/// Opens a comment box with its header strip; `(box, ix, iw)`: the box to close with `doc.box_end` and its inside
/// (C `screen_pulls_comment_begin`).
pub(crate) fn comment_begin(doc: &mut Doc, c: Col, _h: CommentHeadData, _action: i32, _arg: isize) -> (usize, i32, i32) {
    (doc.box_begin(c.x, c.w, 0, 0, 0, 0), c.ix, c.iw)
}

/// The description in its comment box (C `screen_pulls_layout_description`).
pub(crate) fn layout_description(_s: &mut PullScreen, _cx: &Cx, _doc: &mut Doc, _c: Col) {}

/// The Conversation tab (C `screen_pulls_layout_conversation`).
pub(crate) fn layout_conversation(_s: &mut PullScreen, _cx: &Cx, _doc: &mut Doc, _c: Col) {}
