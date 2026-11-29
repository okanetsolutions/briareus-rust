//! Port of app/screen_pulls_pull_preview.c: the Sessions tab and the Run tab (serving the pull request in an embedded
//! browser, its log and profiles). TODO(pulls): port. The signatures below are the family's contract; the bodies are
//! stand-ins.

#[allow(unused_imports)]
use super::internal::*;
use crate::canvas::Canvas;
use crate::doc::{Doc, Item};
use windows::Win32::Foundation::RECT;

/// The 🗑 of a session row, painted in `rc` (C `screen_pulls_paint_delete_run`); also drawn by the Run tab's header.
pub(crate) fn paint_delete_run(_doc: &Doc, _item: &Item, _cv: &mut Canvas, _rc: &RECT) {}

/// The run profile the Run tab shows: the one picked, the one served, else the default (C `screen_pulls_run_shown_profile`).
pub(crate) fn run_shown_profile(_s: &PullScreen) -> Option<&str> {
    None
}
