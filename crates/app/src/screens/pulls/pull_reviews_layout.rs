//! Port of app/screen_pulls_pull_reviews_layout.c: the Code reviews tab's layout. TODO(pulls): port. The signatures
//! below are the family's contract; the bodies are stand-ins.

#[allow(unused_imports)]
use super::internal::*;
use crate::doc::Doc;
use crate::screens::Cx;
use briareus_core::json::Json;

/// The tab (C `screen_pulls_layout_reviews`).
pub(crate) fn layout_reviews(_s: &mut PullScreen, _cx: &Cx, _doc: &mut Doc, _c: Col) {}

/// An open review's findings (C `screen_pulls_review_findings`).
pub(crate) fn review_findings(_s: &mut PullScreen, _cx: &Cx, _doc: &mut Doc, _c: Col, _review: &Json) {}
