//! Doc layout, hit testing, regions and selection. The measuring functions may be fake (any monotonic measure), so the
//! tests compare positions with each other rather than pin pixel values.

use crate::canvas::font_height;
use crate::doc::{ButtonSpec, ButtonStyle, Doc, DocPos, Paint, ACTION_COPY_CODE, ACTION_OPEN_LINK};
use crate::theme::{theme, FontId, DT_LEFT, DT_SINGLELINE, DT_WORDBREAK};
use briareus_core::markdown::MdImage;
use windows::Win32::Foundation::RECT;

fn begun(width: i32) -> Doc {
    let mut doc = Doc::new();
    doc.begin(width);
    doc
}

fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
    RECT { left, top, right, bottom }
}

#[test]
fn stacking_advances_y() {
    let mut doc = begun(400);
    let a = doc.text(0, 400, "first", FontId::Body, theme().text, DT_LEFT | DT_WORDBREAK);
    let after_a = doc.y;
    doc.space(10);
    let b = doc.rich(0, 400, "**second** line", FontId::Body, theme().text);
    let c = doc.text(0, 400, "third", FontId::Body, theme().text, DT_SINGLELINE);
    doc.end();
    assert!(after_a > 0);
    assert_eq!(doc.items[a].rc.bottom, after_a);
    assert_eq!(doc.items[b].rc.top, after_a + 10);
    assert_eq!(doc.items[c].rc.top, doc.items[b].rc.bottom);
    assert_eq!(doc.items[c].rc.bottom - doc.items[c].rc.top, font_height(FontId::Body));
    assert_eq!(doc.height(), doc.items[c].rc.bottom);
}

#[test]
fn box_begin_and_end_enclose_their_content() {
    let mut doc = begun(400);
    doc.space(5);
    let bx = doc.box_begin(10, 200, 8, 1, 2, 6);
    let inner = doc.text(22, 176, "inside the box", FontId::Body, theme().text, DT_WORDBREAK);
    doc.box_end(bx, 12);
    let below = doc.rule(0, 400);
    doc.end();
    let b = doc.items[bx].rc;
    let i = doc.items[inner].rc;
    assert_eq!((b.left, b.top, b.right), (10, 5, 210));
    assert_eq!(i.top, b.top + 8);
    assert_eq!(b.bottom, i.bottom + 12);
    assert_eq!(doc.items[below].rc.top, b.bottom);
    assert_eq!((doc.items[bx].fill, doc.items[bx].border, doc.items[bx].radius), (1, 2, 6));
}

#[test]
fn hit_returns_the_topmost_clickable_item() {
    let mut doc = begun(400);
    let bx = doc.box_begin(0, 400, 10, 0, 0, 0);
    doc.box_action(bx, 1000, 7);
    let button = doc.button(20, 0, "Go", ButtonStyle::Bordered, 1001, 8, true);
    let disabled = doc.button(20, 0, "No", ButtonStyle::Bordered, 1002, 9, false);
    doc.box_end(bx, 10);
    // A plain text item over the button is not clickable and does not hide it.
    let b = doc.items[button].rc;
    doc.text_at(&b, "label", FontId::Body, theme().text, DT_SINGLELINE);
    doc.end();
    assert_eq!(doc.hit(b.left + 1, b.top + 1), Some(button));
    assert_eq!(doc.hit(b.right + 50, b.top + 1), Some(bx));
    let d = doc.items[disabled].rc;
    assert_eq!(doc.items[disabled].action, 0);
    assert_eq!(doc.hit(d.left + 1, d.top + 1), Some(bx));
    assert_eq!(doc.hit(-5, -5), None);
    assert!(doc.items[button].hand);
}

#[test]
fn button_row_wraps_within_its_width() {
    let mut doc = begun(400);
    let spec = |text: &str, arg| ButtonSpec {
        glyph: '\0',
        text: text.into(),
        style: ButtonStyle::Bordered,
        action: 1000,
        arg,
        enabled: true,
    };
    let buttons = [spec("Alpha", 0), spec("Bravo", 1), spec("Charlie", 2), spec("Delta", 3)];
    let w = doc.items.len();
    let first = doc.button_row(0, 1, &[]);
    assert_eq!(first, None);
    assert_eq!(doc.items.len(), w);
    // Room for about two buttons on a line.
    let one = crate::canvas::text_width("Charlie", FontId::Footnote) + crate::theme::px(20) + 2;
    let width = one * 2 + crate::theme::px(6);
    let first = doc.button_row(10, width, &buttons).expect("buttons");
    doc.end();
    let rows: Vec<RECT> = (first..first + 4).map(|i| doc.items[i].rc).collect();
    for r in &rows {
        assert!(r.left >= 10 && r.right <= 10 + width);
    }
    assert_eq!(rows[0].top, rows[1].top);
    assert!(rows[2].top > rows[0].top);
    assert_eq!(rows[2].left, 10);
    assert_eq!(doc.y, rows[3].bottom.max(rows[2].bottom));
    assert_eq!(doc.items[first + 2].arg, 2);
}

#[test]
fn rich_text_wraps_within_its_width() {
    let mut doc = begun(1000);
    let text = "alpha bravo charlie delta echo foxtrot golf hotel india juliet kilo lima";
    let wide = doc.rich(0, 1000, text, FontId::Body, theme().text);
    let narrow = doc.rich(0, 100, text, FontId::Body, theme().text);
    let long = doc.rich(0, 60, "supercalifragilisticexpialidocious", FontId::Body, theme().text);
    doc.end();
    let h = |i: usize| doc.items[i].rc.bottom - doc.items[i].rc.top;
    assert!(h(narrow) > h(wide));
    assert!(h(long) > h(wide));
    // Every word starts inside the item, on a line further down as the text goes on.
    let mut last_top = i32::MIN;
    for word in text.split(' ') {
        doc.search(Some(word));
        let rc = doc.matches.iter().position(|m| m.item == narrow).map(|k| {
            doc.match_current = k;
            doc.search_rect().unwrap()
        });
        let rc = rc.expect("the word is found");
        assert!(rc.left >= 0 && rc.left < 100, "{word} at {}", rc.left);
        assert!(rc.top >= last_top);
        last_top = rc.top;
    }
    assert!(last_top > doc.items[narrow].rc.top);
    assert_eq!(doc.item_plain_text(long).as_deref(), Some("supercalifragilisticexpialidocious"));
}

#[test]
fn links_are_clickable_on_their_runs() {
    let mut doc = begun(500);
    let i = doc.rich(0, 500, "[site](https://example.com) and more words", FontId::Body, theme().text);
    doc.end();
    assert_eq!(doc.items[i].action, ACTION_OPEN_LINK);
    let rc = doc.items[i].rc;
    assert_eq!(doc.link_at(i, rc.left + 1, rc.top + 2).as_deref(), Some("https://example.com"));
    assert_eq!(doc.hit(rc.left + 1, rc.top + 2), Some(i));
    assert_eq!(doc.link_at(i, rc.right - 1, rc.top + 2), None);
    assert_eq!(doc.hit(rc.right - 1, rc.top + 2), None);
}

#[test]
fn markdown_code_block_has_a_copy_item() {
    let mut doc = begun(500);
    doc.markdown(0, 500, "Intro\n\n```rust\nlet x = 1;\n\tindented();\n```\n\n- [x] done\n- item", FontId::Body);
    doc.end();
    let copy = doc.items.iter().find(|it| it.action == ACTION_COPY_CODE).expect("a copy item");
    assert_eq!(copy.copy.as_deref(), Some("let x = 1;\n\tindented();"));
    assert!(copy.hand);
    // The code itself is selectable, its tab expanded.
    assert!(doc.items.iter().any(|it| it.text.as_deref() == Some("let x = 1;\n\tindented();") && it.sel.is_some()));
    let code = (0..doc.count()).find(|&i| doc.items[i].text.as_deref() == Some("let x = 1;\n\tindented();")).unwrap();
    assert!(doc.item_plain_text(code).unwrap().contains("\n        indented();"));
    // The checked task's box carries its state.
    assert!(doc.items.iter().any(|it| matches!(it.paint, Paint::TaskBox) && it.arg == 1));
    let table = {
        let mut d = begun(500);
        d.markdown(0, 500, "| a | b |\n|---|--:|\n| 1 | 2 |", FontId::Body);
        d.items.iter().find_map(|it| (it.action == ACTION_COPY_CODE).then(|| it.copy.clone())).flatten()
    };
    assert_eq!(table.as_deref(), Some("| a | b |\n| --- | ---: |\n| 1 | 2 |"));
}

#[test]
fn picture_layout_sees_each_image() {
    let mut doc = begun(500);
    let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let log = seen.clone();
    doc.picture = Some(Box::new(move |d: &mut Doc, x: i32, _w: i32, image: &MdImage| {
        log.borrow_mut().push((x, image.url.clone()));
        d.space(10);
    }));
    doc.markdown(0, 500, "![a](https://h.io/a.png)\n\n- [b](https://h.io/b.jpg)", FontId::Body);
    doc.end();
    let seen = seen.borrow();
    assert_eq!(seen.len(), 2);
    assert_eq!(seen[0], (0, "https://h.io/a.png".to_string()));
    assert!(seen[1].0 > 0);
    assert!(doc.picture.is_some());
}

#[test]
fn search_is_case_insensitive_across_items_and_survives_layout() {
    let mut doc = begun(500);
    doc.text(0, 500, "Alpha beta", FontId::Body, theme().text, DT_WORDBREAK);
    doc.rich(0, 500, "GAMMA **Beta**", FontId::Body, theme().text);
    doc.end();
    doc.search(Some("BETA"));
    assert_eq!(doc.matches, [DocPos { item: 0, offset: 6 }, DocPos { item: 1, offset: 6 }]);
    doc.search_step(false);
    assert_eq!(doc.match_current, 1);
    doc.begin(80);
    doc.text(0, 80, "Alpha beta", FontId::Body, theme().text, DT_WORDBREAK);
    doc.rich(0, 80, "GAMMA **Beta**", FontId::Body, theme().text);
    doc.end();
    assert_eq!(doc.matches.len(), 2);
    assert_eq!(doc.match_current, 1);
    assert_eq!(doc.items[1].match_count, 1);
    assert!(doc.search_rect().is_some());
}

#[test]
fn selection_text_joins_items_and_cells() {
    let mut doc = begun(500);
    doc.text(0, 500, "first line", FontId::Body, theme().text, DT_WORDBREAK);
    doc.text(0, 500, "second line", FontId::Body, theme().text, DT_WORDBREAK);
    doc.end();
    assert!(!doc.has_selection());
    assert_eq!(doc.selection_text(), None);
    doc.select_all();
    assert_eq!(doc.selection_text().as_deref(), Some("first line\nsecond line"));
    doc.sel_anchor = Some(DocPos { item: 1, offset: 6 });
    doc.sel_focus = Some(DocPos { item: 0, offset: 6 });
    assert_eq!(doc.selection_text().as_deref(), Some("line\nsecond"));
    doc.select_word(DocPos { item: 1, offset: 2 });
    assert_eq!(doc.selection_text().as_deref(), Some("second"));
    doc.clear_selection();
    assert!(!doc.has_selection());

    let mut doc = begun(500);
    doc.markdown(0, 500, "| A | B | C |\n|---|---|---|\n| 1 |  | 3 |", FontId::Body);
    doc.end();
    doc.select_all();
    assert_eq!(doc.selection_text().as_deref(), Some("A\tB\tC\n1\t\t3"));
}

#[test]
fn position_at_finds_the_nearest_character() {
    let mut doc = begun(500);
    let a = doc.text(0, 500, "hello world", FontId::Body, theme().text, DT_WORDBREAK);
    doc.space(20);
    let b = doc.text(0, 500, "next", FontId::Body, theme().text, DT_WORDBREAK);
    doc.end();
    let ra = doc.items[a].rc;
    assert_eq!(doc.position_at(ra.left - 10, ra.top + 1), Some(DocPos { item: a, offset: 0 }));
    assert_eq!(doc.position_at(ra.right + 50, ra.top + 1), Some(DocPos { item: a, offset: 11 }));
    let mid = doc.position_at(ra.left + crate::canvas::text_width("hello", FontId::Body), ra.top + 1).unwrap();
    assert_eq!(mid, DocPos { item: a, offset: 5 });
    // In the gap: the end of the item above, or the start of the one below.
    let gap = doc.position_at(10, ra.bottom + 2).unwrap();
    assert_eq!(gap, DocPos { item: a, offset: 11 });
    let rb = doc.items[b].rc;
    assert_eq!(doc.position_at(10, rb.top - 2), Some(DocPos { item: b, offset: 0 }));
    assert_eq!(doc.text_item_at(ra.left + 1, ra.top + 1), Some(a));
    assert_eq!(doc.text_item_at(ra.left + 1, ra.bottom + 2), None);
    assert_eq!(begun(100).position_at(0, 0), None);
}

#[test]
fn truncate_drops_the_later_items() {
    let mut doc = begun(300);
    doc.text(0, 300, "one", FontId::Body, theme().text, DT_WORDBREAK);
    doc.text(0, 300, "two", FontId::Body, theme().text, DT_WORDBREAK);
    doc.text(0, 300, "three", FontId::Body, theme().text, DT_WORDBREAK);
    doc.truncate(1);
    assert_eq!(doc.count(), 1);
    assert_eq!(doc.item(0).and_then(|it| it.text.as_deref()), Some("one"));
    assert!(doc.item(1).is_none());
    doc.truncate(5);
    assert_eq!(doc.count(), 1);
}

#[test]
fn segment_arg_follows_the_segment_under_the_mouse() {
    let mut doc = begun(400);
    let i = doc.segments(0, 400, &["Off", "Low", "High"], Some(1), 1000, 50, true);
    let other = doc.button(0, 0, "x", ButtonStyle::Plain, 1001, 9, true);
    doc.end();
    let rc = doc.items[i].rc;
    assert_eq!(doc.segment_arg(i, rc.left + 1), 50);
    assert_eq!(doc.segment_arg(i, rc.right - 1), 52);
    assert_eq!(doc.segment_arg(i, rc.right + 100), 52);
    assert_eq!(doc.segment_arg(other, 0), 9);
    assert_eq!(doc.hit(rc.left + 1, rc.top + 1), Some(i));
}

/// Twenty rows in a column whose window shows a few of them.
fn layout_column(doc: &mut Doc, reset: bool) -> RECT {
    doc.begin(300);
    if reset {
        doc.reset_region_scroll(0);
    }
    let first = doc.count();
    for k in 0..20 {
        doc.button(0, 100, &format!("row {k}"), ButtonStyle::Bordered, 1000, k, true);
    }
    let view = rect(0, 0, 120, 100);
    doc.region(first, doc.count(), &view, doc.y);
    doc.end();
    view
}

#[test]
fn regions_keep_their_scroll_across_layouts() {
    let mut doc = Doc::new();
    let view = layout_column(&mut doc, false);
    let top0 = doc.items[0].rc.top;
    assert!(doc.regions[0].max > 0);
    assert!(doc.region_wheel(10, 10, 40));
    assert!(!doc.region_wheel(500, 500, 40));
    assert_eq!(doc.regions[0].scroll, 40);
    assert_eq!(doc.items[0].rc.top, top0 - 40);
    layout_column(&mut doc, false);
    assert_eq!(doc.regions_kept(), 1);
    assert_eq!(doc.regions[0].scroll, 40);
    assert_eq!(doc.items[0].rc.top, top0 - 40);
    // Items outside the window are out of reach.
    let last = doc.count() - 1;
    let r = doc.items[last].rc;
    assert!(r.top >= view.bottom);
    assert_eq!(doc.hit(r.left + 1, r.top + 1), None);
    // Scrolling stops at the end; the thumb drags it.
    doc.region_wheel(10, 10, 100000);
    assert_eq!(doc.regions[0].scroll, doc.regions[0].max);
    let (k, _) = doc.region_thumb_at(view.right - 3, view.bottom - 2).expect("the thumb at the bottom");
    assert_eq!(k, 0);
    doc.region_drag(0, view.top);
    assert_eq!(doc.regions[0].scroll, 0);
    // A screen can start a region over at the top.
    doc.region_wheel(10, 10, 30);
    layout_column(&mut doc, true);
    assert_eq!(doc.regions[0].scroll, 0);
    assert_eq!(doc.items[0].rc.top, top0);
}

#[test]
fn pinned_band_follows_the_scroll() {
    let mut doc = begun(300);
    let head = doc.text(0, 300, "header", FontId::Body, theme().text, DT_SINGLELINE);
    let bottom = doc.y;
    doc.pin(1, bottom);
    let body = doc.button(0, 100, "body", ButtonStyle::Bordered, 1000, 0, true);
    doc.space(1000);
    doc.end();
    doc.set_view(200, 400);
    assert_eq!(doc.items[head].rc.top, 200);
    // The band covers what scrolled beneath it.
    let b = doc.items[body].rc;
    assert_eq!(doc.hit(b.left + 1, b.top + 1), None);
    doc.set_view(0, 400);
    assert_eq!(doc.hit(b.left + 1, b.top + 1), Some(body));
    assert_eq!(doc.items[head].rc.top, 0);
}

#[test]
fn drag_carries_a_box_with_its_content() {
    let mut doc = begun(300);
    let bx = doc.box_begin(0, 200, 6, 0, 0, 4);
    doc.text(6, 188, "card", FontId::Body, theme().text, DT_WORDBREAK);
    doc.box_end(bx, 6);
    doc.text(0, 300, "after", FontId::Body, theme().text, DT_WORDBREAK);
    doc.end();
    doc.drag(Some(bx));
    doc.drag(None);
    doc.drag(Some(99));
}
