//! Port of tests/core_str_tests.c. The C `Str` builder and allocation helpers have no Rust counterpart (`String`,
//! `format!` and ownership replace them); those tests check the nearest `String` behaviour the port relies on.
#![allow(clippy::useless_format, clippy::useless_vec)]

use briareus_core::strutil::*;

#[test]
fn a_new_builder_is_empty_and_detaches_to_an_empty_string() {
    let s = String::new();
    assert!(s.is_empty());
    assert_eq!(s.capacity(), 0);
    assert_eq!(s, "");
}

#[test]
fn appends_keep_the_buffer_terminated() {
    let mut s = String::new();
    s.push_str(&"abcdef"[..3]);
    assert_eq!(s, "abc");
    s.push_str("de");
    s.push_str("");
    s.push('f');
    s.push_str(&"zzz"[..0]);
    assert_eq!(s.len(), 6);
    assert_eq!(s, "abcdef");
    assert!(s.capacity() >= s.len());
}

#[test]
fn the_builder_grows_past_its_first_capacity() {
    let mut s = String::new();
    for i in 0..10000u32 {
        s.push((b'a' + (i % 26) as u8) as char);
    }
    assert_eq!(s.len(), 10000);
    assert!(s.capacity() >= 10000);
    assert!(s.bytes().enumerate().all(|(i, c)| c == b'a' + (i % 26) as u8));
}

#[test]
fn reserve_makes_room_without_changing_the_content() {
    let mut s = String::from("hi");
    s.reserve(1000);
    assert!(s.capacity() >= 1002);
    let cap = s.capacity();
    s.reserve(10);
    assert_eq!(s.capacity(), cap);
    assert_eq!(s, "hi");
}

#[test]
fn an_embedded_nul_is_kept_by_length() {
    let s = String::from("a\0b");
    assert_eq!(s.len(), 3);
    assert_eq!(s.as_bytes(), b"a\0b");
}

#[test]
fn appendf_formats_and_appends() {
    let mut s = String::from("n=");
    s.push_str(&format!("{} {} {:.2} {}", 42, "x", 1.5, '!'));
    assert_eq!(s, "n=42 x 1.50 !");
    s.push_str(&format!("{}", ""));
    assert_eq!(s.len(), "n=42 x 1.50 !".len());
}

#[test]
fn appendf_handles_output_larger_than_the_buffer() {
    let big = "q".repeat(100000);
    let s = format!("<{big}>{}", 7);
    assert_eq!(s.len(), 100003);
    let b = s.as_bytes();
    assert!(b[0] == b'<' && b[100000] == b'q' && b[100001] == b'>' && b[100002] == b'7');
}

#[test]
fn xstrfmt_returns_a_new_formatted_string() {
    assert_eq!(format!("{}-{:03}", "id", 5), "id-005");
    assert_eq!(format!("{}", ""), "");
    let long_one = format!("{:0500}", 1);
    assert_eq!(long_one.len(), 500);
    assert!(long_one.ends_with('1') && long_one.starts_with('0'));
}

#[test]
fn allocation_helpers_accept_zero_and_null() {
    // xmalloc/xcalloc/xrealloc have no counterpart; xstrdup is `to_string`.
    let z = vec![0i32; 4];
    assert!(z[0] == 0 && z[3] == 0);
    assert_eq!("".to_string(), "");
    assert_eq!("caf\u{e9}".to_string(), "caf\u{e9}");
}

#[test]
fn a_kept_block_is_freed_with_xfree_kept() {
    // xmalloc_kept is a debug-CRT leak-check detail with no Rust counterpart.
    let p = Box::new(*b"abc");
    assert_eq!(&*p, b"abc");
}

#[test]
fn xstrndup_copies_a_prefix() {
    assert_eq!(&"abcdef"[..3], "abc");
    assert_eq!(&"abcdef"[..0], "");
    assert_eq!(&"ab\0cd"[..2], "ab");
}

#[test]
fn empty_is_true_for_null_and_the_empty_string() {
    assert!(empty(None));
    assert!(empty(Some("")));
    assert!(!empty(Some(" ")));
    assert!(!empty(Some("a")));
}

#[test]
fn trim_strips_ascii_whitespace_at_both_ends() {
    assert_eq!(trim("  hello world \t\r\n"), "hello world");
    assert_eq!(trim("\x0c\x0bx\x0b\x0c"), "x");
    assert_eq!(trim("inner  space"), "inner  space");
    assert_eq!(trim("   "), "");
    assert_eq!(trim(""), "");
    // Non-breaking space is not ASCII whitespace.
    assert_eq!(trim("\u{a0}x\u{a0}"), "\u{a0}x\u{a0}");
    assert_eq!(trim(" \u{e9} "), "\u{e9}");
}

#[test]
fn fold_lowercases_ascii_only() {
    assert_eq!(fold("Hello WORLD 123"), "hello world 123");
    assert_eq!(fold("\u{c9}T\u{c9}"), "\u{c9}t\u{c9}");
    assert_eq!(fold(""), "");
}

#[test]
fn eq_and_ieq_handle_null() {
    assert!(eq(Some("a"), Some("a")));
    assert!(!eq(Some("a"), Some("A")));
    assert!(!eq(Some("a"), Some("ab")));
    assert!(eq(Some(""), Some("")));
    assert!(eq(None, None));
    assert!(!eq(None, Some("")));
    assert!(!eq(Some(""), None));
    assert!(ieq(Some("Hello"), Some("hELLO")));
    assert!(!ieq(Some("Hello"), Some("Hell")));
    assert!(!ieq(Some("Hell"), Some("Hello")));
    assert!(ieq(Some(""), Some("")));
    assert!(ieq(None, None));
    assert!(!ieq(None, Some("a")));
    assert!(!ieq(Some("a"), None));
    assert!(ieq(Some("\u{e9}"), Some("\u{e9}")));
    assert!(!ieq(Some("\u{e9}"), Some("\u{c9}")));
}

#[test]
fn prefix_and_suffix() {
    assert!(has_prefix("https://x", "https://"));
    assert!(has_prefix("abc", ""));
    assert!(has_prefix("abc", "abc"));
    assert!(!has_prefix("ab", "abc"));
    assert!(!has_prefix("abc", "B"));
    assert!(has_suffix("file.png", ".png"));
    assert!(has_suffix("abc", ""));
    assert!(has_suffix("abc", "abc"));
    assert!(!has_suffix("bc", "abc"));
    assert!(!has_suffix("file.PNG", ".png"));
    assert!(has_suffix("", ""));
    // The NULL cases have no counterpart: the arguments are `&str`.
}

#[test]
fn icontains_ignores_ascii_case() {
    assert!(icontains("Hello World", "lo wo"));
    assert!(icontains("Hello World", "WORLD"));
    assert!(icontains("Hello", "hello"));
    assert!(icontains("Hello", ""));
    assert!(icontains("", ""));
    assert!(!icontains("", "a"));
    assert!(!icontains("Hello", "Hello!"));
    assert!(!icontains("abc", "abd"));
    assert!(icontains("aaab", "aab"));
    assert!(icontains("caf\u{e9} au lait", "\u{e9} AU"));
}

#[test]
fn replace_every_occurrence() {
    assert_eq!(replace("a-b-c", "-", "+"), "a+b+c");
    assert_eq!(replace("a-b-c", "-", ""), "abc");
    assert_eq!(replace("a-b-c", "-", "--"), "a--b--c");
    assert_eq!(replace("aaaa", "aa", "b"), "bb");
    assert_eq!(replace("aaa", "aa", "b"), "ba");
    assert_eq!(replace("abc", "x", "y"), "abc");
    assert_eq!(replace("abc", "abc", ""), "");
    assert_eq!(replace("", "a", "b"), "");
    assert_eq!(replace("abc", "", "x"), "abc");
    assert_eq!(replace("ab", "abc", "x"), "ab");
    assert_eq!(replace("\u{e9}t\u{e9}", "\u{e9}", "e"), "ete");
    assert_eq!(replace("a\nb\n", "\n", "\r\n"), "a\r\nb\r\n");
}

#[test]
fn capitalized_uppercases_the_first_ascii_letter() {
    assert_eq!(capitalized("running"), "Running");
    assert_eq!(capitalized("Done"), "Done");
    assert_eq!(capitalized("a"), "A");
    assert_eq!(capitalized("1abc"), "1abc");
    assert_eq!(capitalized("two words"), "Two words");
    assert_eq!(capitalized("\u{e9}t\u{e9}"), "\u{e9}t\u{e9}");
    assert_eq!(capitalized(""), "");
}

#[test]
fn split_keeps_empty_fields() {
    assert_eq!(split("a,b,,c", ','), vec!["a", "b", "", "c"]);
    assert_eq!(split(",x,", ','), vec!["", "x", ""]);
}

#[test]
fn split_of_nothing_is_one_empty_field() {
    assert_eq!(split("", '\n'), vec![""]);
    assert_eq!(split("whole", ','), vec!["whole"]);
}

#[test]
fn split_grows_for_many_fields() {
    let s = (0..1000).map(|i| i.to_string()).collect::<Vec<_>>().join("\n");
    let parts = split(&s, '\n');
    assert_eq!(parts.len(), 1000);
    assert_eq!(parts[0], "0");
    assert_eq!(parts[7], "7");
    assert_eq!(parts[8], "8");
    assert_eq!(parts[999], "999");
    let parts = split("1,2,3,4,5,6,7", ',');
    assert_eq!(parts.len(), 7);
    assert_eq!(parts[6], "7");
    let parts = split("1,2,3,4,5,6,7,8", ',');
    assert_eq!(parts.len(), 8);
    assert_eq!(parts[7], "8");
}

#[test]
fn split_on_multibyte_text() {
    assert_eq!(split("\u{e9}|\u{1F600}|z", '|'), vec!["\u{e9}", "\u{1F600}", "z"]);
}

#[test]
fn array_free_accepts_null() {
    // str_array_free has no counterpart: a Vec<String> frees itself.
    let empty: Vec<String> = Vec::new();
    drop(empty);
}

#[test]
fn utf8_to_wide_converts_multibyte_and_emoji() {
    let w = utf8_to_wide("caf\u{e9} \u{1F600}");
    assert_eq!(w, [b'c' as u16, b'a' as u16, b'f' as u16, 0xe9, b' ' as u16, 0xd83d, 0xde00, 0]);
    assert_eq!(w.len() - 1, 7);
    assert_eq!(utf8_to_wide(""), [0]);
    assert_eq!(utf8_to_wide("\u{20ac}"), [0x20ac, 0]);
}

#[test]
fn wide_to_utf8_converts_surrogate_pairs() {
    let w = [b'c' as u16, b'a' as u16, b'f' as u16, 0xe9, b' ' as u16, 0xd83d, 0xde00, 0];
    assert_eq!(wide_to_utf8(&w), "caf\u{e9} \u{1F600}");
    assert_eq!(wide_to_utf8(&"plain".encode_utf16().collect::<Vec<_>>()), "plain");
    assert_eq!(wide_to_utf8(&[]), "");
    assert_eq!(wide_to_utf8(&[0]), "");
}

#[test]
fn utf8_and_wide_round_trip() {
    let samples = ["", "ascii", "\u{e9}\u{e8}\u{ea}", "\u{4e2d}\u{6587}", "\u{1F44D}\u{1F3FD}", "mix \u{2713} \u{1F680} end", "line\r\nbreak\ttab"];
    for s in samples {
        assert_eq!(wide_to_utf8(&utf8_to_wide(s)), s);
    }
    let big = "\u{20ac}".repeat(10000);
    let w = utf8_to_wide(&big);
    assert_eq!(w.len() - 1, 10000);
    assert_eq!(wide_to_utf8(&w), big);
}
