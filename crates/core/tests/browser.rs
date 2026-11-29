//! Port of tests/core_browser_tests.c: the shared browser's event stream parser, base64, tabs, frame fitting, pointer
//! mapping, keys and input queue.

use briareus_core::browser::*;
use briareus_core::json::Json;

// MARK: - Server-sent events

#[derive(Default)]
struct Seen {
    events: Vec<String>,
    datas: Vec<Vec<u8>>,
}

impl Seen {
    fn data(&self, i: usize) -> &str {
        std::str::from_utf8(&self.datas[i]).unwrap()
    }
}

fn feed_into(p: &mut SseParser, bytes: &[u8], seen: &mut Seen) {
    p.feed(bytes, &mut |event, data| {
        if seen.events.len() < 16 {
            seen.events.push(event.to_string());
            seen.datas.push(data.to_vec());
        }
    });
}

fn feed_all(text: &str, piece: usize) -> Seen {
    let mut seen = Seen::default();
    let mut p = SseParser::new();
    for chunk in text.as_bytes().chunks(piece) {
        feed_into(&mut p, chunk, &mut seen);
    }
    seen
}

#[test]
fn bounded_stream_overflow_is_observable() {
    let mut p = SseParser::new();
    p.limit = 32;
    let mut seen = Seen::default();
    feed_into(&mut p, b"data: 0123456789012345678901234567890123456789\n\ndata: ok\n\n", &mut seen);
    assert!(p.dropped);
    assert_eq!(seen.events.len(), 1);
    assert_eq!(seen.data(0), "ok");
    assert!(p.pending_line_len() <= p.limit);
    let mut p = SseParser::new();
    p.limit = 32;
    let mut seen = Seen::default();
    feed_into(&mut p, b"data: 01234567890123456789\ndata: 01234567890123456789\n\n", &mut seen);
    assert!(p.dropped);
    assert_eq!(seen.events.len(), 0);
}

#[test]
fn events_carry_their_name_and_data() {
    let s = feed_all("event: tabs\ndata: {\"tabs\":[]}\n\nevent: frame\ndata: {\"data\":\"QQ==\"}\n\n", 1000);
    assert_eq!(s.events.len(), 2);
    assert_eq!(s.events[0], "tabs");
    assert_eq!(s.data(0), "{\"tabs\":[]}");
    assert_eq!(s.events[1], "frame");
    assert_eq!(s.data(1), "{\"data\":\"QQ==\"}");
}

#[test]
fn events_survive_being_fed_a_byte_at_a_time_with_any_line_end() {
    let texts = [
        "event: a\r\ndata: 1\r\n\r\nevent: b\r\ndata: 2\r\n\r\n",
        "event: a\rdata: 1\r\revent: b\rdata: 2\r\r",
        "event: a\ndata: 1\n\nevent: b\ndata: 2\n\n",
    ];
    for text in texts {
        for piece in 1..=3 {
            let s = feed_all(text, piece);
            assert_eq!(s.events.len(), 2, "{text:?} by {piece}");
            assert_eq!(s.events[0], "a");
            assert_eq!(s.data(0), "1");
            assert_eq!(s.events[1], "b");
            assert_eq!(s.data(1), "2");
        }
    }
}

#[test]
fn pings_and_unknown_fields_are_skipped_and_data_lines_join() {
    let s = feed_all(": ping\n\nid: 4\nretry: 100\ndata:first\ndata: second\n\ndata\n\n", 7);
    assert_eq!(s.events.len(), 2);
    assert_eq!(s.events[0], "message");
    assert_eq!(s.data(0), "first\nsecond");
    // `data` with no colon is an empty line of data.
    assert_eq!(s.events[1], "message");
    assert_eq!(s.data(1), "");
}

#[test]
fn an_event_without_data_or_without_its_blank_line_is_not_emitted() {
    assert_eq!(feed_all("event: closed\n\nevent: frame\ndata: {}", 4).events.len(), 0);
    // The name does not leak into the next event.
    let s = feed_all("event: tabs\n\ndata: x\n\n", 100);
    assert_eq!(s.events.len(), 1);
    assert_eq!(s.events[0], "message");
}

#[test]
fn a_long_frame_line_arrives_whole() {
    let n = 300000usize;
    let mut text = String::from("event: frame\ndata: ");
    text.extend((0..n).map(|i| (b'A' + (i % 26) as u8) as char));
    text.push_str("\n\n");
    let s = feed_all(&text, 16384);
    assert_eq!(s.events.len(), 1);
    assert_eq!(s.datas[0].len(), n);
    assert!(s.datas[0][0] == b'A' && s.datas[0][n - 1] == b'A' + ((n - 1) % 26) as u8);
}

#[test]
fn base64_decodes_with_and_without_padding() {
    assert_eq!(base64_decode(b"aGVsbG8=").as_deref(), Some(&b"hello"[..]));
    assert_eq!(base64_decode(b"aGVsbG8").as_deref(), Some(&b"hello"[..]));
    assert_eq!(base64_decode(b"/9j/").as_deref(), Some(&[0xFF, 0xD8, 0xFF][..]));
    assert_eq!(base64_decode(b"").as_deref(), Some(&[][..]));
    assert_eq!(base64_decode(b"aGV*bG8="), None);
    assert_eq!(base64_decode(b"a"), None);
    // base64_decode(NULL) has no counterpart: a slice is never null.
}

// MARK: - State

#[test]
fn tabs_and_the_active_one_are_read_from_an_event() {
    let mut s = BrowserState::default();
    let j = Json::parse_str("{\"tabs\":[{\"id\":\"t1\",\"url\":\"https://a.test/\",\"title\":\"A\"},{\"id\":\"\"},{\"id\":\"t2\",\"url\":\"about:blank\"}],\"active\":\"t2\"}").unwrap();
    s.read(&j);
    assert_eq!(s.tabs.len(), 2);
    assert_eq!(s.tabs[0].id, "t1");
    assert_eq!(s.tabs[0].title, "A");
    assert_eq!(s.tabs[1].id, "t2");
    assert_eq!(s.tabs[1].title, "");
    assert_eq!(s.active_tab().unwrap().url, "about:blank");
    assert!(!s.on && !s.running);
    // A record says whether it is on and up; one without tabs keeps them.
    s.read(&Json::parse_str("{\"on\":true,\"running\":true,\"active\":null}").unwrap());
    assert!(s.on && s.running);
    assert_eq!(s.tabs.len(), 2);
    assert!(s.active.is_none());
    assert!(s.active_tab().is_none());
    s = BrowserState::default();
    assert_eq!(s.tabs.len(), 0);
}

#[test]
fn a_session_says_whether_its_browser_is_on_and_up() {
    let on = |text: &str| browser_session_on(&Json::parse_str(text).unwrap());
    assert_eq!(on("{\"browser\":null}"), (false, false));
    assert!(!on("{}").0);
    assert_eq!(on("{\"browser\":{\"running\":false}}"), (true, false));
    assert_eq!(on("{\"browser\":{\"running\":true}}"), (true, true));
    assert_eq!(browser_session_on(&Json::Null), (false, false));
}

// MARK: - Drawing and pointing

#[test]
fn a_frame_fits_its_area_without_stretching_or_growing() {
    let r = browser_fit(1000, 500, 1280, 720);
    assert_eq!((r.right - r.left, r.bottom - r.top, r.left, r.top), (888, 500, 56, 0));
    let r = browser_fit(1000, 1000, 1280, 720);
    assert_eq!((r.right - r.left, r.bottom - r.top, r.top), (1000, 562, 219));
    // A larger area shows it at its own size.
    let r = browser_fit(3000, 2000, 1280, 720);
    assert_eq!((r.right - r.left, r.bottom - r.top, r.left, r.top), (1280, 720, 860, 640));
    let r = browser_fit(0, 500, 1280, 720);
    assert_eq!((r.right, r.bottom), (0, 0));
    assert_eq!(browser_fit(500, 500, 0, 720).right, 0);
}

#[test]
fn a_view_point_maps_back_to_the_page() {
    // 640 × 360 for a 1280 × 720 page
    let drawn = BrowserRect { left: 100, top: 50, right: 740, bottom: 410 };
    let (x, y) = browser_page_point(&drawn, 1280, 720, 100, 50).unwrap();
    assert!((0.0..2.0).contains(&x) && (0.0..2.0).contains(&y));
    let (x, y) = browser_page_point(&drawn, 1280, 720, 420, 230).unwrap();
    assert!(x > 640.0 && x < 642.0 && y > 360.0 && y < 362.0);
    let (x, y) = browser_page_point(&drawn, 1280, 720, 739, 409).unwrap();
    assert!(x < 1280.0 && y < 720.0);
    assert!(browser_page_point(&drawn, 1280, 720, 99, 60).is_none());
    assert!(browser_page_point(&drawn, 1280, 720, 740, 60).is_none());
    assert!(browser_page_point(&drawn, 1280, 720, 200, 410).is_none());
    assert!(browser_page_point(&drawn, 0, 720, 200, 60).is_none());
}

#[test]
fn keys_are_named_as_the_server_takes_them() {
    const VK_RETURN: u32 = 0x0D;
    const VK_BACK: u32 = 0x08;
    const VK_PRIOR: u32 = 0x21;
    const VK_DOWN: u32 = 0x28;
    const VK_F5: u32 = 0x74;
    const VK_SHIFT: u32 = 0x10;
    assert_eq!(browser_key_name(VK_RETURN), Some("Enter"));
    assert_eq!(browser_key_name(VK_BACK), Some("Backspace"));
    assert_eq!(browser_key_name(VK_PRIOR), Some("PageUp"));
    assert_eq!(browser_key_name(VK_DOWN), Some("ArrowDown"));
    assert_eq!(browser_key_name('A' as u32), Some("a"));
    assert_eq!(browser_key_name('Z' as u32), Some("z"));
    assert_eq!(browser_key_name('7' as u32), Some("7"));
    assert_eq!(browser_key_name(VK_F5), None);
    assert_eq!(browser_key_name(VK_SHIFT), None);
}

// MARK: - Input

fn input(text: &str) -> Json {
    Json::parse_str(text).unwrap()
}

#[test]
fn typing_merges_moves_replace_each_other_and_scrolls_add_up() {
    let mut q = BrowserInputs::new();
    q.push(input("{\"type\":\"type\",\"text\":\"he\"}"));
    q.push(input("{\"type\":\"type\",\"text\":\"llo\"}"));
    q.push(input("{\"type\":\"down\",\"x\":1,\"y\":1}"));
    q.push(input("{\"type\":\"move\",\"x\":2,\"y\":2}"));
    q.push(input("{\"type\":\"move\",\"x\":3,\"y\":3}"));
    q.push(input("{\"type\":\"up\",\"x\":3,\"y\":3}"));
    q.push(input("{\"type\":\"key\",\"key\":\"Enter\"}"));
    q.push(input("{\"type\":\"key\",\"key\":\"Enter\"}"));
    // browser_inputs_push(&q, NULL) has no counterpart.
    assert_eq!(q.len(), 6);
    assert_eq!(q.pop().unwrap().get("text").str(), Some("hello"));
    assert_eq!(q.pop().unwrap().get("type").str(), Some("down"));
    assert_eq!(q.pop().unwrap().get("x").int_or(0), 3);
    assert_eq!(q.pop().unwrap().get("type").str(), Some("up"));
    assert_eq!(q.pop().unwrap().get("key").str(), Some("Enter"));
    assert_eq!(q.pop().unwrap().get("key").str(), Some("Enter"));
    assert!(q.pop().is_none());
    q.push(input("{\"type\":\"wheel\",\"x\":5,\"y\":5,\"deltaY\":100}"));
    q.push(input("{\"type\":\"wheel\",\"x\":6,\"y\":6,\"deltaY\":100,\"deltaX\":-20}"));
    assert_eq!(q.len(), 1);
    let j = q.pop().unwrap();
    assert_eq!(j.get("deltaY").int_or(0), 200);
    assert_eq!(j.get("deltaX").int_or(0), -20);
    assert_eq!(j.get("x").int_or(0), 6);
    q.push(input("{\"type\":\"type\",\"text\":\"x\"}"));
    q = BrowserInputs::new();
    assert_eq!(q.len(), 0);
}

#[test]
fn typed_addresses_become_web_urls() {
    let a = |t: &str| browser_address(t);
    assert_eq!(a("example.com").as_deref(), Some("https://example.com"));
    assert_eq!(a("  https://Example.com/a?b=1  ").as_deref(), Some("https://Example.com/a?b=1"));
    assert_eq!(a("http://site.test").as_deref(), Some("http://site.test"));
    assert_eq!(a("example.com:8443/x").as_deref(), Some("https://example.com:8443/x"));
    assert_eq!(a("localhost:3000/login").as_deref(), Some("http://localhost:3000/login"));
    assert_eq!(a("127.0.0.1").as_deref(), Some("http://127.0.0.1"));
    assert_eq!(a("en.wikipedia.org/wiki/Special:Search").as_deref(), Some("https://en.wikipedia.org/wiki/Special:Search"));
    assert_eq!(a("site.test?next=a:b#x:y").as_deref(), Some("https://site.test?next=a:b#x:y"));
    assert_eq!(a("site.test/go?to=https://other.test").as_deref(), Some("https://site.test/go?to=https://other.test"));
    assert_eq!(a("About:Blank").as_deref(), Some("about:blank"));
    for bad in ["", "   ", "file:///C:/x", "chrome://settings", "javascript:alert(1)", "mailto:a@b.c", "two words", "https://"] {
        assert_eq!(a(bad), None, "{bad}");
    }
}
