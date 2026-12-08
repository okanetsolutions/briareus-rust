//! Port of core/markdown.c. Agent replies are Markdown. Blocks are split out here; the app lays their inline spans out
//! itself.
//!
//! The parser works on bytes as the C does and splits only at ASCII markers, so every piece it hands back is the UTF-8
//! it was given.

use crate::remote_image::{remote_image_address, remote_image_url, remote_video_url};
use crate::strutil::{icontains, is_space, trim};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MdBlockKind {
    Paragraph,
    Heading,
    Bullet,
    Quote,
    Code,
    Rule,
    Table,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MdBlock {
    pub kind: MdBlockKind,
    /// Heading 1...6.
    pub level: i32,
    /// Bullet nesting.
    pub indent: i32,
    /// Bullet: "•" or "2.".
    pub marker: Option<String>,
    /// Paragraph, heading, bullet, quote and code text.
    pub text: Option<String>,
    /// Code fence info string.
    pub language: Option<String>,
    /// Table: rows * cols cell texts, header row first.
    pub cells: Vec<String>,
    pub rows: usize,
    pub cols: usize,
    /// Table: one of l, c, r per column.
    pub aligns: String,
    /// Bullet: 0 plain, 1 unchecked task, 2 checked task.
    pub task: i32,
}

impl MdBlock {
    fn new(kind: MdBlockKind) -> MdBlock {
        MdBlock {
            kind,
            level: 0,
            indent: 0,
            marker: None,
            text: None,
            language: None,
            cells: Vec::new(),
            rows: 0,
            cols: 0,
            aligns: String::new(),
            task: 0,
        }
    }
}

fn flush(b: &mut Vec<MdBlock>, paragraph: &mut Vec<String>, quote: &mut Vec<String>) {
    if !paragraph.is_empty() {
        let mut k = MdBlock::new(MdBlockKind::Paragraph);
        k.text = Some(paragraph.join("\n"));
        paragraph.clear();
        b.push(k);
    }
    if !quote.is_empty() {
        let mut k = MdBlock::new(MdBlockKind::Quote);
        k.text = Some(quote.join("\n"));
        quote.clear();
        b.push(k);
    }
}

fn heading(trimmed: &str) -> Option<(i32, &str)> {
    let t = trimmed.as_bytes();
    let hashes = t.iter().take_while(|&&c| c == b'#').count();
    if !(1..=6).contains(&hashes) || t.get(hashes) != Some(&b' ') {
        return None;
    }
    Some((hashes as i32, trimmed[hashes + 1..].trim_start_matches(' ')))
}

fn bullet(line: &str) -> Option<(i32, String, String)> {
    let l = line.as_bytes();
    let spaces = l.iter().take_while(|&&c| c == b' ' || c == b'\t').count();
    let rest = &line[spaces..];
    let r = rest.as_bytes();
    let indent = (spaces / 2) as i32;
    if matches!(r.first(), Some(b'-' | b'*' | b'+')) && r.get(1) == Some(&b' ') {
        return Some((indent, "\u{2022}".to_string(), rest[2..].to_string()));
    }
    let digits = r.iter().take_while(|c| c.is_ascii_digit()).count();
    if (1..=3).contains(&digits) && matches!(r.get(digits), Some(b'.' | b')')) && r.get(digits + 1) == Some(&b' ') {
        return Some((indent, format!("{}.", &rest[..digits]), rest[digits + 2..].to_string()));
    }
    None
}

/// A pipe-delimited row split into trimmed cells; outer pipes are optional.
fn table_cells(line: &str) -> Vec<String> {
    let mut p = line.trim_start_matches([' ', '\t']);
    if let Some(rest) = p.strip_prefix('|') {
        p = rest;
    }
    let mut copy = p.trim_end_matches([' ', '\t']);
    let cb = copy.as_bytes();
    let n = cb.len();
    if n > 0 && cb[n - 1] == b'|' && (n < 2 || cb[n - 2] != b'\\') {
        copy = &copy[..n - 1];
    }
    let c = copy.as_bytes();
    let mut cells = Vec::new();
    let mut start = 0;
    let mut q = 0;
    loop {
        if q < c.len() && c[q] == b'\\' && c.get(q + 1) == Some(&b'|') {
            q += 2;
            continue;
        }
        if q >= c.len() || c[q] == b'|' {
            let raw = &copy[start..q.min(c.len())];
            cells.push(trim(&raw.replace("\\|", "|")).to_string());
            if q >= c.len() {
                break;
            }
            start = q + 1;
        }
        q += 1;
    }
    cells
}

/// "|---|:--:|--:|" says a table starts: the alignment of each column.
fn table_delimiter(line: &str) -> Option<String> {
    let cells = table_cells(line);
    if cells.is_empty() {
        return None;
    }
    let mut aligns = String::new();
    for c in &cells {
        let b = c.as_bytes();
        let left = b.first() == Some(&b':');
        let right = b.last() == Some(&b':');
        let mut dashes = 0;
        for &k in b {
            if k == b'-' {
                dashes += 1;
            } else if k != b':' && k != b' ' {
                return None;
            }
        }
        if dashes < 1 {
            return None;
        }
        aligns.push(if left && right { 'c' } else if right { 'r' } else { 'l' });
    }
    Some(aligns)
}

fn is_table_row(trimmed: &str) -> bool {
    trimmed.contains('|')
}

fn table_row_source(s: &mut String, cells: &[String]) {
    s.push('|');
    for cell in cells {
        s.push(' ');
        s.push_str(&cell.replace('|', "\\|"));
        s.push_str(" |");
    }
}

/// A table block written back as Markdown, pipes in cells escaped.
pub fn md_table_source(table: &MdBlock) -> String {
    let mut s = String::new();
    if table.rows == 0 {
        return s;
    }
    let cols = table.cols;
    table_row_source(&mut s, &table.cells[..cols]);
    s.push_str("\n|");
    for a in table.aligns.bytes().take(cols) {
        s.push_str(match a {
            b'c' => " :---: |",
            b'r' => " ---: |",
            _ => " --- |",
        });
    }
    for r in 1..table.rows {
        s.push('\n');
        table_row_source(&mut s, &table.cells[r * cols..(r + 1) * cols]);
    }
    s
}

fn is_rule(trimmed: &str) -> bool {
    let t = trimmed.as_bytes();
    if t.len() < 3 {
        return false;
    }
    let first = t[0];
    if first != b'-' && first != b'*' && first != b'_' {
        return false;
    }
    let mut marks = 0;
    for &c in t {
        if c == first {
            marks += 1;
        } else if c != b' ' {
            return false;
        }
    }
    marks >= 3
}

/// Splits Markdown into blocks.
pub fn md_parse(source: &str) -> Vec<MdBlock> {
    let mut b: Vec<MdBlock> = Vec::new();
    let mut paragraph: Vec<String> = Vec::new();
    let mut quote: Vec<String> = Vec::new();
    let mut fence_lines: Vec<String> = Vec::new();
    let mut in_fence = false;
    let mut fence_char = 0u8;
    let mut fence_len = 0usize;
    let mut fence_language: Option<String> = None;
    let normalized = source.replace("\r\n", "\n");
    let lines: Vec<&str> = normalized.split('\n').collect();
    let n = lines.len();
    let mut i = 0;
    while i < n {
        let line = lines[i];
        let trimmed = trim(line);
        let tb = trimmed.as_bytes();
        if in_fence {
            let k = tb.iter().take_while(|&&c| c == fence_char).count();
            if k >= fence_len && k == tb.len() {
                let mut code = MdBlock::new(MdBlockKind::Code);
                code.language = fence_language.take();
                code.text = Some(fence_lines.join("\n"));
                fence_lines.clear();
                b.push(code);
                in_fence = false;
            } else {
                fence_lines.push(line.to_string());
            }
            i += 1;
            continue;
        }
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            flush(&mut b, &mut paragraph, &mut quote);
            fence_char = tb[0];
            fence_len = tb.iter().take_while(|&&c| c == fence_char).count();
            let language = trim(&trimmed[fence_len..]);
            fence_language = (!language.is_empty()).then(|| language.to_string());
            in_fence = true;
            i += 1;
            continue;
        }
        if trimmed.is_empty() {
            flush(&mut b, &mut paragraph, &mut quote);
            i += 1;
            continue;
        }
        if tb[0] == b'>' {
            if !paragraph.is_empty() {
                flush(&mut b, &mut paragraph, &mut quote);
            }
            quote.push(trim(&trimmed[1..]).to_string());
            i += 1;
            continue;
        }
        if !quote.is_empty() {
            flush(&mut b, &mut paragraph, &mut quote);
        }
        // A table: a header row, a delimiter row, then rows until a blank line.
        if is_table_row(trimmed) && i + 1 < n {
            if let Some(aligns) = table_delimiter(trim(lines[i + 1])) {
                let cols = aligns.len();
                let header = table_cells(line);
                if header.len() == cols {
                    flush(&mut b, &mut paragraph, &mut quote);
                    let mut t = MdBlock::new(MdBlockKind::Table);
                    t.aligns = aligns;
                    t.cols = cols;
                    t.cells = header;
                    t.rows = 1;
                    let mut k = i + 2;
                    while k < n {
                        let rt = trim(lines[k]);
                        if rt.is_empty() || !is_table_row(rt) {
                            break;
                        }
                        let mut cells = table_cells(lines[k]);
                        cells.resize(cols, String::new());
                        t.cells.extend(cells);
                        t.rows += 1;
                        k += 1;
                    }
                    b.push(t);
                    i = k;
                    continue;
                }
            }
        }
        if let Some((level, text)) = heading(trimmed) {
            flush(&mut b, &mut paragraph, &mut quote);
            let mut k = MdBlock::new(MdBlockKind::Heading);
            k.level = level;
            k.text = Some(trim(text).to_string());
            b.push(k);
            i += 1;
            continue;
        }
        if is_rule(trimmed) {
            flush(&mut b, &mut paragraph, &mut quote);
            b.push(MdBlock::new(MdBlockKind::Rule));
            i += 1;
            continue;
        }
        if let Some((indent, marker, mut text)) = bullet(line) {
            flush(&mut b, &mut paragraph, &mut quote);
            let mut k = MdBlock::new(MdBlockKind::Bullet);
            k.indent = indent;
            k.marker = Some(marker);
            // A task list item carries its box instead of a bullet.
            let cut = if text.len() > 3 { 4 } else { 3 };
            if text.starts_with("[ ] ") || text == "[ ]" {
                k.task = 1;
                text.drain(..cut);
            } else if text.starts_with("[x] ") || text.starts_with("[X] ") || text == "[x]" || text == "[X]" {
                k.task = 2;
                text.drain(..cut);
            }
            k.text = Some(text);
            b.push(k);
            i += 1;
            continue;
        }
        if paragraph.is_empty() && b.last().is_some_and(|k| k.kind == MdBlockKind::Bullet) && line.starts_with(' ') {
            // Lazy continuation of the previous list item.
            let last = b.last_mut().expect("checked above");
            let joined = format!("{}\n{}", last.text.as_deref().unwrap_or(""), trimmed);
            last.text = Some(joined);
            i += 1;
            continue;
        }
        paragraph.push(line.to_string());
        i += 1;
    }
    if in_fence {
        let mut code = MdBlock::new(MdBlockKind::Code);
        code.language = fence_language.take();
        code.text = Some(fence_lines.join("\n"));
        b.push(code);
    }
    flush(&mut b, &mut paragraph, &mut quote);
    b
}

// MARK: - Inline

/// `SPAN_IMAGE` marks the label of `![alt](url)`, which is a link as well: `image` is the picture's address and `url`
/// what a click opens, which is the enclosing link's address for a picture inside a link, as a badge is.
pub const SPAN_BOLD: u32 = 1;
pub const SPAN_ITALIC: u32 = 2;
pub const SPAN_CODE: u32 = 4;
pub const SPAN_LINK: u32 = 8;
pub const SPAN_STRIKE: u32 = 16;
pub const SPAN_IMAGE: u32 = 32;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MdSpan {
    pub flags: u32,
    pub text: String,
    pub url: Option<String>,
    pub image: Option<String>,
}

fn lossy(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn emit(s: &mut Vec<MdSpan>, flags: u32, text: &[u8], url: Option<&str>) {
    if text.is_empty() && url.is_none() {
        return;
    }
    if let Some(last) = s.last_mut()
        && last.flags == flags
        && url.is_none()
        && last.url.is_none()
    {
        last.text.push_str(&lossy(text));
        return;
    }
    s.push(MdSpan { flags, text: lossy(text), url: url.map(str::to_string), image: None });
}

fn is_url_start(s: &[u8], p: usize) -> bool {
    let rest = s.get(p..).unwrap_or(&[]);
    rest.starts_with(b"https://") || rest.starts_with(b"http://")
}

/// Finds the closing `marker` after `p` on the same span; `None` without one. A single marker steps over a doubled span
/// inside it.
fn find_close(s: &[u8], p: usize, end: usize, marker: &[u8]) -> Option<usize> {
    let m = marker.len();
    let mut q = p;
    while q + m <= end {
        if s[q] == b'\\' {
            q += 2;
            continue;
        }
        if m == 1 && q + 2 < end && s[q + 1] == marker[0] && s[q + 2] != marker[0] && !is_space(s[q + 2]) {
            let doubled = [marker[0], marker[0]];
            if let Some(inner) = find_close(s, q + 2, end, &doubled) {
                q = inner + 2;
                continue;
            }
        }
        if &s[q..q + m] == marker && q > p && !is_space(s[q - 1]) {
            return Some(q);
        }
        q += 1;
    }
    None
}

fn word_char(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_'
}

fn triple_emphasis_open(s: &[u8], text: usize, p: usize, end: usize) -> bool {
    let marker = s[p];
    if marker != b'*' && marker != b'_' {
        return false;
    }
    if marker == b'_' && p > text && word_char(s[p - 1]) {
        return false;
    }
    if end - p <= 3 {
        return false;
    }
    s[p + 1] == marker && s[p + 2] == marker && !is_space(s[p + 3])
}

/// The `>` closing the angle-bracket address that opens at `open`, or `None`: as in CommonMark it ends at a line break
/// or another `<`, and only a title or the closing parenthesis may follow it. Otherwise the address is read as one
/// without.
fn angle_close(s: &[u8], open: usize, end: usize) -> Option<usize> {
    let mut q = open + 1;
    while q < end && s[q] != b'>' && s[q] != b'\n' && s[q] != b'<' {
        q += 1;
    }
    if q >= end || s[q] != b'>' {
        return None;
    }
    let mut after = q + 1;
    while after < end && (s[after] == b' ' || s[after] == b'\t') {
        after += 1;
    }
    (after == end || matches!(s[after], b')' | b'"' | b'\'' | b'(')).then_some(q)
}

/// A link's address from between its parentheses: `<in angle brackets>`, where it may hold spaces, or up to the title.
fn link_destination(s: &[u8], mut raw: usize, end: usize) -> String {
    while raw < end && is_space(s[raw]) {
        raw += 1;
    }
    if raw < end
        && s[raw] == b'<'
        && let Some(close) = angle_close(s, raw, end)
    {
        return lossy(&s[raw + 1..close]);
    }
    let mut stop = raw;
    while stop < end && !is_space(s[stop]) {
        stop += 1;
    }
    lossy(&s[raw..stop])
}

const ENTITIES: &[(&str, &str)] = &[
    ("&amp;", "&"),
    ("&lt;", "<"),
    ("&gt;", ">"),
    ("&quot;", "\""),
    ("&#39;", "'"),
    ("&apos;", "'"),
    ("&nbsp;", "\u{a0}"),
];

fn parse_inline(out: &mut Vec<MdSpan>, s: &[u8], text: usize, end: usize, flags: u32) {
    let mut p = text;
    let mut plain: Vec<u8> = Vec::new();
    macro_rules! flush_plain {
        () => {
            if !plain.is_empty() {
                emit(out, flags, &plain, None);
                plain.clear();
            }
        };
    }
    'outer: while p < end {
        let mut c = s[p];
        if c == b'\\' && p + 1 < end && b"\\`*_[]()<>#~!|-+.".contains(&s[p + 1]) {
            plain.push(s[p + 1]);
            p += 2;
            continue;
        }
        if c == b'&' {
            // The entities GitHub's renderer leaves in agent replies.
            for (name, decoded) in ENTITIES {
                if s[p..end].starts_with(name.as_bytes()) {
                    plain.extend_from_slice(decoded.as_bytes());
                    p += name.len();
                    continue 'outer;
                }
            }
        }
        if c == b'~'
            && p + 2 < end
            && s[p + 1] == b'~'
            && !is_space(s[p + 2])
            && let Some(close) = find_close(s, p + 2, end, b"~~")
            && close > p + 2
        {
            flush_plain!();
            parse_inline(out, s, p + 2, close, flags | SPAN_STRIKE);
            p = close + 2;
            continue;
        }
        let image = c == b'!' && p + 1 < end && s[p + 1] == b'[';
        if image {
            p += 1;
            c = b'[';
        }
        if c == b'`' {
            let mut ticks = 0;
            while p + ticks < end && s[p + ticks] == b'`' {
                ticks += 1;
            }
            let mut q = p + ticks;
            let mut close = None;
            while q + ticks <= end {
                let mut k = 0;
                while k < ticks && s[q + k] == b'`' {
                    k += 1;
                }
                if k == ticks && (q + ticks == end || s[q + ticks] != b'`') {
                    close = Some(q);
                    break;
                }
                q += 1;
            }
            if let Some(close) = close {
                flush_plain!();
                let mut inner = p + ticks;
                let mut inner_end = close;
                if inner_end - inner >= 2 && s[inner] == b' ' && s[inner_end - 1] == b' ' {
                    inner += 1;
                    inner_end -= 1;
                }
                emit(out, flags | SPAN_CODE, &s[inner..inner_end], None);
                p = close + ticks;
                continue;
            }
            plain.extend_from_slice(&s[p..p + ticks]);
            p += ticks;
            continue;
        }
        if triple_emphasis_open(s, text, p, end) {
            let marker: &[u8] = if c == b'*' { b"***" } else { b"___" };
            if let Some(close) = find_close(s, p + 3, end, marker)
                && close > p + 3
            {
                flush_plain!();
                parse_inline(out, s, p + 3, close, flags | SPAN_BOLD | SPAN_ITALIC);
                p = close + 3;
                continue;
            }
        }
        if (c == b'*' || c == b'_') && p + 1 < end {
            let doubled = s[p + 1] == c;
            let marker: &[u8] = match (doubled, c) {
                (true, b'*') => b"**",
                (true, _) => b"__",
                (false, b'*') => b"*",
                (false, _) => b"_",
            };
            let m = marker.len();
            let content = p + m;
            // Intraword underscores are literal, as in snake_case names.
            let word_before = p > text && word_char(s[p - 1]);
            if content < end
                && !is_space(s[content])
                && !(c == b'_' && word_before)
                && let Some(close) = find_close(s, content, end, marker)
                && close > content
            {
                flush_plain!();
                parse_inline(out, s, content, close, flags | if doubled { SPAN_BOLD } else { SPAN_ITALIC });
                p = close + m;
                continue;
            }
            plain.push(c);
            p += 1;
            continue;
        }
        if c == b'[' {
            let mut close = None;
            let mut depth = 0i32;
            for (q, &k) in s.iter().enumerate().take(end).skip(p) {
                if k == b'[' {
                    depth += 1;
                } else if k == b']' {
                    depth -= 1;
                    if depth == 0 {
                        close = Some(q);
                        break;
                    }
                }
            }
            if let Some(close) = close
                && close + 1 < end
                && s[close + 1] == b'('
            {
                // Parentheses inside the URL come in pairs, as in Wikipedia's links; in angle brackets they are any.
                let mut from = close + 2;
                if from < end
                    && s[from] == b'<'
                    && let Some(angle) = angle_close(s, from, end)
                {
                    from = angle + 1;
                }
                let mut paren = None;
                let mut parens = 0i32;
                for (q, &k) in s.iter().enumerate().take(end).skip(from) {
                    if k == b'(' {
                        parens += 1;
                    } else if k == b')' {
                        let was = parens;
                        parens -= 1;
                        if was == 0 {
                            paren = Some(q);
                            break;
                        }
                    }
                }
                if let Some(paren) = paren {
                    let url = link_destination(s, close + 2, paren);
                    flush_plain!();
                    let mut label = Vec::new();
                    let link = flags | SPAN_LINK | if image { SPAN_IMAGE } else { 0 };
                    parse_inline(&mut label, s, p + 1, close, link);
                    let empty = label.is_empty();
                    for mut item in label {
                        // A picture inside a link keeps its own address to show; a click follows the link.
                        if image && item.image.is_none() {
                            item.image = Some(url.clone());
                        }
                        item.url = Some(url.clone());
                        out.push(item);
                    }
                    // An empty label shows the link itself.
                    if empty && !url.is_empty() {
                        emit(out, link, url.as_bytes(), Some(&url));
                        if image && let Some(last) = out.last_mut() {
                            last.image = Some(url.clone());
                        }
                    }
                    p = paren + 1;
                    continue;
                }
            }
            plain.push(c);
            p += 1;
            continue;
        }
        if c == b'<' && is_url_start(s, p + 1) {
            if let Some(off) = s[p..end].iter().position(|&x| x == b'>') {
                let close = p + off;
                flush_plain!();
                let url = lossy(&s[p + 1..close]);
                emit(out, flags | SPAN_LINK, url.as_bytes(), Some(&url));
                p = close + 1;
                continue;
            }
        }
        if is_url_start(s, p) && (p == text || !s[p - 1].is_ascii_alphanumeric()) {
            let mut q = p;
            while q < end && !is_space(s[q]) && !matches!(s[q], b'<' | b'>' | b'"' | b')') {
                q += 1;
            }
            while q > p && b".,;:!?".contains(&s[q - 1]) {
                q -= 1;
            }
            flush_plain!();
            let url = lossy(&s[p..q]);
            emit(out, flags | SPAN_LINK, url.as_bytes(), Some(&url));
            p = q;
            continue;
        }
        plain.push(c);
        p += 1;
    }
    flush_plain!();
}

/// Inline syntax: `code`, **bold**, *italic*, ~~strike~~, [text](url), ![alt](url), <url>, bare URLs and HTML
/// entities. A link's address may be in angle brackets and be followed by a title, which is dropped. Newlines stay in
/// the text.
pub fn md_inline(text: &str) -> Vec<MdSpan> {
    let mut spans = Vec::new();
    let s = text.as_bytes();
    parse_inline(&mut spans, s, 0, s.len(), 0);
    spans
}

/// The text with inline markers removed.
pub fn md_plain(text: &str) -> String {
    md_inline(text).into_iter().map(|s| s.text).collect()
}

// MARK: - Pictures

/// A picture a block shows: its address and the words that stand for it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MdImage {
    pub url: String,
    pub alt: String,
}

fn block_texts(b: &MdBlock) -> Vec<&str> {
    if b.kind == MdBlockKind::Table {
        return b.cells.iter().map(String::as_str).collect();
    }
    match (&b.kind, &b.text) {
        (MdBlockKind::Code | MdBlockKind::Rule, _) | (_, None) => Vec::new(),
        (_, Some(t)) => vec![t.as_str()],
    }
}

/// The address of the picture a span stands for: an image's own, or a link's when it names a picture or video file.
/// `None` for any other span, and for an address pictures are not fetched from.
fn span_picture(span: &MdSpan) -> Option<&str> {
    if let Some(image) = &span.image {
        return remote_image_address(image).then_some(image.as_str());
    }
    span.url.as_deref().filter(|u| remote_image_url(u) || remote_video_url(u))
}

/// The pictures a block links to, in order and each address once: `![alt](url)` over HTTPS, and any link to a
/// picture file ([`remote_image_url`]) or a video file ([`remote_video_url`]), which a layout tells apart by its
/// address. Code has none.
pub fn md_block_images(block: &MdBlock) -> Vec<MdImage> {
    let mut images: Vec<MdImage> = Vec::new();
    for text in block_texts(block) {
        // Nothing is fetched but over HTTPS, so most text is passed without reading its spans.
        if !icontains(text, "https://") {
            continue;
        }
        let spans = md_inline(text);
        // The picture the span before stood for, whose words the next may continue.
        let mut last: Option<&str> = None;
        for span in &spans {
            let picture = span_picture(span);
            let continues = last.is_some() && picture == last;
            last = picture;
            let Some(picture) = picture else { continue };
            if continues && let Some(prev) = images.last_mut() {
                prev.alt.push_str(&span.text);
                continue;
            }
            if images.iter().any(|i| i.url == picture) {
                last = None;
                continue;
            }
            images.push(MdImage { url: picture.to_string(), alt: span.text.clone() });
        }
    }
    images
}

/// What GitHub shows of a description: without HTML comments and raw HTML lines (bots' badges and footers), code
/// blocks kept whole. Trimmed.
pub fn visible_markdown(body: &str) -> String {
    let b = body.as_bytes();
    let mut bare: Vec<u8> = Vec::new();
    let mut p = 0;
    while p < b.len() {
        if b[p..].starts_with(b"<!--") {
            match b[p + 4..].windows(3).position(|w| w == b"-->") {
                Some(off) => {
                    p = p + 4 + off + 3;
                    continue;
                }
                None => break,
            }
        }
        bare.push(b[p]);
        p += 1;
    }
    let bare = lossy(&bare);
    let mut out = String::new();
    let mut fenced = false;
    let mut rest = bare.as_str();
    while !rest.is_empty() {
        let (line, next) = match rest.find('\n') {
            Some(e) => (&rest[..e], &rest[e + 1..]),
            None => (rest, ""),
        };
        let t = trim(line);
        if t.starts_with("```") {
            fenced = !fenced;
        }
        if fenced || t.starts_with("```") || !t.starts_with('<') {
            out.push_str(line);
            out.push('\n');
        }
        rest = next;
    }
    trim(&out).to_string()
}
