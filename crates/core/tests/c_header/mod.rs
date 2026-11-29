//! Reads the string macros of the C test fixtures (`tests/fixtures/*.h`) so the Rust suites share them verbatim.
#![allow(dead_code)]

/// The value of `#define name "..." "..."` in `header`: adjacent literals concatenated, C escapes decoded, and other
/// macros of the same header it names expanded. Panics when the macro is missing.
pub fn macro_text(header: &str, name: &str) -> String {
    let start = header
        .lines()
        .position(|l| {
            let mut words = l.split_whitespace();
            words.next() == Some("#define") && words.next() == Some(name)
        })
        .unwrap_or_else(|| panic!("no macro {name}"));
    let mut body = String::new();
    for (k, line) in header.lines().skip(start).enumerate() {
        let mut text = line.trim_end();
        if k == 0 {
            text = text.trim_start().strip_prefix("#define").unwrap().trim_start().strip_prefix(name).unwrap();
        }
        let continued = text.ends_with('\\');
        body.push_str(text.strip_suffix('\\').unwrap_or(text));
        body.push(' ');
        if !continued {
            break;
        }
    }
    let b = body.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'"' => {
                i += 1;
                while b[i] != b'"' {
                    if b[i] == b'\\' {
                        i += 1;
                        match b[i] {
                            b'n' => out.push(b'\n'),
                            b't' => out.push(b'\t'),
                            b'x' => {
                                let hex = std::str::from_utf8(&b[i + 1..i + 3]).unwrap();
                                out.push(u8::from_str_radix(hex, 16).unwrap());
                                i += 2;
                            }
                            c => out.push(c),
                        }
                    } else {
                        out.push(b[i]);
                    }
                    i += 1;
                }
                i += 1;
            }
            c if c.is_ascii_alphabetic() || c == b'_' => {
                let s = i;
                while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                    i += 1;
                }
                let ident = std::str::from_utf8(&b[s..i]).unwrap();
                out.extend_from_slice(macro_text(header, ident).as_bytes());
            }
            _ => i += 1,
        }
    }
    String::from_utf8(out).unwrap()
}

pub const CODE_REVIEWS_H: &str = include_str!("../fixtures/code_reviews.h");
pub const CI_H: &str = include_str!("../fixtures/ci.h");
pub const SSH_APPROVAL_H: &str = include_str!("../fixtures/ssh_approval.h");
pub const STATS_SERVER_H: &str = include_str!("../fixtures/stats/server.h");
pub const STATS_SESSION_H: &str = include_str!("../fixtures/stats/session.h");
