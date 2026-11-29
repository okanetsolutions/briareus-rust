//! Port of core/json.c. Extensible server payloads preserve unknown fields without tying the app to every dashboard
//! release.
//!
//! Objects keep insertion order (setting an existing key replaces its value in place). Subscripts never fail: a missing
//! key, an index past the end, or a subscript of a non-container reads as the shared immutable [`NULL`]. Mutators on
//! the wrong type do nothing, as the C ones freed the value and returned.
//!
//! Serialization matches the C byte for byte: whole numbers below 1e15 print as integers, anything else as the
//! shortest `%.Ng` that reads back to the same double, non-finite numbers as `null`; strings escape `"` `\` and control
//! characters and leave other UTF-8 raw.

use crate::strutil::format_g;
use std::fmt::Write as _;

/// The shared null every failed subscript returns.
pub static NULL: Json = Json::Null;

/// Nesting deeper than this many containers is refused.
const MAX_DEPTH: usize = 512;

/// A JSON value. Equality (`==`) is [`Json::equal`]: structural, with object key order ignored.
#[derive(Clone, Debug, Default)]
pub enum Json {
    #[default]
    Null,
    Bool(bool),
    Number(f64),
    String(String),
    Array(Vec<Json>),
    Object(JsonObject),
}

/// An object's members in insertion order. Keys are unique.
#[derive(Clone, Debug, Default)]
pub struct JsonObject {
    entries: Vec<(String, Json)>,
}

impl JsonObject {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn len(&self) -> usize {
        self.entries.len()
    }
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
    pub fn index_of(&self, key: &str) -> Option<usize> {
        self.entries.iter().position(|(k, _)| k == key)
    }
    pub fn contains_key(&self, key: &str) -> bool {
        self.index_of(key).is_some()
    }
    pub fn get(&self, key: &str) -> Option<&Json> {
        self.index_of(key).map(|i| &self.entries[i].1)
    }
    pub fn get_mut(&mut self, key: &str) -> Option<&mut Json> {
        self.index_of(key).map(move |i| &mut self.entries[i].1)
    }
    /// Replaces the value of an existing key in place, or appends the key.
    pub fn set(&mut self, key: &str, value: Json) {
        match self.index_of(key) {
            Some(i) => self.entries[i].1 = value,
            None => self.entries.push((key.to_string(), value)),
        }
    }
    pub fn remove(&mut self, key: &str) -> Option<Json> {
        self.index_of(key).map(|i| self.entries.remove(i).1)
    }
    pub fn key(&self, index: usize) -> Option<&str> {
        self.entries.get(index).map(|(k, _)| k.as_str())
    }
    pub fn iter(&self) -> impl Iterator<Item = (&str, &Json)> {
        self.entries.iter().map(|(k, v)| (k.as_str(), v))
    }
    pub fn iter_mut(&mut self) -> impl Iterator<Item = (&str, &mut Json)> {
        self.entries.iter_mut().map(|(k, v)| (k.as_str(), v))
    }
    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.entries.iter().map(|(k, _)| k.as_str())
    }
}

impl From<bool> for Json {
    fn from(v: bool) -> Self {
        Json::Bool(v)
    }
}
impl From<f64> for Json {
    fn from(v: f64) -> Self {
        Json::Number(v)
    }
}
impl From<i32> for Json {
    fn from(v: i32) -> Self {
        Json::Number(v as f64)
    }
}
impl From<i64> for Json {
    fn from(v: i64) -> Self {
        Json::Number(v as f64)
    }
}
impl From<u32> for Json {
    fn from(v: u32) -> Self {
        Json::Number(v as f64)
    }
}
impl From<usize> for Json {
    fn from(v: usize) -> Self {
        Json::Number(v as f64)
    }
}
impl From<&str> for Json {
    fn from(v: &str) -> Self {
        Json::String(v.to_string())
    }
}
impl From<String> for Json {
    fn from(v: String) -> Self {
        Json::String(v)
    }
}
impl From<&String> for Json {
    fn from(v: &String) -> Self {
        Json::String(v.clone())
    }
}
impl From<Option<&str>> for Json {
    /// A string, or null for `None` (`json_string_or_null`).
    fn from(v: Option<&str>) -> Self {
        Json::string_or_null(v)
    }
}
impl From<Vec<Json>> for Json {
    fn from(v: Vec<Json>) -> Self {
        Json::Array(v)
    }
}
impl From<JsonObject> for Json {
    fn from(v: JsonObject) -> Self {
        Json::Object(v)
    }
}

impl PartialEq for Json {
    fn eq(&self, other: &Self) -> bool {
        self.equal(other)
    }
}

impl std::ops::Index<&str> for Json {
    type Output = Json;
    fn index(&self, key: &str) -> &Json {
        self.get(key)
    }
}
impl std::ops::Index<usize> for Json {
    type Output = Json;
    fn index(&self, index: usize) -> &Json {
        self.at(index)
    }
}

impl Json {
    // MARK: - Construction

    /// Parses one document; `None` when the bytes are not JSON. Surrounding whitespace is allowed (space, tab, CR, LF),
    /// as is a leading UTF-8 byte order mark; anything else after the value is not.
    pub fn parse(text: &[u8]) -> Option<Json> {
        let text = text.strip_prefix(b"\xEF\xBB\xBF".as_slice()).unwrap_or(text);
        let mut ps = Parser { s: text, p: 0, depth: 0 };
        let v = ps.value()?;
        ps.skip_ws();
        (ps.p == ps.s.len()).then_some(v)
    }
    /// [`Json::parse`] of a string's bytes (`json_parsez`).
    pub fn parse_str(text: &str) -> Option<Json> {
        Self::parse(text.as_bytes())
    }

    pub fn null() -> Json {
        Json::Null
    }
    pub fn array() -> Json {
        Json::Array(Vec::new())
    }
    pub fn object() -> Json {
        Json::Object(JsonObject::new())
    }
    pub fn string(value: impl Into<String>) -> Json {
        Json::String(value.into())
    }
    /// A string, or null when `value` is `None`.
    pub fn string_or_null(value: Option<&str>) -> Json {
        value.map_or(Json::Null, Json::from)
    }

    // MARK: - Mutation

    /// Appends to an array; does nothing to anything else.
    pub fn push(&mut self, value: impl Into<Json>) {
        if let Json::Array(a) = self {
            a.push(value.into());
        }
    }
    /// Sets a key of an object, replacing the value of one that exists; does nothing to anything else.
    pub fn set(&mut self, key: &str, value: impl Into<Json>) {
        if let Json::Object(o) = self {
            o.set(key, value.into());
        }
    }
    /// `json_set_str`: sets the string when there is one, leaving the key alone for `None`.
    pub fn set_str(&mut self, key: &str, value: Option<&str>) {
        if let Some(v) = value {
            self.set(key, Json::from(v));
        }
    }
    pub fn set_num(&mut self, key: &str, value: f64) {
        self.set(key, Json::Number(value));
    }
    pub fn set_bool(&mut self, key: &str, value: bool) {
        self.set(key, Json::Bool(value));
    }
    /// Removes a key of an object, returning its value.
    pub fn remove(&mut self, key: &str) -> Option<Json> {
        match self {
            Json::Object(o) => o.remove(key),
            _ => None,
        }
    }
    /// Copies every key of `from` (an object) into this object, replacing what was there.
    pub fn merge(&mut self, from: &Json) {
        let (Json::Object(into), Json::Object(from)) = (&mut *self, from) else { return };
        for (k, v) in from.iter() {
            into.set(k, v.clone());
        }
    }

    // MARK: - Subscripts

    /// The value of `key`, or the shared null for a missing key or a non-object.
    pub fn get(&self, key: &str) -> &Json {
        match self {
            Json::Object(o) => o.get(key).unwrap_or(&NULL),
            _ => &NULL,
        }
    }
    /// The element at `index`, or the shared null past the end or for a non-array.
    pub fn at(&self, index: usize) -> &Json {
        match self {
            Json::Array(a) => a.get(index).unwrap_or(&NULL),
            _ => &NULL,
        }
    }
    pub fn get_mut(&mut self, key: &str) -> Option<&mut Json> {
        match self {
            Json::Object(o) => o.get_mut(key),
            _ => None,
        }
    }
    pub fn at_mut(&mut self, index: usize) -> Option<&mut Json> {
        match self {
            Json::Array(a) => a.get_mut(index),
            _ => None,
        }
    }
    /// The number of elements or members; 0 for anything else.
    pub fn count(&self) -> usize {
        match self {
            Json::Array(a) => a.len(),
            Json::Object(o) => o.len(),
            _ => 0,
        }
    }
    /// The i-th key of an object, or `None` past the end or for a non-object.
    pub fn key(&self, index: usize) -> Option<&str> {
        match self {
            Json::Object(o) => o.key(index),
            _ => None,
        }
    }
    /// An array's elements; empty for anything else.
    pub fn items(&self) -> &[Json] {
        match self {
            Json::Array(a) => a,
            _ => &[],
        }
    }
    /// An object's members in order; nothing for anything else.
    pub fn entries(&self) -> impl Iterator<Item = (&str, &Json)> {
        self.as_object().into_iter().flat_map(JsonObject::iter)
    }
    pub fn as_array(&self) -> Option<&Vec<Json>> {
        match self {
            Json::Array(a) => Some(a),
            _ => None,
        }
    }
    pub fn as_array_mut(&mut self) -> Option<&mut Vec<Json>> {
        match self {
            Json::Array(a) => Some(a),
            _ => None,
        }
    }
    pub fn as_object(&self) -> Option<&JsonObject> {
        match self {
            Json::Object(o) => Some(o),
            _ => None,
        }
    }
    pub fn as_object_mut(&mut self) -> Option<&mut JsonObject> {
        match self {
            Json::Object(o) => Some(o),
            _ => None,
        }
    }
    /// Whether an object has the key at all, even with a null value.
    pub fn has_key(&self, key: &str) -> bool {
        self.as_object().is_some_and(|o| o.contains_key(key))
    }

    // MARK: - Accessors

    pub fn is_null(&self) -> bool {
        matches!(self, Json::Null)
    }
    pub fn is_object(&self) -> bool {
        matches!(self, Json::Object(_))
    }
    pub fn is_array(&self) -> bool {
        matches!(self, Json::Array(_))
    }
    pub fn is_string(&self) -> bool {
        matches!(self, Json::String(_))
    }
    pub fn is_number(&self) -> bool {
        matches!(self, Json::Number(_))
    }
    pub fn is_bool(&self) -> bool {
        matches!(self, Json::Bool(_))
    }
    /// The string, or `None` for anything else.
    pub fn str(&self) -> Option<&str> {
        match self {
            Json::String(s) => Some(s),
            _ => None,
        }
    }
    /// The string when it is not empty, or `None`.
    pub fn str_nonempty(&self) -> Option<&str> {
        self.str().filter(|s| !s.is_empty())
    }
    /// The string, or `fallback` for anything else.
    pub fn str_or<'a>(&'a self, fallback: &'a str) -> &'a str {
        self.str().unwrap_or(fallback)
    }
    /// `json_dup_str`: an owned copy of the string, or `None` for anything else.
    pub fn dup_str(&self) -> Option<String> {
        self.str().map(str::to_string)
    }
    /// `json_dup_nonempty`: an owned copy of a nonempty string.
    pub fn dup_nonempty(&self) -> Option<String> {
        self.str_nonempty().map(str::to_string)
    }
    /// Copies of the strings in an array, skipping anything that is not one.
    pub fn dup_strings(&self) -> Vec<String> {
        self.items().iter().filter_map(|v| v.dup_str()).collect()
    }
    /// The number, or `None` for anything else.
    pub fn num(&self) -> Option<f64> {
        match self {
            Json::Number(n) => Some(*n),
            _ => None,
        }
    }
    pub fn num_or(&self, fallback: f64) -> f64 {
        self.num().unwrap_or(fallback)
    }
    /// A number that is a whole number within `i32` range, or `fallback`.
    pub fn int_or(&self, fallback: i32) -> i32 {
        match self.num() {
            Some(d) if d.is_finite() && d == d.floor() && (-2147483648.0..=2147483647.0).contains(&d) => d as i32,
            _ => fallback,
        }
    }
    /// True only for the boolean `expected`.
    pub fn bool_is(&self, expected: bool) -> bool {
        matches!(self, Json::Bool(b) if *b == expected)
    }
    /// The boolean, or `None` for anything else.
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Json::Bool(b) => Some(*b),
            _ => None,
        }
    }
    /// -1 when the value is not a boolean, else 0 or 1.
    pub fn bool_tristate(&self) -> i32 {
        match self {
            Json::Bool(b) => *b as i32,
            _ => -1,
        }
    }
    /// JavaScript truthiness for flags the server sends as a value or leaves null.
    pub fn is_set(&self) -> bool {
        match self {
            Json::Null => false,
            Json::Bool(b) => *b,
            Json::String(s) => !s.is_empty(),
            Json::Number(n) => *n != 0.0,
            Json::Array(_) | Json::Object(_) => true,
        }
    }
    /// Structural equality: numbers by `==` (so 0 equals -0 and NaN equals nothing), objects regardless of key order.
    pub fn equal(&self, other: &Json) -> bool {
        match (self, other) {
            (Json::Null, Json::Null) => true,
            (Json::Bool(a), Json::Bool(b)) => a == b,
            (Json::Number(a), Json::Number(b)) => a == b,
            (Json::String(a), Json::String(b)) => a == b,
            (Json::Array(a), Json::Array(b)) => a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.equal(y)),
            (Json::Object(a), Json::Object(b)) => {
                a.len() == b.len() && a.iter().all(|(k, v)| b.get(k).is_some_and(|w| v.equal(w)))
            }
            _ => false,
        }
    }

    // MARK: - Serialization

    /// Compact serialization. `sorted` orders object keys by bytes so equal values are equal bytes.
    pub fn serialize(&self, sorted: bool) -> String {
        let mut out = String::new();
        write_value(&mut out, self, sorted, None);
        out
    }
    /// Compact output of at most `max_bytes` bytes, or `None` if it would be larger. Measures before writing anything.
    pub fn serialize_bounded(&self, sorted: bool, max_bytes: usize) -> Option<String> {
        let limit = if max_bytes == usize::MAX { usize::MAX - 1 } else { max_bytes };
        let mut bytes = 0usize;
        if !measure_value(self, &mut bytes, limit) {
            return None;
        }
        let mut out = String::with_capacity(bytes);
        write_value(&mut out, self, sorted, None);
        Some(out)
    }
    /// Indented by two spaces, with sorted keys, for reading unknown payloads.
    pub fn pretty(&self) -> String {
        let mut out = String::new();
        write_value(&mut out, self, true, Some(0));
        out
    }
}

impl std::fmt::Display for Json {
    /// The compact, unsorted serialization.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.serialize(false))
    }
}

// MARK: - Parser

struct Parser<'a> {
    s: &'a [u8],
    p: usize,
    depth: usize,
}

impl Parser<'_> {
    fn peek(&self) -> Option<u8> {
        self.s.get(self.p).copied()
    }
    fn skip_ws(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.p += 1;
        }
    }
    fn hex4(&mut self) -> Option<u32> {
        let digits = self.s.get(self.p..self.p + 4)?;
        let mut v = 0u32;
        for &c in digits {
            v = v * 16 + (c as char).to_digit(16)?;
        }
        self.p += 4;
        Some(v)
    }
    fn string_raw(&mut self) -> Option<String> {
        if self.peek() != Some(b'"') {
            return None;
        }
        self.p += 1;
        let mut out: Vec<u8> = Vec::new();
        loop {
            let c = self.peek()?;
            self.p += 1;
            match c {
                b'"' => {
                    return Some(match String::from_utf8(out) {
                        Ok(s) => s,
                        Err(e) => String::from_utf8_lossy(e.as_bytes()).into_owned(),
                    });
                }
                b'\\' => {
                    let e = self.peek()?;
                    self.p += 1;
                    match e {
                        b'"' => out.push(b'"'),
                        b'\\' => out.push(b'\\'),
                        b'/' => out.push(b'/'),
                        b'b' => out.push(0x08),
                        b'f' => out.push(0x0c),
                        b'n' => out.push(b'\n'),
                        b'r' => out.push(b'\r'),
                        b't' => out.push(b'\t'),
                        b'u' => {
                            let mut cp = self.hex4()?;
                            if (0xD800..=0xDBFF).contains(&cp) {
                                if self.s.len() - self.p >= 6 && self.s[self.p] == b'\\' && self.s[self.p + 1] == b'u' {
                                    self.p += 2;
                                    let low = self.hex4()?;
                                    if !(0xDC00..=0xDFFF).contains(&low) {
                                        return None;
                                    }
                                    cp = 0x10000 + ((cp - 0xD800) << 10) + (low - 0xDC00);
                                } else {
                                    cp = 0xFFFD;
                                }
                            } else if (0xDC00..=0xDFFF).contains(&cp) || cp == 0 {
                                cp = 0xFFFD;
                            }
                            let ch = char::from_u32(cp).unwrap_or('\u{FFFD}');
                            let mut buf = [0u8; 4];
                            out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
                        }
                        _ => return None,
                    }
                }
                c if c < 0x20 => return None,
                c => out.push(c),
            }
        }
    }
    fn digits(&mut self) {
        while matches!(self.peek(), Some(b'0'..=b'9')) {
            self.p += 1;
        }
    }
    fn number(&mut self) -> Option<Json> {
        let start = self.p;
        if self.peek() == Some(b'-') {
            self.p += 1;
        }
        match self.peek()? {
            b'0' => self.p += 1,
            b'1'..=b'9' => self.digits(),
            _ => return None,
        }
        if self.peek() == Some(b'.') {
            self.p += 1;
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return None;
            }
            self.digits();
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.p += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.p += 1;
            }
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return None;
            }
            self.digits();
        }
        // The grammar above admits only ASCII.
        let text = std::str::from_utf8(&self.s[start..self.p]).ok()?;
        let d: f64 = text.parse().ok()?;
        d.is_finite().then_some(Json::Number(d))
    }
    fn literal(&mut self, lit: &[u8]) -> bool {
        if self.s[self.p..].starts_with(lit) {
            self.p += lit.len();
            true
        } else {
            false
        }
    }
    fn value(&mut self) -> Option<Json> {
        self.skip_ws();
        let c = self.peek()?;
        if self.depth > MAX_DEPTH {
            return None;
        }
        match c {
            b'{' => {
                self.p += 1;
                self.depth += 1;
                let mut o = JsonObject::new();
                self.skip_ws();
                if self.peek() == Some(b'}') {
                    self.p += 1;
                    self.depth -= 1;
                    return Some(Json::Object(o));
                }
                loop {
                    self.skip_ws();
                    let key = self.string_raw()?;
                    self.skip_ws();
                    if self.peek() != Some(b':') {
                        return None;
                    }
                    self.p += 1;
                    let v = self.value()?;
                    o.set(&key, v);
                    self.skip_ws();
                    match self.peek()? {
                        b',' => self.p += 1,
                        b'}' => {
                            self.p += 1;
                            self.depth -= 1;
                            return Some(Json::Object(o));
                        }
                        _ => return None,
                    }
                }
            }
            b'[' => {
                self.p += 1;
                self.depth += 1;
                let mut a = Vec::new();
                self.skip_ws();
                if self.peek() == Some(b']') {
                    self.p += 1;
                    self.depth -= 1;
                    return Some(Json::Array(a));
                }
                loop {
                    a.push(self.value()?);
                    self.skip_ws();
                    match self.peek()? {
                        b',' => self.p += 1,
                        b']' => {
                            self.p += 1;
                            self.depth -= 1;
                            return Some(Json::Array(a));
                        }
                        _ => return None,
                    }
                }
            }
            b'"' => self.string_raw().map(Json::String),
            b'-' | b'0'..=b'9' => self.number(),
            _ if self.literal(b"true") => Some(Json::Bool(true)),
            _ if self.literal(b"false") => Some(Json::Bool(false)),
            _ if self.literal(b"null") => Some(Json::Null),
            _ => None,
        }
    }
}

// MARK: - Serializer

fn escape_len(c: u8) -> usize {
    match c {
        b'"' | b'\\' | b'\n' | b'\r' | b'\t' | 0x08 | 0x0c => 2,
        c if c < 0x20 => 6,
        _ => 1,
    }
}

fn write_string(out: &mut String, s: &str) {
    out.push('"');
    let mut plain = 0;
    for (i, c) in s.bytes().enumerate() {
        let escape = match c {
            b'"' => "\\\"",
            b'\\' => "\\\\",
            b'\n' => "\\n",
            b'\r' => "\\r",
            b'\t' => "\\t",
            0x08 => "\\b",
            0x0c => "\\f",
            c if c < 0x20 => "",
            _ => continue,
        };
        out.push_str(&s[plain..i]);
        if escape.is_empty() {
            let _ = write!(out, "\\u{c:04x}");
        } else {
            out.push_str(escape);
        }
        plain = i + 1;
    }
    out.push_str(&s[plain..]);
    out.push('"');
}

/// How the C prints a number: `null` when JSON cannot hold it, an integer below 1e15, else the shortest `%.Ng` that
/// reads back to the same double, as Foundation prints doubles.
pub fn number_text(d: f64) -> String {
    if !d.is_finite() {
        return "null".into();
    }
    if d == d.floor() && d.abs() < 1e15 {
        return format!("{}", d as i64);
    }
    let mut text = format_g(d, 17);
    for precision in 1..=17 {
        text = format_g(d, precision);
        if text.parse::<f64>().ok() == Some(d) {
            break;
        }
    }
    text
}

fn indent(out: &mut String, level: usize) {
    for _ in 0..level {
        out.push_str("  ");
    }
}

fn write_value(out: &mut String, v: &Json, sorted: bool, pretty: Option<usize>) {
    let inner = pretty.map(|l| l + 1);
    match v {
        Json::Null => out.push_str("null"),
        Json::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Json::Number(n) => out.push_str(&number_text(*n)),
        Json::String(s) => write_string(out, s),
        Json::Array(a) => {
            out.push('[');
            for (i, item) in a.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                if let Some(l) = inner {
                    out.push('\n');
                    indent(out, l);
                }
                write_value(out, item, sorted, inner);
            }
            if let (Some(l), false) = (pretty, a.is_empty()) {
                out.push('\n');
                indent(out, l);
            }
            out.push(']');
        }
        Json::Object(o) => {
            out.push('{');
            let mut members: Vec<(&str, &Json)> = o.iter().collect();
            if sorted {
                members.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
            }
            for (i, (k, val)) in members.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                if let Some(l) = inner {
                    out.push('\n');
                    indent(out, l);
                }
                write_string(out, k);
                out.push_str(if pretty.is_some() { ": " } else { ":" });
                write_value(out, val, sorted, inner);
            }
            if let (Some(l), false) = (pretty, o.is_empty()) {
                out.push('\n');
                indent(out, l);
            }
            out.push('}');
        }
    }
}

fn measure_add(bytes: &mut usize, extra: usize, limit: usize) -> bool {
    if extra > limit - *bytes {
        return false;
    }
    *bytes += extra;
    true
}

fn measure_string(text: &str, bytes: &mut usize, limit: usize) -> bool {
    measure_add(bytes, 2, limit) && text.bytes().all(|c| measure_add(bytes, escape_len(c), limit))
}

fn measure_value(v: &Json, bytes: &mut usize, limit: usize) -> bool {
    match v {
        Json::Null => measure_add(bytes, 4, limit),
        Json::Bool(b) => measure_add(bytes, if *b { 4 } else { 5 }, limit),
        Json::Number(n) => measure_add(bytes, number_text(*n).len(), limit),
        Json::String(s) => measure_string(s, bytes, limit),
        Json::Array(a) => {
            measure_add(bytes, 2, limit)
                && a.iter().enumerate().all(|(i, item)| (i == 0 || measure_add(bytes, 1, limit)) && measure_value(item, bytes, limit))
        }
        Json::Object(o) => {
            measure_add(bytes, 2, limit)
                && o.iter().enumerate().all(|(i, (k, val))| {
                    (i == 0 || measure_add(bytes, 1, limit))
                        && measure_string(k, bytes, limit)
                        && measure_add(bytes, 1, limit)
                        && measure_value(val, bytes, limit)
                })
        }
    }
}
