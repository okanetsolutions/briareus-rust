//! Port of tests/app_find_tests.c: search the rendered document. Markup is invisible, Unicode offsets use UTF-16, and
//! layouts keep the current hit.

use crate::doc::{Doc, Paint};
use crate::theme::{theme, FontId};
use windows::Win32::Foundation::RECT;

fn begin_doc(width: i32) -> Doc {
    let mut doc = Doc::new();
    doc.begin(width);
    doc
}

#[test]
fn find_rendered_text_and_wrap_navigation() {
    let mut doc = begin_doc(500);
    doc.rich(0, 500, "Find **API** and `api`, then [Api](https://example.com).", FontId::Body, theme().ink);
    doc.end();
    doc.search(Some("api"));
    assert_eq!(doc.matches.len(), 3);
    assert_eq!(doc.matches[0].offset, 5);
    assert_eq!(doc.matches[1].offset, 13);
    doc.search_step(true);
    assert_eq!(doc.match_current, 2);
    doc.search_step(false);
    assert_eq!(doc.match_current, 0);
    doc.search_step(false);
    assert_eq!(doc.match_current, 1);
    // A query can cross bold/code/link boundaries in one paragraph.
    doc.search(Some("API and api"));
    assert_eq!(doc.matches.len(), 1);
    doc.search(Some("https://example.com"));
    assert_eq!(doc.matches.len(), 0);
    doc.search_step(true);
    assert_eq!(doc.match_current, 0);
}

#[test]
fn find_unicode_and_wrapped_match_coordinates() {
    let mut doc = begin_doc(90);
    doc.rich(0, 90, "\u{1F600} \u{C4}pfel one two three four five six seven eight nine ten target", FontId::Body, theme().ink);
    doc.end();
    doc.search(Some("\u{E4}pfel"));
    assert_eq!(doc.matches.len(), 1);
    // The emoji occupies two UTF-16 units.
    assert_eq!(doc.matches[0].offset, 3);
    doc.search(Some("target"));
    assert_eq!(doc.matches.len(), 1);
    let hit = doc.search_rect().expect("a match rect");
    assert!(hit.top > doc.items[0].rc.top);
    assert!(hit.bottom <= doc.items[0].rc.bottom);
    doc.search(Some(""));
    assert_eq!(doc.matches.len(), 0);
    assert!(doc.search_rect().is_none());
    assert_eq!(doc.items[0].match_count, 0);
}

#[test]
fn find_current_match_survives_transcript_refresh() {
    let mut doc = begin_doc(500);
    doc.rich(0, 500, "first needle, second needle", FontId::Body, theme().ink);
    doc.end();
    doc.search(Some("needle"));
    doc.search_step(false);
    doc.begin(200);
    doc.rich(0, 200, "first needle, second needle, third needle", FontId::Body, theme().ink);
    doc.end();
    assert_eq!(doc.matches.len(), 3);
    assert_eq!(doc.match_current, 1);
    doc.begin(200);
    doc.rich(0, 200, "no results remain", FontId::Body, theme().ink);
    doc.end();
    assert_eq!(doc.matches.len(), 0);
    assert_eq!(doc.match_current, 0);
    doc.begin(200);
    doc.rich(0, 200, "needle returns", FontId::Body, theme().ink);
    doc.end();
    assert_eq!(doc.matches.len(), 1);
}

#[test]
fn find_code_without_changing_text_selection() {
    let mut doc = begin_doc(500);
    doc.markdown(0, 500, "User asks for TOKEN.\n\n```\nTOKEN=secret\n```\n\nAssistant says token.", FontId::Body);
    doc.end();
    doc.select_all();
    let (anchor, focus) = (doc.sel_anchor, doc.sel_focus);
    doc.search(Some("token"));
    assert_eq!(doc.matches.len(), 3);
    assert!(doc.matches[0].item < doc.matches[1].item);
    assert!(doc.matches[1].item < doc.matches[2].item);
    assert_eq!(doc.sel_anchor, anchor);
    assert_eq!(doc.sel_focus, focus);
    doc.search(None);
    assert_eq!(doc.matches.len(), 0);
    assert!(doc.has_selection());
}

#[test]
fn find_and_select_table_cells_after_item_array_growth() {
    for padding in 0..=64 {
        let mut doc = begin_doc(500);
        let empty = RECT::default();
        for _ in 0..padding {
            doc.add(&empty, Paint::None);
        }
        let mut table = String::from("| Name | Value |\n| --- | --- |\n");
        for _ in 0..70 {
            table.push_str("| needle | result |\n");
        }
        doc.markdown(0, 500, &table, FontId::Body);
        doc.end();
        doc.search(Some("needle"));
        assert_eq!(doc.matches.len(), 70);
        doc.select_all();
        let selected = doc.selection_text().expect("a selection");
        assert!(selected.contains("Name\tValue"));
        assert!(selected.contains("needle\tresult"));
    }
}
