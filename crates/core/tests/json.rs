//! Port of tests/core_json_tests.c (and core_tests.c's json round trip): parsing, building, accessors, equality and
//! serialization.

use briareus_core::json::{Json, NULL};

fn parse(text: &str) -> Option<Json> {
    Json::parse_str(text)
}
fn parses(text: &[u8]) -> bool {
    Json::parse(text).is_some()
}
/// Parses and serializes compactly with sorted keys; `None` when the text is rejected.
fn roundtrip(text: &str) -> Option<String> {
    parse(text).map(|j| j.serialize(true))
}
fn parsed_number(text: &str) -> f64 {
    parse(text).map_or(f64::NAN, |j| j.num_or(f64::NAN))
}
fn obj(text: &str) -> Json {
    parse(text).expect("valid fixture JSON")
}

#[test]
fn parses_scalars() {
    assert!(matches!(parse("null"), Some(Json::Null)));
    assert!(matches!(parse("true"), Some(Json::Bool(true))));
    assert!(matches!(parse("false"), Some(Json::Bool(false))));
    assert_eq!(parse("\"hi\"").unwrap().str(), Some("hi"));
    assert!(matches!(parse("12"), Some(Json::Number(n)) if n == 12.0));
}

#[test]
fn parses_nested_containers() {
    let j = obj(" { \"a\" : [ 1 , { \"b\" : null } , [ ] , { } ] , \"c\" : \"d\" } ");
    assert!(j.is_object());
    assert_eq!(j.count(), 2);
    assert_eq!(j.key(0), Some("a"));
    assert_eq!(j.key(1), Some("c"));
    let a = j.get("a");
    assert!(a.is_array());
    assert_eq!(a.count(), 4);
    assert_eq!(a.at(0).int_or(-1), 1);
    assert!(a.at(1).is_object());
    assert!(matches!(a.at(1).get("b"), Json::Null));
    assert_eq!(a.at(1).count(), 1);
    assert!(a.at(2).is_array());
    assert_eq!(a.at(2).count(), 0);
    assert!(a.at(3).is_object());
    assert_eq!(a.at(3).count(), 0);
    assert_eq!(j.get("c").str(), Some("d"));
}

#[test]
fn whitespace_around_the_document_is_allowed() {
    assert!(parses(b" \t\r\n[1]\n\t "));
    assert!(parses(b"\n{}\n"));
    // Form feed is not JSON whitespace.
    assert!(!parses(b"\x0c1"));
    assert!(!parses(b"1\x0c"));
}

#[test]
fn trailing_garbage_is_rejected() {
    for bad in ["{} x", "[1] [2]", "1 2", "truex", "nullnull", "\"a\"\"b\"", "{},"] {
        assert!(!parses(bad.as_bytes()), "accepted: {bad}");
    }
}

#[test]
fn malformed_documents_are_rejected() {
    let bad = [
        "", "   ", "{", "}", "[", "]", "[1,]", "[,1]", "[1 2]", "{\"a\":1,}", "{\"a\"}", "{\"a\" 1}", "{a:1}", "{'a':1}",
        "{1:2}", "{\"a\":}", "['x']", "tru", "nul", "fals", "True", "NULL", "undefined", "NaN", "Infinity", "-Infinity",
        "\"unterminated", "[\"a\"", "{\"a\":1", "[1,", "{\"a\":1 \"b\":2}", "/* c */ 1", "// c\n1",
    ];
    for b in bad {
        assert!(!parses(b.as_bytes()), "accepted: {b}");
    }
}

#[test]
fn null_text_is_rejected() {
    // json_parsez(NULL) and json_parse(NULL, 4) have no Rust counterpart: a slice is never null.
    assert!(Json::parse(&b"1"[..0]).is_none());
}

#[test]
fn parse_honours_the_length() {
    let j = Json::parse(&b"[1,2]garbage"[..5]).unwrap();
    assert!(j.is_array());
    assert_eq!(j.count(), 2);
    assert_eq!(Json::parse(&b"123456"[..3]).unwrap().int_or(-1), 123);
    assert!(Json::parse(&b"truex"[..4]).unwrap().bool_is(true));
    assert!(Json::parse(&b"\"abc\""[..4]).is_none());
    assert!(Json::parse(&b"tru"[..3]).is_none());
    assert!(Json::parse(&b"-"[..1]).is_none());
    assert!(Json::parse(&b"1."[..2]).is_none());
    assert!(Json::parse(&b"1e"[..2]).is_none());
    assert!(Json::parse(&b"\"a\\"[..3]).is_none());
    assert!(Json::parse(&b"\"\\u12"[..5]).is_none());
}

#[test]
fn an_embedded_nul_inside_the_length_is_rejected() {
    assert!(Json::parse(b"[1]\0").is_none());
    assert!(Json::parse(b"\"a\0b\"").is_none());
}

#[test]
fn a_utf8_byte_order_mark_is_skipped() {
    let j = Json::parse(b"\xef\xbb\xbf{\"a\":1}").unwrap();
    assert!(j.is_object());
    assert_eq!(j.get("a").int_or(0), 1);
    assert!(Json::parse(b"\xef\xbb\xbf  [] ").unwrap().is_array());
    assert!(!parses(b"\xef\xbb\xbf"));
    assert!(!parses(b"\xef\xbb"));
    assert!(!parses(b" \xef\xbb\xbf{}"));
    assert!(!parses(b"\xef\xbb\xbf\xef\xbb\xbf{}"));
}

#[test]
fn numbers_in_every_form() {
    assert_eq!(parsed_number("0"), 0.0);
    assert_eq!(parsed_number("-0"), 0.0);
    assert_eq!(parsed_number("7"), 7.0);
    assert_eq!(parsed_number("-42"), -42.0);
    assert_eq!(parsed_number("3.25"), 3.25);
    assert_eq!(parsed_number("-0.5"), -0.5);
    assert_eq!(parsed_number("1e3"), 1000.0);
    assert_eq!(parsed_number("1E3"), 1000.0);
    assert_eq!(parsed_number("1e+3"), 1000.0);
    assert_eq!(parsed_number("25e-2"), 0.25);
    assert_eq!(parsed_number("-1.5E-1"), -0.15);
    assert_eq!(parsed_number("0e0"), 0.0);
    assert!(parsed_number("1e400").is_nan());
    assert_eq!(parsed_number("1e-400"), 0.0);
    assert_eq!(parsed_number("9007199254740993"), 9007199254740992.0);
    assert!(parsed_number("123456789012345678901234567890") > 1.2e29);
}

#[test]
fn malformed_numbers_are_rejected() {
    let bad: [&[u8]; 22] = [
        b"01", b"-01", b"00", b"+1", b".5", b"-.5", b"1.", b"1.e3", b"1e", b"1e+", b"1e-", b"-", b"--1", b"0x10", b"1.2.3",
        b"1e2e3", b"1e400", b"-1e400", b"[1e999]", b"- 1", b"1_000", b"\xd9\xa1",
    ];
    for b in bad {
        assert!(!parses(b), "accepted: {}", String::from_utf8_lossy(b));
    }
}

#[test]
fn string_escapes() {
    assert_eq!(obj("\"q\\\" b\\\\ s\\/ \\b\\f\\n\\r\\t\"").str(), Some("q\" b\\ s/ \x08\x0c\n\r\t"));
    assert_eq!(obj("\"\\u0041\\u00e9\\u20AC\\u20ac\"").str(), Some("A\u{e9}\u{20ac}\u{20ac}"));
    assert_eq!(obj("\"\\u007f\\u0080\\u07ff\\u0800\\uffff\"").str(), Some("\x7f\u{80}\u{7ff}\u{800}\u{ffff}"));
}

#[test]
fn raw_utf8_passes_through_strings() {
    assert_eq!(obj("\"caf\u{e9} \u{1F600} \u{4e2d}\"").str(), Some("caf\u{e9} \u{1F600} \u{4e2d}"));
    assert_eq!(obj("{\"cl\u{e9}\":1}").get("cl\u{e9}").int_or(0), 1);
}

#[test]
fn surrogate_pairs_decode_to_one_code_point() {
    assert_eq!(obj("\"\\ud83d\\ude00\"").str(), Some("\u{1F600}"));
    assert_eq!(obj("\"\\uD834\\uDD1E!\"").str(), Some("\u{1D11E}!"));
    assert_eq!(obj("\"\\udbff\\udfff\"").str(), Some("\u{10FFFF}"));
}

#[test]
fn an_escaped_nul_becomes_the_replacement_character() {
    assert_eq!(obj("\"a\\u0000b\"").str(), Some("a\u{FFFD}b"));
}

#[test]
fn lone_surrogates_become_the_replacement_character() {
    assert_eq!(obj("\"a\\ud83db\"").str(), Some("a\u{FFFD}b"));
    assert_eq!(obj("\"\\ude00\"").str(), Some("\u{FFFD}"));
    assert_eq!(obj("\"\\ud83d\"").str(), Some("\u{FFFD}"));
    assert_eq!(obj("\"\\ud83d\\n\"").str(), Some("\u{FFFD}\n"));
    // A high surrogate followed by a \u that is not a low surrogate is rejected outright.
    assert!(!parses(b"\"\\ud83d\\u0041\""));
    assert!(!parses(b"\"\\ud83d\\ud83d\""));
}

#[test]
fn bad_escapes_and_control_characters_are_rejected() {
    let bad: [&[u8]; 13] = [
        b"\"\\x41\"", b"\"\\a\"", b"\"\\'\"", b"\"\\u12\"", b"\"\\u12G4\"", b"\"\\uzzzz\"", b"\"\\U0041\"", b"\"tab\there\"",
        b"\"line\nbreak\"", b"\"\x01\"", b"\"\x1f\"", b"\"\\\"", b"\"\\ud83d\\uZZZZ\"",
    ];
    for b in bad {
        assert!(!parses(b), "accepted: {}", String::from_utf8_lossy(b));
    }
    assert!(parses(b"\"\x7f\""));
}

#[test]
fn duplicate_keys_keep_the_last_value() {
    let j = obj("{\"a\":1,\"b\":2,\"a\":3}");
    assert_eq!(j.count(), 2);
    assert_eq!(j.get("a").int_or(0), 3);
    assert_eq!(j.key(0), Some("a"));
}

#[test]
fn deep_nesting_is_bounded() {
    let ok = format!("{}{}", "[".repeat(100), "]".repeat(100));
    assert!(parses(ok.as_bytes()));
    let deep = format!("{}{}", "[".repeat(100000), "]".repeat(100000));
    assert!(!parses(deep.as_bytes()));
    assert!(!parses("[".repeat(100000).as_bytes()));
}

#[test]
fn nesting_limit_boundary() {
    // 512 nested containers with a value inside still parse; 600 do not.
    assert!(parses(format!("{}1{}", "[".repeat(512), "]".repeat(512)).as_bytes()));
    assert!(!parses(format!("{}1{}", "[".repeat(600), "]".repeat(600)).as_bytes()));
    assert!(!parses(format!("{}1{}", "{\"k\":".repeat(600), "}".repeat(600)).as_bytes()));
}

#[test]
fn large_arrays_and_objects_parse() {
    let text = format!("[{}]", (0..5000).map(|i| i.to_string()).collect::<Vec<_>>().join(","));
    let j = obj(&text);
    assert_eq!(j.count(), 5000);
    assert_eq!(j.at(4999).int_or(-1), 4999);
    assert_eq!(j.serialize(false), text);

    let text = format!("{{{}}}", (0..500).map(|i| format!("\"k{i}\":{i}")).collect::<Vec<_>>().join(","));
    let j = obj(&text);
    assert_eq!(j.count(), 500);
    assert_eq!(j.get("k321").int_or(-1), 321);
    assert_eq!(j.key(499), Some("k499"));
}

#[test]
fn constructors_make_each_type() {
    assert!(Json::null().is_null());
    assert!(Json::from(true).bool_is(true));
    assert!(Json::from(false).bool_is(false));
    assert_eq!(Json::from(2.5).num(), Some(2.5));
    assert_eq!(Json::from("x").str(), Some("x"));
    // json_string(NULL) made "": the nearest is an empty string.
    assert_eq!(Json::string("").str(), Some(""));
    assert!(Json::string_or_null(None).is_null());
    assert_eq!(Json::string_or_null(Some("y")).str(), Some("y"));
    let a = Json::array();
    assert!(a.is_array() && a.count() == 0);
    let o = Json::object();
    assert!(o.is_object() && o.count() == 0);
}

#[test]
fn json_string_copies_its_input() {
    let mut buf = String::from("abc");
    let s = Json::from(buf.as_str());
    buf.replace_range(0..1, "z");
    assert_eq!(s.str(), Some("abc"));
}

#[test]
fn array_push_takes_ownership_and_grows() {
    let mut a = Json::array();
    for i in 0..100 {
        a.push(i);
    }
    a.push(Json::Null);
    assert_eq!(a.count(), 101);
    assert_eq!(a.at(0).int_or(-1), 0);
    assert_eq!(a.at(99).int_or(-1), 99);
    assert!(a.at(100).is_null());
    assert!(!std::ptr::eq(a.at(100), a.at(101)));
    // Pushing onto a non-array does nothing.
    let mut o = Json::object();
    o.push("dropped");
    assert_eq!(o.count(), 0);
}

#[test]
fn object_set_keeps_insertion_order_and_replaces() {
    let mut o = Json::object();
    o.set("z", 1);
    o.set("a", 2);
    o.set("m", 3);
    o.set("a", "replaced");
    assert_eq!(o.count(), 3);
    assert_eq!(o.key(0), Some("z"));
    assert_eq!(o.key(1), Some("a"));
    assert_eq!(o.key(2), Some("m"));
    assert_eq!(o.key(3), None);
    assert_eq!(o.get("a").str(), Some("replaced"));
    o.set("n", Json::Null);
    assert_eq!(o.count(), 4);
    assert!(o.get("n").is_null());
    // A NULL key has no Rust counterpart.
    let mut a = Json::array();
    a.set("k", 1);
    assert_eq!(a.count(), 0);
    for i in 0..50 {
        o.set(&format!("k{i}"), i);
    }
    assert_eq!(o.count(), 54);
    assert_eq!(o.get("k49").int_or(-1), 49);
}

#[test]
fn object_set_copies_the_key() {
    let mut key = String::from("name");
    let mut o = Json::object();
    o.set(&key, 1);
    key.replace_range(0..1, "g");
    assert_eq!(o.key(0), Some("name"));
    assert_eq!(o.get("name").int_or(0), 1);
}

#[test]
fn object_remove() {
    let mut o = obj("{\"a\":1,\"b\":[2],\"c\":3}");
    o.remove("b");
    assert_eq!(o.count(), 2);
    assert_eq!(o.key(0), Some("a"));
    assert_eq!(o.key(1), Some("c"));
    assert!(o.get("b").is_null());
    o.remove("missing");
    assert_eq!(o.count(), 2);
    o.remove("c");
    o.remove("a");
    assert_eq!(o.count(), 0);
    o.remove("a");
    o.set("x", true);
    assert_eq!(o.count(), 1);
    let mut a = obj("[1]");
    a.remove("0");
    assert_eq!(a.count(), 1);
}

#[test]
fn object_merge_replaces_and_adds() {
    let mut into = obj("{\"a\":1,\"b\":{\"x\":1},\"c\":3}");
    let from = obj("{\"b\":{\"y\":2},\"d\":[4],\"a\":null}");
    into.merge(&from);
    assert_eq!(into.serialize(false), "{\"a\":null,\"b\":{\"y\":2},\"c\":3,\"d\":[4]}");
    // The merged values are copies, so dropping the source leaves them intact.
    drop(from);
    assert_eq!(into.get("b").get("y").int_or(0), 2);
    into.merge(&obj("[1]"));
    into.merge(&Json::Null);
    assert_eq!(into.count(), 4);
    let mut target = Json::array();
    target.merge(&obj("{\"k\":1}"));
    assert_eq!(target.count(), 0);
}

#[test]
fn clone_is_deep_and_equal() {
    let src = obj("{\"s\":\"t\",\"n\":1.5,\"b\":false,\"z\":null,\"a\":[1,[2,{\"k\":\"v\"}]],\"o\":{}}");
    let mut copy = src.clone();
    assert!(src.equal(&copy));
    assert_eq!(src.serialize(false), copy.serialize(false));
    copy.get_mut("a").unwrap().at_mut(1).unwrap().at_mut(1).unwrap().set("k", "changed");
    assert_eq!(src.get("a").at(1).at(1).get("k").str(), Some("v"));
    assert!(!src.equal(&copy));
    // Cloning the shared null yields a value the caller owns.
    let empty = Json::object();
    let missing = empty.get("x").clone();
    assert!(missing.is_null());
    assert!(!std::ptr::eq(&missing, empty.get("x")));
}

#[test]
fn subscripts_never_fail() {
    let o = obj("{\"a\":[1],\"s\":\"x\"}");
    let shared = o.get("missing");
    assert!(shared.is_null());
    assert!(std::ptr::eq(shared, &NULL));
    assert!(std::ptr::eq(o.get("a").get("a"), &NULL));
    assert!(std::ptr::eq(o.get("s").get("x"), &NULL));
    assert!(std::ptr::eq(o.get("x").get("y").get("z"), &NULL));
    assert!(std::ptr::eq(o.at(0), &NULL));
    assert!(std::ptr::eq(o.get("a").at(1), &NULL));
    assert!(std::ptr::eq(o.get("a").at(usize::MAX), &NULL));
    assert_eq!(o.get("a").at(0).int_or(0), 1);
    assert!(o.get("missing").is_null());
}

#[test]
fn count_and_key_on_every_type() {
    let o = obj("{\"a\":1}");
    let a = obj("[1,2,3]");
    assert_eq!(o.count(), 1);
    assert_eq!(a.count(), 3);
    assert_eq!(Json::from("abc").count(), 0);
    assert_eq!(Json::from(3).count(), 0);
    assert_eq!(o.key(0), Some("a"));
    assert_eq!(o.key(1), None);
    assert_eq!(a.key(0), None);
}

#[test]
fn type_predicates() {
    let (o, a, n, s) = (Json::object(), Json::array(), Json::null(), Json::from(""));
    assert!(n.is_null());
    assert!(!s.is_null());
    assert!(!o.is_null());
    assert!(o.is_object());
    assert!(!a.is_object());
    assert!(a.is_array());
    assert!(!o.is_array());
}

#[test]
fn string_accessors_on_wrong_types() {
    let j = obj("{\"s\":\"x\",\"e\":\"\",\"n\":1,\"b\":true,\"z\":null,\"a\":[\"x\"]}");
    assert_eq!(j.get("s").str(), Some("x"));
    assert_eq!(j.get("e").str(), Some(""));
    for k in ["n", "b", "z", "a", "missing"] {
        assert_eq!(j.get(k).str(), None);
    }
    assert_eq!(j.get("s").str_nonempty(), Some("x"));
    assert_eq!(j.get("e").str_nonempty(), None);
    assert_eq!(j.get("n").str_nonempty(), None);
    assert_eq!(j.get("s").str_or("fb"), "x");
    assert_eq!(j.get("e").str_or("fb"), "");
    assert_eq!(j.get("n").str_or("fb"), "fb");
    assert_eq!(j.get("missing").str_or("fb"), "fb");
    assert_eq!(j.get("s").dup_str().as_deref(), Some("x"));
    assert_eq!(j.get("e").dup_str().as_deref(), Some(""));
    assert_eq!(j.get("n").dup_str(), None);
    assert_eq!(j.get("s").dup_nonempty().as_deref(), Some("x"));
    assert_eq!(j.get("e").dup_nonempty(), None);
    assert_eq!(j.get("n").dup_nonempty(), None);
    assert_eq!(j.get("missing").dup_str(), None);
}

#[test]
fn dup_strings_skips_non_strings() {
    let a = obj("[\"a\",1,null,\"\",{\"x\":\"y\"},[\"z\"],true,\"b\"]");
    assert_eq!(a.dup_strings(), vec!["a", "", "b"]);
    assert!(Json::array().dup_strings().is_empty());
    let o = obj("{\"a\":\"x\"}");
    assert!(o.dup_strings().is_empty());
    assert!(o.get("missing").dup_strings().is_empty());
}

#[test]
fn number_accessors() {
    let j = obj("{\"n\":2.5,\"s\":\"3\",\"b\":true,\"z\":null}");
    assert_eq!(j.get("n").num(), Some(2.5));
    for k in ["s", "b", "z", "missing"] {
        assert_eq!(j.get(k).num(), None);
    }
    assert_eq!(j.get("n").num_or(9.0), 2.5);
    assert_eq!(j.get("s").num_or(9.0), 9.0);
    assert_eq!(NULL.num_or(-3.0), -3.0);
}

#[test]
fn int_or_accepts_only_whole_numbers_in_range() {
    let n = |d: f64, fb: i32| Json::from(d).int_or(fb);
    assert_eq!(n(42.0, -1), 42);
    assert_eq!(n(-7.0, 0), -7);
    assert_eq!(n(0.0, 5), 0);
    assert_eq!(n(-0.0, 5), 0);
    assert_eq!(n(2147483647.0, 0), 2147483647);
    assert_eq!(n(-2147483648.0, 0), i32::MIN);
    assert_eq!(n(2147483648.0, -1), -1);
    assert_eq!(n(-2147483649.0, -1), -1);
    assert_eq!(n(1e300, -1), -1);
    assert_eq!(n(1.5, -1), -1);
    assert_eq!(n(-0.0001, -1), -1);
    assert_eq!(n(f64::INFINITY, -1), -1);
    assert_eq!(n(f64::NEG_INFINITY, -1), -1);
    assert_eq!(n(f64::NAN, -1), -1);
    assert_eq!(Json::from("12").int_or(-1), -1);
    assert_eq!(Json::from(true).int_or(-1), -1);
    assert_eq!(NULL.int_or(77), 77);
    assert_eq!(obj("1e2").int_or(-1), 100);
    assert_eq!(obj("3.0").int_or(-1), 3);
}

#[test]
fn bool_accessors() {
    let (t, f, n, one, s) = (Json::from(true), Json::from(false), Json::null(), Json::from(1), Json::from("true"));
    assert!(t.bool_is(true));
    assert!(!t.bool_is(false));
    assert!(f.bool_is(false));
    assert!(!f.bool_is(true));
    assert!(!n.bool_is(false));
    assert!(!n.bool_is(true));
    assert!(!one.bool_is(true));
    assert!(!s.bool_is(true));
    assert_eq!(t.bool_tristate(), 1);
    assert_eq!(f.bool_tristate(), 0);
    assert_eq!(n.bool_tristate(), -1);
    assert_eq!(one.bool_tristate(), -1);
    assert_eq!(s.bool_tristate(), -1);
}

#[test]
fn is_set_follows_javascript_truthiness() {
    let j = obj("{\"t\":true,\"f\":false,\"z\":null,\"n0\":0,\"n1\":1,\"neg\":-0.5,\"s\":\"x\",\"e\":\"\",\"zero\":\"0\",\"a\":[],\"o\":{}}");
    for k in ["t", "n1", "neg", "s", "zero", "a", "o"] {
        assert!(j.get(k).is_set(), "{k}");
    }
    for k in ["f", "z", "n0", "e", "missing"] {
        assert!(!j.get(k).is_set(), "{k}");
    }
}

#[test]
fn setters() {
    let mut o = Json::object();
    o.set_str("s", Some("v"));
    o.set_str("skipped", None);
    o.set_num("n", 3.0);
    o.set_bool("b", false);
    assert_eq!(o.count(), 3);
    assert!(o.get("skipped").is_null());
    o.set_str("s", Some("w"));
    o.set_str("s", None);
    assert_eq!(o.get("s").str(), Some("w"));
    o.set_num("s", 4.0);
    assert_eq!(o.get("s").int_or(0), 4);
    assert_eq!(o.count(), 3);
    assert_eq!(o.serialize(false), "{\"s\":4,\"n\":3,\"b\":false}");
    let mut a = Json::array();
    a.set_str("x", Some("y"));
    assert_eq!(a.count(), 0);
}

#[test]
fn equal_compares_structure_not_order() {
    let a = obj("{\"x\":1,\"y\":[true,null,\"s\"],\"z\":{\"k\":2}}");
    let b = obj("{\"z\":{\"k\":2},\"y\":[true,null,\"s\"],\"x\":1.0}");
    assert!(a.equal(&b));
    assert!(b.equal(&a));
    assert!(a.equal(&a));
    assert!(!a.equal(&obj("{\"x\":1,\"y\":[true,null,\"s\"],\"z\":{\"k\":3}}")));
    let d = obj("{\"x\":1,\"y\":[true,null,\"s\"]}");
    assert!(!a.equal(&d));
    assert!(!d.equal(&a));
    assert!(!a.equal(&obj("{\"x\":1,\"y\":[true,null,\"s\"],\"w\":{\"k\":2}}")));
}

#[test]
fn equal_on_scalars_and_null() {
    let one = Json::from(1);
    assert!(one.equal(&Json::from(1)));
    assert!(!one.equal(&Json::from(2)));
    assert!(!one.equal(&Json::from("1")));
    assert!(!Json::from(true).equal(&Json::from(false)));
    assert!(!Json::from(true).equal(&one));
    assert!(Json::null().equal(&NULL));
    assert!(NULL.equal(&NULL));
    assert!(!NULL.equal(&Json::from(false)));
    assert!(!obj("[1,2]").equal(&obj("[2,1]")));
    assert!(!obj("[1,2]").equal(&obj("[1]")));
    assert!(!Json::object().equal(&Json::array()));
    assert!(Json::from(0.0).equal(&Json::from(-0.0)));
    assert!(!Json::from("caf\u{e9}").equal(&Json::from("cafe")));
}

#[test]
fn serialize_scalars() {
    assert_eq!(NULL.serialize(false), "null");
    assert_eq!(Json::null().serialize(false), "null");
    assert_eq!(Json::from(true).serialize(false), "true");
    assert_eq!(Json::from(false).serialize(false), "false");
    assert_eq!(Json::from("").serialize(false), "\"\"");
    assert_eq!(Json::array().serialize(true), "[]");
    assert_eq!(Json::object().serialize(true), "{}");
}

#[test]
fn numbers_json_cannot_hold_serialize_as_null() {
    let v = Json::Array(vec![f64::NAN.into(), f64::INFINITY.into(), f64::NEG_INFINITY.into()]);
    assert_eq!(v.serialize(false), "[null,null,null]");
}

#[test]
#[allow(clippy::approx_constant)]
fn serialize_numbers_as_integers_or_shortest_fractions() {
    let cases: [(f64, &str); 20] = [
        (0.0, "0"),
        (-0.0, "0"),
        (1.0, "1"),
        (-1.0, "-1"),
        (42.0, "42"),
        (1700000000123.0, "1700000000123"),
        (999999999999999.0, "999999999999999"),
        (-999999999999999.0, "-999999999999999"),
        (1e15, "1e+15"),
        (0.5, "0.5"),
        (-2.25, "-2.25"),
        (0.1, "0.1"),
        (0.3, "0.3"),
        (1.0 / 3.0, "0.3333333333333333"),
        (3.14159, "3.14159"),
        (1e-7, "1e-07"),
        (1.5e300, "1.5e+300"),
        (123.456, "123.456"),
        (2147483648.0, "2147483648"),
        (0.1 + 0.2, "0.30000000000000004"),
    ];
    for (d, text) in cases {
        assert_eq!(Json::from(d).serialize(false), text, "{d:?}");
    }
}

#[test]
fn serialized_numbers_round_trip() {
    #[allow(clippy::excessive_precision)]
    let values =
        [0.1, 1.0 / 3.0, 2.0 / 3.0, 1e-300, 4.9e-324, 1.7976931348623157e308, 123456.789, -98765.4321e-5, 1e15, 9007199254740993.0];
    for v in values {
        let text = Json::from(v).serialize(false);
        let back = parse(&text).unwrap();
        assert_eq!(back.num_or(f64::NAN), v, "{text}");
    }
}

#[test]
fn serialize_escapes_strings() {
    assert_eq!(Json::from("q\" b\\ / \x08\x0c\n\r\t").serialize(false), "\"q\\\" b\\\\ / \\b\\f\\n\\r\\t\"");
    assert_eq!(Json::from("\x01\x1f\x7f").serialize(false), "\"\\u0001\\u001f\x7f\"");
    // Non-ASCII is written as raw UTF-8, not \u escapes.
    assert_eq!(Json::from("caf\u{e9} \u{1F600}").serialize(false), "\"caf\u{e9} \u{1F600}\"");
    let mut v = Json::object();
    v.set_num("k\"\n", 1.0);
    assert_eq!(v.serialize(false), "{\"k\\\"\\n\":1}");
}

#[test]
fn strings_round_trip_through_serialization() {
    for s in ["", "plain", "\"\\/", "\x08\x0c\n\r\t", "\x01\x02\x1e\x1f", "caf\u{e9}", "\u{1F600}\u{20ac}", "</script>"] {
        let text = Json::from(s).serialize(false);
        assert_eq!(parse(&text).unwrap().str(), Some(s));
    }
}

#[test]
fn serialize_keeps_insertion_order_unless_sorted() {
    let mut o = Json::object();
    o.set_num("b", 1.0);
    o.set_num("a", 2.0);
    o.set_num("C", 3.0);
    let mut inner = Json::object();
    inner.set_num("z", 1.0);
    inner.set_num("y", 2.0);
    o.set("_", inner);
    assert_eq!(o.serialize(false), "{\"b\":1,\"a\":2,\"C\":3,\"_\":{\"z\":1,\"y\":2}}");
    assert_eq!(o.serialize(true), "{\"C\":3,\"_\":{\"y\":2,\"z\":1},\"a\":2,\"b\":1}");
}

#[test]
fn sorted_serialization_makes_equal_values_equal_bytes() {
    let sa = obj("{\"b\":[{\"y\":1,\"x\":2}],\"a\":null}").serialize(true);
    let sb = obj("{\"a\":null,\"b\":[{\"x\":2,\"y\":1}]}").serialize(true);
    assert_eq!(sa, sb);
    assert_eq!(sa, "{\"a\":null,\"b\":[{\"x\":2,\"y\":1}]}");
    // Sorting is by bytes, so UTF-8 keys come after ASCII.
    assert_eq!(obj("{\"\u{e9}\":1,\"z\":2,\"aa\":3,\"a\":4}").serialize(true), "{\"a\":4,\"aa\":3,\"z\":2,\"\u{e9}\":1}");
}

#[test]
fn parse_then_serialize_is_stable() {
    assert_eq!(
        roundtrip(" [ 1 , 2.5 , -3e2 , \"\\u0041\" , true , false , null , { } , [ ] ] ").as_deref(),
        Some("[1,2.5,-300,\"A\",true,false,null,{},[]]")
    );
    assert_eq!(roundtrip("{\"a\":{\"b\":{\"c\":[[[]]]}}}").as_deref(), Some("{\"a\":{\"b\":{\"c\":[[[]]]}}}"));
    assert_eq!(roundtrip("\"\\ud83d\\ude00\"").as_deref(), Some("\"\u{1F600}\""));
    assert_eq!(roundtrip("1.0").as_deref(), Some("1"));
    assert_eq!(roundtrip("-0").as_deref(), Some("0"));
    assert_eq!(roundtrip("1E2").as_deref(), Some("100"));
    assert_eq!(roundtrip("\"\\/\"").as_deref(), Some("\"/\""));
}

#[test]
fn pretty_output_is_indented_and_sorted() {
    let j = obj("{\"b\":[1,{\"y\":true,\"x\":null}],\"a\":\"s\",\"e\":[],\"o\":{}}");
    assert_eq!(
        j.pretty(),
        "{\n  \"a\": \"s\",\n  \"b\": [\n    1,\n    {\n      \"x\": null,\n      \"y\": true\n    }\n  ],\n  \"e\": [],\n  \"o\": {}\n}"
    );
    assert_eq!(Json::from("x\ny").pretty(), "\"x\\ny\"");
    assert_eq!(NULL.pretty(), "null");
    assert_eq!(Json::array().pretty(), "[]");
}

#[test]
fn pretty_output_parses_back_to_an_equal_value() {
    let j = obj("{\"k\":[1,2,{\"n\":[\"a\",\"b\"]}],\"t\":\"caf\u{e9}\\n\"}");
    assert!(j.equal(&parse(&j.pretty()).unwrap()));
}

#[test]
fn serialize_long_strings() {
    let big: String = (0..70000).map(|i| if i % 100 == 99 { '\n' } else { 'a' }).collect();
    let text = Json::from(big.as_str()).serialize(false);
    assert_eq!(text.len(), 70000 + 700 + 2);
    assert_eq!(parse(&text).unwrap().str(), Some(big.as_str()));
}

#[test]
fn serialize_bounded_measures_before_writing() {
    // Not a C test of its own: json_serialize_bounded backs the client's 1 MiB request limit (core_api_tests).
    let j = obj("{\"a\":[1,\"x\\n\"],\"b\":null}");
    let full = j.serialize(false);
    assert_eq!(j.serialize_bounded(false, full.len()).as_deref(), Some(full.as_str()));
    assert_eq!(j.serialize_bounded(false, full.len() - 1), None);
    assert_eq!(j.serialize_bounded(false, usize::MAX).as_deref(), Some(full.as_str()));
}

/// core_tests.c: test_json_round_trips.
#[test]
fn json_round_trips() {
    let j = obj("{\"b\":[1,2.5,\"x\\u00e9\\ud83d\\ude00\",null,true],\"a\":{\"z\":-0.001,\"y\":1e21}}");
    let s = j.serialize(true);
    assert_eq!(s, "{\"a\":{\"y\":1e+21,\"z\":-0.001},\"b\":[1,2.5,\"x\u{e9}\u{1F600}\",null,true]}");
    assert!(j.equal(&parse(&s).unwrap()));
    for bad in ["{\"a\":}", "[1,]", "", "nul", "{} x"] {
        assert!(parse(bad).is_none(), "{bad}");
    }
}
