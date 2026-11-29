//! Port of tests/core_vt_tests.c: printing and wrapping, cursor moves, erases, scroll regions and the scrollback, SGR
//! colours, the alternate screen, line drawing, titles, the reports it answers with, and resizing.

use briareus_core::vt::*;

fn put(vt: &mut Vt, s: &str) {
    vt.write(s.as_bytes());
}
/// A screen row as text, trailing blanks dropped.
fn row_text(vt: &Vt, y: i32) -> String {
    vt.text(y, 0, y, vt.cols())
}
fn cell(vt: &Vt, y: i32, x: usize) -> Option<VtCell> {
    vt.line(y).and_then(|r| r.get(x).copied())
}
fn cell_ch(vt: &Vt, y: i32, x: usize) -> u32 {
    cell(vt, y, x).map_or(0, |c| c.ch)
}

#[test]
fn vt_prints_text_and_moves_the_cursor() {
    let mut vt = Vt::new(10, 3, 100);
    put(&mut vt, "hello");
    assert_eq!(row_text(&vt, 0), "hello");
    assert_eq!(vt.cursor(), (5, 0, true));
    put(&mut vt, "\r\nworld");
    assert_eq!(row_text(&vt, 1), "world");
}

#[test]
fn vt_wraps_at_the_edge_only_when_the_next_character_comes() {
    let mut vt = Vt::new(4, 3, 100);
    put(&mut vt, "abcd");
    let (x, y, _) = vt.cursor();
    assert_eq!((x, y), (3, 0));
    put(&mut vt, "e");
    assert_eq!(row_text(&vt, 0), "abcd");
    assert_eq!(row_text(&vt, 1), "e");
    // A carriage return at the edge cancels the pending wrap.
    put(&mut vt, "fgh\rX");
    assert_eq!(row_text(&vt, 1), "Xfgh");
}

#[test]
fn vt_scrolling_off_the_top_feeds_the_scrollback() {
    let mut vt = Vt::new(8, 2, 100);
    put(&mut vt, "one\r\ntwo\r\nthree\r\nfour");
    assert_eq!(vt.scrollback(), 2);
    assert_eq!(vt.lines_pushed(), 2);
    assert_eq!(vt.text(-2, 0, -2, 8), "one");
    assert_eq!(vt.text(-1, 0, -1, 8), "two");
    assert_eq!(row_text(&vt, 0), "three");
    assert_eq!(row_text(&vt, 1), "four");
    assert_eq!(vt.text(-1, 0, 0, 8), "two\r\nthree");
    vt.clear_scrollback();
    assert_eq!(vt.scrollback(), 0);
}

#[test]
fn vt_scrollback_keeps_only_its_capacity() {
    let mut vt = Vt::new(8, 1, 3);
    for i in 0..10 {
        put(&mut vt, &format!("l{i}\r\n"));
    }
    assert_eq!(vt.scrollback(), 3);
    assert_eq!(vt.text(-3, 0, -3, 8), "l7");
    assert_eq!(vt.text(-1, 0, -1, 8), "l9");
    assert!(vt.line(-4).is_none());
}

#[test]
fn vt_cursor_position_and_erases() {
    let mut vt = Vt::new(10, 4, 100);
    put(&mut vt, "aaaaaaaaaa\r\nbbbbbbbbbb\r\ncccccccccc\r\ndddddddddd");
    put(&mut vt, "\x1b[2;4H\x1b[K");
    assert_eq!(row_text(&vt, 1), "bbb");
    put(&mut vt, "\x1b[1;3H\x1b[1K");
    assert_eq!(row_text(&vt, 0), "   aaaaaaa");
    put(&mut vt, "\x1b[3;5H\x1b[J");
    assert_eq!(row_text(&vt, 2), "cccc");
    assert_eq!(row_text(&vt, 3), "");
    put(&mut vt, "\x1b[2J");
    for y in 0..4 {
        assert_eq!(row_text(&vt, y), "");
    }
}

#[test]
fn vt_relative_moves_stop_at_the_edges() {
    let mut vt = Vt::new(10, 5, 100);
    put(&mut vt, "\x1b[3;3H\x1b[10A");
    let (x, y, _) = vt.cursor();
    assert_eq!((x, y), (2, 0));
    put(&mut vt, "\x1b[20C\x1b[2B");
    let (x, y, _) = vt.cursor();
    assert_eq!((x, y), (9, 2));
    put(&mut vt, "\x1b[4D\x1b[G");
    assert_eq!(vt.cursor().0, 0);
    // Empty parameters take their defaults.
    put(&mut vt, "\x1b[;5H");
    let (x, y, _) = vt.cursor();
    assert_eq!((x, y), (4, 0));
}

#[test]
fn vt_insert_and_delete_characters_and_lines() {
    let mut vt = Vt::new(8, 3, 100);
    put(&mut vt, "abcdef\x1b[1;3H\x1b[2@");
    assert_eq!(row_text(&vt, 0), "ab  cdef");
    put(&mut vt, "\x1b[3P");
    assert_eq!(row_text(&vt, 0), "abdef");
    put(&mut vt, "\x1b[1;1H\x1b[2;1Hline2\x1b[3;1Hline3\x1b[2;1H\x1b[L");
    assert_eq!(row_text(&vt, 1), "");
    assert_eq!(row_text(&vt, 2), "line2");
    put(&mut vt, "\x1b[M");
    assert_eq!(row_text(&vt, 1), "line2");
    put(&mut vt, "\x1b[1;2H\x1b[2X");
    assert_eq!(row_text(&vt, 0), "a  ef");
}

#[test]
fn vt_scroll_region_scrolls_inside_itself() {
    let mut vt = Vt::new(6, 4, 100);
    put(&mut vt, "top\r\nr1\r\nr2\r\nbottom");
    put(&mut vt, "\x1b[2;3r\x1b[3;1H\nnew");
    assert_eq!(row_text(&vt, 0), "top");
    assert_eq!(row_text(&vt, 1), "r2");
    assert_eq!(row_text(&vt, 2), "new");
    assert_eq!(row_text(&vt, 3), "bottom");
    assert_eq!(vt.scrollback(), 0);
    // Reverse index at the region's top scrolls it down.
    put(&mut vt, "\x1b[2;1H\x1bM");
    assert_eq!(row_text(&vt, 1), "");
    assert_eq!(row_text(&vt, 2), "r2");
    assert_eq!(row_text(&vt, 3), "bottom");
}

#[test]
fn vt_sgr_sets_colours_and_attributes() {
    let mut vt = Vt::new(10, 2, 100);
    put(&mut vt, "\x1b[1;31mA\x1b[0;4;38;5;200;48;2;1;2;3mB\x1b[0;97;104mC\x1b[7mD\x1b[27;39mE");
    let [a, b, c, d, e] = [0, 1, 2, 3, 4].map(|x| cell(&vt, 0, x).unwrap());
    assert!(a.attr & VT_BOLD != 0);
    assert_eq!(a.fg, VT_COLOR_INDEX | 1);
    assert_eq!(a.bg, VT_COLOR_DEFAULT);
    assert!(b.attr & VT_BOLD == 0 && b.attr & VT_UNDERLINE != 0);
    assert_eq!(b.fg, VT_COLOR_INDEX | 200);
    assert_eq!(b.bg, VT_COLOR_RGB | 0x010203);
    assert_eq!(c.fg, VT_COLOR_INDEX | 15);
    assert_eq!(c.bg, VT_COLOR_INDEX | 12);
    assert!(d.attr & VT_INVERSE != 0);
    assert!(e.attr & VT_INVERSE == 0);
    assert_eq!(e.fg, VT_COLOR_DEFAULT);
    assert_eq!(e.bg, VT_COLOR_INDEX | 12);
    assert_eq!(vt_color_kind(e.bg), VT_COLOR_INDEX);
    // An erase takes the current background, as xterm's does.
    put(&mut vt, "\x1b[2;1H\x1b[K");
    assert_eq!(cell(&vt, 1, 5).unwrap().bg, VT_COLOR_INDEX | 12);
}

#[test]
fn vt_alternate_screen_keeps_the_main_one() {
    let mut vt = Vt::new(8, 2, 100);
    put(&mut vt, "shell$ ");
    put(&mut vt, "\x1b[?1049h");
    assert!(vt.alt_screen());
    assert_eq!(row_text(&vt, 0), "");
    put(&mut vt, "vim\r\n\r\n\r\n"); // the alternate screen never feeds the scrollback
    assert_eq!(vt.scrollback(), 0);
    put(&mut vt, "\x1b[?1049l");
    assert!(!vt.alt_screen());
    assert_eq!(row_text(&vt, 0), "shell$");
    let (x, y, _) = vt.cursor();
    assert_eq!((x, y), (7, 0));
}

#[test]
fn vt_utf8_split_across_writes_and_wide_characters() {
    let mut vt = Vt::new(6, 2, 100);
    let s = "\u{e9}\u{4e2d}".as_bytes(); // é 中
    vt.write(&s[..1]);
    vt.write(&s[1..3]);
    vt.write(&s[3..5]);
    assert_eq!(cell_ch(&vt, 0, 0), 0xE9);
    assert_eq!(cell_ch(&vt, 0, 1), 0x4E2D);
    assert!(cell(&vt, 0, 1).unwrap().attr & VT_WIDE != 0);
    assert!(cell(&vt, 0, 2).unwrap().attr & VT_WIDE_TAIL != 0);
    assert_eq!(vt.cursor().0, 3);
    assert_eq!(row_text(&vt, 0), "\u{e9}\u{4e2d}");
    // A wide character at the last column wraps whole.
    put(&mut vt, "ab\u{4e2d}");
    assert_eq!(row_text(&vt, 0), "\u{e9}\u{4e2d}ab");
    assert_eq!(row_text(&vt, 1), "\u{4e2d}");
    // A broken sequence becomes one replacement character.
    vt.write(b"\r\n\xE4zz");
    assert_eq!(row_text(&vt, 1), "\u{fffd}zz");
}

#[test]
fn vt_dec_line_drawing() {
    let mut vt = Vt::new(6, 1, 100);
    put(&mut vt, "\x1b(0lqk\x1b(Bq");
    assert_eq!(cell_ch(&vt, 0, 0), 0x250C);
    assert_eq!(cell_ch(&vt, 0, 1), 0x2500);
    assert_eq!(cell_ch(&vt, 0, 2), 0x2510);
    assert_eq!(cell_ch(&vt, 0, 3), 'q' as u32);
}

#[test]
fn vt_titles_and_the_bell() {
    let mut vt = Vt::new(6, 1, 100);
    assert!(vt.title().is_none());
    put(&mut vt, "\x1b]0;user@host: ~\x07");
    assert_eq!(vt.title(), Some("user@host: ~"));
    assert!(vt.take_title_changed());
    assert!(!vt.take_title_changed());
    put(&mut vt, "\x1b]2;sp");
    put(&mut vt, "lit\x1b\\x");
    assert_eq!(vt.title(), Some("split"));
    assert_eq!(row_text(&vt, 0), "x");
    // Other strings are skipped whole.
    put(&mut vt, "\x1bPq#0;2;0;0;0\x1b\\y\x07");
    assert_eq!(row_text(&vt, 0), "xy");
    assert!(vt.take_bell());
    assert!(!vt.take_bell());
}

#[test]
fn vt_reports_answer_the_program() {
    let mut vt = Vt::new(10, 5, 100);
    assert!(vt.take_response().is_none());
    put(&mut vt, "\x1b[3;4H\x1b[6n\x1b[c");
    assert_eq!(vt.take_response().as_deref(), Some(b"\x1b[3;4R\x1b[?62;22c".as_slice()));
    assert!(vt.take_response().is_none());
}

#[test]
fn vt_modes_the_keyboard_depends_on() {
    let mut vt = Vt::new(10, 5, 100);
    assert!(!vt.app_cursor() && !vt.bracketed_paste());
    put(&mut vt, "\x1b[?1h\x1b[?2004h\x1b=\x1b[?25l");
    assert!(vt.app_cursor() && vt.bracketed_paste() && vt.app_keypad());
    assert!(!vt.cursor().2);
    assert!(!vt.focus_events() && !vt.win32_input());
    put(&mut vt, "\x1b[?9001h\x1b[?1004h");
    assert!(vt.focus_events() && vt.win32_input());
    put(&mut vt, "\x1b[?9001l");
    assert!(!vt.win32_input() && vt.focus_events());
    // A program's resets put its own modes back but keep what ConPTY asked for.
    put(&mut vt, "\x1b[?9001h\x1b[!p");
    assert!(!vt.app_cursor() && !vt.bracketed_paste() && vt.win32_input() && vt.focus_events());
    put(&mut vt, "\x1b[?1h\x1bc");
    assert!(!vt.app_cursor() && vt.win32_input() && vt.focus_events());
}

#[test]
fn vt_escape_and_return_go_as_key_records_once_conpty_asks() {
    let mut vt = Vt::new(10, 5, 100);
    assert!(vt.key_record(0x1B).is_none());
    assert!(vt.key_record('\r' as u32).is_none());
    put(&mut vt, "\x1b[?9001h");
    assert_eq!(vt.key_record(0x1B).as_deref(), Some("\x1b[27;1;27;1;0;1_\x1b[27;1;27;0;0;1_"));
    assert_eq!(vt.key_record('\r' as u32).as_deref(), Some("\x1b[13;28;13;1;0;1_\x1b[13;28;13;0;0;1_"));
    assert!(vt.key_record('a' as u32).is_none());
    assert!(vt.key_record('\n' as u32).is_none());
    assert!(vt.key_record(0x7F).is_none());
    put(&mut vt, "\x1b[?9001l");
    assert!(vt.key_record(0x1B).is_none());
    assert!(vt.key_record('\r' as u32).is_none());
}

#[test]
fn vt_resizing_keeps_the_cursor_line_on_screen() {
    let mut vt = Vt::new(10, 4, 100);
    put(&mut vt, "1\r\n2\r\n3\r\n4");
    vt.resize(6, 2);
    assert_eq!((vt.cols(), vt.rows()), (6, 2));
    assert_eq!(row_text(&vt, 0), "3");
    assert_eq!(row_text(&vt, 1), "4");
    assert_eq!(vt.scrollback(), 2);
    let (x, y, _) = vt.cursor();
    assert_eq!((x, y), (1, 1));
    vt.resize(12, 3);
    assert_eq!(row_text(&vt, 0), "3");
    put(&mut vt, "\r\n\r\nabcdefghijkl");
    assert_eq!(row_text(&vt, 2), "abcdefghijkl");
}

#[test]
fn vt_tabs_and_backspace() {
    let mut vt = Vt::new(20, 1, 100);
    put(&mut vt, "a\tb\x08c");
    assert_eq!(row_text(&vt, 0), "a       c");
}

#[test]
fn vt_one_column_screen_takes_wide_characters_without_overflowing() {
    // The C wrote a wide character's tail past a one-column row; here it takes the one cell.
    let mut vt = Vt::new(1, 2, 10);
    put(&mut vt, "\u{4e2d}\u{4e2d}");
    assert_eq!(cell_ch(&vt, 1, 0), 0x4E2D);
}

#[test]
fn vt_char_widths_and_the_palette() {
    assert_eq!(vt_char_width('a' as u32), 1);
    assert_eq!(vt_char_width(0x0301), 0);
    assert_eq!(vt_char_width(0x4E2D), 2);
    assert_eq!(vt_char_width(0x1F600), 2);
    let edges: [(u32, i32); 84] = [
        (0, 0),
        (0x02FF, 1),
        (0x0300, 0),
        (0x036F, 0),
        (0x0370, 1),
        (0x1AAF, 1),
        (0x1AB0, 0),
        (0x1AFF, 0),
        (0x1B00, 1),
        (0x1DBF, 1),
        (0x1DC0, 0),
        (0x1DFF, 0),
        (0x1E00, 1),
        (0x20CF, 1),
        (0x20D0, 0),
        (0x20FF, 0),
        (0x2100, 1),
        (0xFE1F, 1),
        (0xFE20, 0),
        (0xFE2F, 0),
        (0xFE30, 2),
        (0x200A, 1),
        (0x200B, 0),
        (0x200C, 0),
        (0x200D, 0),
        (0x200E, 1),
        (0xFE0D, 1),
        (0xFE0E, 0),
        (0xFE0F, 0),
        (0xFE10, 1),
        (0x10FF, 1),
        (0x1100, 2),
        (0x115F, 2),
        (0x1160, 1),
        (0x2E7F, 1),
        (0x2E80, 2),
        (0x303E, 2),
        (0x303F, 1),
        (0x3040, 1),
        (0x3041, 2),
        (0x33FF, 2),
        (0x3400, 2),
        (0x4DBF, 2),
        (0x4DC0, 1),
        (0x4DFF, 1),
        (0x4E00, 2),
        (0x9FFF, 2),
        (0xA000, 2),
        (0xA4CF, 2),
        (0xA4D0, 1),
        (0xABFF, 1),
        (0xAC00, 2),
        (0xD7A3, 2),
        (0xD7A4, 1),
        (0xF8FF, 1),
        (0xF900, 2),
        (0xFAFF, 2),
        (0xFB00, 1),
        (0xFE4F, 2),
        (0xFE50, 1),
        (0xFEFF, 1),
        (0xFF00, 2),
        (0xFF60, 2),
        (0xFF61, 1),
        (0xFFDF, 1),
        (0xFFE0, 2),
        (0xFFE6, 2),
        (0xFFE7, 1),
        (0x1F2FF, 1),
        (0x1F300, 2),
        (0x1F64F, 2),
        (0x1F650, 1),
        (0x1F67F, 1),
        (0x1F680, 2),
        (0x1F6FF, 2),
        (0x1F700, 1),
        (0x1F8FF, 1),
        (0x1F900, 2),
        (0x1F9FF, 2),
        (0x1FA00, 1),
        (0x1FFFF, 1),
        (0x20000, 2),
        (0x3FFFD, 2),
        (0x3FFFE, 1),
    ];
    for (ch, width) in edges {
        assert_eq!(vt_char_width(ch), width, "{ch:#x}");
    }
    assert_eq!(vt_index_rgb(16), 0x000000);
    assert_eq!(vt_index_rgb(231), 0xFFFFFF);
    assert_eq!(vt_index_rgb(232), 0x080808);
}
