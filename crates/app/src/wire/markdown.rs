//! TODO(wire): core::markdown. Inline spans and blocks (`md_inline`, `md_parse`, `md_block_images`,
//! `md_table_source`) from core/markdown.h, for doc.rs.
//!
//! Agent replies are Markdown. Blocks are split out here; the app lays their inline spans out itself. This is a port
//! of core/markdown.c, kept until core's own lands; the two picture-address checks it needs from core/remote_image.c
//! are private helpers below (TODO(wire): core::remote_image).

use briareus_core::strutil::{icontains, trim};

/// The kind of a Markdown block (C `MdBlockKind`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MdBlockKind {
    #[default]
    Paragraph,
    Heading,
    Bullet,
    Quote,
    Code,
    Rule,
    Table,
}

/// One block of a Markdown document (C `MdBlock`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MdBlock {
    pub kind: MdBlockKind,
    /// Heading 1...6.
    pub level: i32,
    /// Bullet nesting.
    pub indent: i32,
    /// Bullet: "•" or "2."; empty otherwise.
    pub marker: String,
    /// Paragraph, heading, bullet, quote and code text; empty for a rule or a table.
    pub text: String,
    /// The code fence's info string, or `None`.
    pub language: Option<String>,
    /// Table: `rows * cols` cell texts, header row first.
    pub cells: Vec<String>,
    pub rows: usize,
    pub cols: usize,
    /// Table: one of 'l', 'c', 'r' per column.
    pub aligns: Vec<char>,
    /// Bullet: 0 plain, 1 unchecked task, 2 checked task.
    pub task: i32,
}

/// Span flags. SPAN_IMAGE marks the label of `![alt](url)`, which is a link as well: `image` is the picture's address
/// and `url` what a click opens, which is the enclosing link's address for a picture inside a link, as a badge is.
pub const SPAN_BOLD: u32 = 1;
pub const SPAN_ITALIC: u32 = 2;
pub const SPAN_CODE: u32 = 4;
pub const SPAN_LINK: u32 = 8;
pub const SPAN_STRIKE: u32 = 16;
pub const SPAN_IMAGE: u32 = 32;

/// A run of inline text in one style (C `MdSpan`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MdSpan {
    pub flags: u32,
    pub text: String,
    pub url: Option<String>,
    pub image: Option<String>,
}

/// A picture a Markdown block links to: its address and the words that stand for it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MdImage {
    pub url: String,
    pub alt: String,
}

// MARK: - Blocks

fn heading(trimmed: &str) -> Option<(i32, &str)> {
    let b = trimmed.as_bytes();
    let hashes = b.iter().take_while(|&&c| c == b'#').count();
    if !(1..=6).contains(&hashes) || b.get(hashes) != Some(&b' ') {
        return None;
    }
    Some((hashes as i32, trimmed[hashes + 1..].trim_start_matches(' ')))
}

/// A list item: (indent, marker, text).
fn bullet(line: &str) -> Option<(i32, String, String)> {
    let b = line.as_bytes();
    let spaces = b.iter().take_while(|&&c| c == b' ' || c == b'\t').count();
    let rest = &line[spaces..];
    let r = rest.as_bytes();
    if r.len() >= 2 && matches!(r[0], b'-' | b'*' | b'+') && r[1] == b' ' {
        return Some(((spaces / 2) as i32, "\u{2022}".to_string(), rest[2..].to_string()));
    }
    let digits = r.iter().take_while(|c| c.is_ascii_digit()).count();
    if (1..=3).contains(&digits) && r.len() > digits + 1 && matches!(r[digits], b'.' | b')') && r[digits + 1] == b' ' {
        return Some(((spaces / 2) as i32, format!("{}.", &rest[..digits]), rest[digits + 2..].to_string()));
    }
    None
}

/// A pipe-delimited row split into trimmed cells; outer pipes are optional.
fn table_cells(line: &str) -> Vec<String> {
    let mut p = line.trim_start_matches([' ', '\t']);
    if let Some(stripped) = p.strip_prefix('|') {
        p = stripped;
    }
    let mut copy = p.trim_end_matches([' ', '\t']);
    let cb = copy.as_bytes();
    let n = cb.len();
    if n > 0 && cb[n - 1] == b'|' && (n < 2 || cb[n - 2] != b'\\') {
        copy = &copy[..n - 1];
    }
    let b = copy.as_bytes();
    let mut cells = Vec::new();
    let mut start = 0;
    let mut q = 0;
    loop {
        if q < b.len() && b[q] == b'\\' && b.get(q + 1) == Some(&b'|') {
            q += 2;
            continue;
        }
        if q >= b.len() || b[q] == b'|' {
            let raw = &copy[start..q.min(b.len())];
            cells.push(trim(&raw.replace("\\|", "|")).to_string());
            if q >= b.len() {
                break;
            }
            start = q + 1;
        }
        q += 1;
    }
    cells
}

/// "|---|:--:|--:|" says a table starts; the alignment of each column.
fn table_delimiter(line: &str) -> Option<Vec<char>> {
    let cells = table_cells(line);
    if cells.is_empty() {
        return None;
    }
    let mut aligns = Vec::with_capacity(cells.len());
    for c in &cells {
        let left = c.starts_with(':');
        let right = c.ends_with(':');
        let mut dashes = 0;
        for ch in c.bytes() {
            if ch == b'-' {
                dashes += 1;
            } else if ch != b':' && ch != b' ' {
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
    if table.rows == 0 || table.cols == 0 {
        return s;
    }
    let cols = table.cols;
    table_row_source(&mut s, &table.cells[..cols]);
    s.push_str("\n|");
    for c in 0..cols {
        s.push_str(match table.aligns.get(c) {
            Some('c') => " :---: |",
            Some('r') => " ---: |",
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
    let b = trimmed.as_bytes();
    if b.len() < 3 {
        return false;
    }
    let first = b[0];
    if !matches!(first, b'-' | b'*' | b'_') {
        return false;
    }
    let mut marks = 0;
    for &c in b {
        if c == first {
            marks += 1;
        } else if c != b' ' {
            return false;
        }
    }
    marks >= 3
}

fn flush(blocks: &mut Vec<MdBlock>, paragraph: &mut Vec<String>, quote: &mut Vec<String>) {
    if !paragraph.is_empty() {
        blocks.push(MdBlock { kind: MdBlockKind::Paragraph, text: paragraph.join("\n"), ..Default::default() });
        paragraph.clear();
    }
    if !quote.is_empty() {
        blocks.push(MdBlock { kind: MdBlockKind::Quote, text: quote.join("\n"), ..Default::default() });
        quote.clear();
    }
}

/// Splits Markdown into blocks.
pub fn md_parse(source: &str) -> Vec<MdBlock> {
    let mut blocks: Vec<MdBlock> = Vec::new();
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
                blocks.push(MdBlock {
                    kind: MdBlockKind::Code,
                    language: fence_language.take(),
                    text: fence_lines.join("\n"),
                    ..Default::default()
                });
                fence_lines.clear();
                in_fence = false;
            } else {
                fence_lines.push(line.to_string());
            }
            i += 1;
            continue;
        }
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            flush(&mut blocks, &mut paragraph, &mut quote);
            fence_char = tb[0];
            fence_len = tb.iter().take_while(|&&c| c == fence_char).count();
            let language = trim(&trimmed[fence_len..]);
            fence_language = (!language.is_empty()).then(|| language.to_string());
            in_fence = true;
            i += 1;
            continue;
        }
        if trimmed.is_empty() {
            flush(&mut blocks, &mut paragraph, &mut quote);
            i += 1;
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix('>') {
            if !paragraph.is_empty() {
                flush(&mut blocks, &mut paragraph, &mut quote);
            }
            quote.push(trim(rest).to_string());
            i += 1;
            continue;
        }
        if !quote.is_empty() {
            flush(&mut blocks, &mut paragraph, &mut quote);
        }
        // A table: a header row, a delimiter row, then rows until a blank line.
        if is_table_row(trimmed) && i + 1 < n {
            if let Some(aligns) = table_delimiter(trim(lines[i + 1])) {
                let header = table_cells(line);
                let cols = aligns.len();
                if header.len() == cols {
                    flush(&mut blocks, &mut paragraph, &mut quote);
                    let mut t = MdBlock { kind: MdBlockKind::Table, aligns, cols, cells: header, rows: 1, ..Default::default() };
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
                    blocks.push(t);
                    i = k;
                    continue;
                }
            }
        }
        if let Some((level, text)) = heading(trimmed) {
            flush(&mut blocks, &mut paragraph, &mut quote);
            blocks.push(MdBlock { kind: MdBlockKind::Heading, level, text: trim(text).to_string(), ..Default::default() });
            i += 1;
            continue;
        }
        if is_rule(trimmed) {
            flush(&mut blocks, &mut paragraph, &mut quote);
            blocks.push(MdBlock { kind: MdBlockKind::Rule, ..Default::default() });
            i += 1;
            continue;
        }
        if let Some((indent, marker, mut text)) = bullet(line) {
            flush(&mut blocks, &mut paragraph, &mut quote);
            // A task list item carries its box instead of a bullet.
            let mut task = 0;
            if text.starts_with("[ ] ") || text == "[ ]" {
                task = 1;
            } else if text.starts_with("[x] ") || text.starts_with("[X] ") || text == "[x]" || text == "[X]" {
                task = 2;
            }
            if task != 0 {
                text = text[text.len().min(4)..].to_string();
            }
            blocks.push(MdBlock { kind: MdBlockKind::Bullet, indent, marker, text, task, ..Default::default() });
            i += 1;
            continue;
        }
        if paragraph.is_empty() && line.starts_with(' ') {
            if let Some(last) = blocks.last_mut().filter(|b| b.kind == MdBlockKind::Bullet) {
                // Lazy continuation of the previous list item.
                last.text = format!("{}\n{}", last.text, trimmed);
                i += 1;
                continue;
            }
        }
        paragraph.push(line.to_string());
        i += 1;
    }
    if in_fence {
        blocks.push(MdBlock { kind: MdBlockKind::Code, language: fence_language.take(), text: fence_lines.join("\n"), ..Default::default() });
    }
    flush(&mut blocks, &mut paragraph, &mut quote);
    blocks
}

// MARK: - Inline

fn is_space(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\n' | 0x0B | 0x0C | b'\r')
}

fn emit(out: &mut Vec<MdSpan>, flags: u32, text: &[u8], url: Option<&str>) {
    if text.is_empty() && url.is_none() {
        return;
    }
    if url.is_none() {
        if let Some(last) = out.last_mut().filter(|l| l.flags == flags && l.url.is_none()) {
            last.text.push_str(&String::from_utf8_lossy(text));
            return;
        }
    }
    out.push(MdSpan { flags, text: String::from_utf8_lossy(text).into_owned(), url: url.map(str::to_string), image: None });
}

fn is_url_start(s: &[u8], p: usize) -> bool {
    s[p.min(s.len())..].starts_with(b"https://") || s[p.min(s.len())..].starts_with(b"http://")
}

/// Finds the closing `marker` after `p` within `end`; `None` without one. A single marker steps over a doubled span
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

fn triple_emphasis_open(s: &[u8], text: usize, p: usize, end: usize) -> bool {
    let marker = s[p];
    if marker != b'*' && marker != b'_' {
        return false;
    }
    if marker == b'_' && p > text && (s[p - 1].is_ascii_alphanumeric() || s[p - 1] == b'_') {
        return false;
    }
    if end - p <= 3 {
        return false;
    }
    s[p + 1] == marker && s[p + 2] == marker && !is_space(s[p + 3])
}

/// The `>` closing the angle-bracket address that opens at `open`, or `None`: as in CommonMark it ends at a line break
/// or another `<`, and only a title or the closing parenthesis may follow it.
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
    if raw < end && s[raw] == b'<' {
        if let Some(close) = angle_close(s, raw, end) {
            return String::from_utf8_lossy(&s[raw + 1..close]).into_owned();
        }
    }
    let mut stop = raw;
    while stop < end && !is_space(s[stop]) {
        stop += 1;
    }
    String::from_utf8_lossy(&s[raw..stop]).into_owned()
}

const ENTITIES: [(&str, &str); 7] =
    [("&amp;", "&"), ("&lt;", "<"), ("&gt;", ">"), ("&quot;", "\""), ("&#39;", "'"), ("&apos;", "'"), ("&nbsp;", "\u{A0}")];

fn parse_inline(out: &mut Vec<MdSpan>, s: &[u8], text: usize, end: usize, flags: u32) {
    let mut p = text;
    let mut plain: Vec<u8> = Vec::new();
    macro_rules! flush {
        () => {
            if !plain.is_empty() {
                emit(out, flags, &plain, None);
                plain.clear();
            }
        };
    }
    while p < end {
        let mut c = s[p];
        if c == b'\\' && p + 1 < end && b"\\`*_[]()<>#~!|-+.".contains(&s[p + 1]) {
            plain.push(s[p + 1]);
            p += 2;
            continue;
        }
        if c == b'&' {
            // The entities GitHub's renderer leaves in agent replies.
            if let Some((name, value)) = ENTITIES.iter().find(|(name, _)| s[p..end].starts_with(name.as_bytes())) {
                plain.extend_from_slice(value.as_bytes());
                p += name.len();
                continue;
            }
        }
        if c == b'~' && p + 2 < end && s[p + 1] == b'~' && !is_space(s[p + 2]) {
            if let Some(close) = find_close(s, p + 2, end, b"~~").filter(|&close| close > p + 2) {
                flush!();
                parse_inline(out, s, p + 2, close, flags | SPAN_STRIKE);
                p = close + 2;
                continue;
            }
        }
        let image = c == b'!' && p + 1 < end && s[p + 1] == b'[';
        if image {
            p += 1;
            c = b'[';
        }
        if c == b'`' {
            let ticks = s[p..end].iter().take_while(|&&t| t == b'`').count();
            let mut q = p + ticks;
            let mut close = None;
            while q + ticks <= end {
                let k = s[q..q + ticks].iter().take_while(|&&t| t == b'`').count();
                if k == ticks && (q + ticks == end || s[q + ticks] != b'`') {
                    close = Some(q);
                    break;
                }
                q += 1;
            }
            if let Some(close) = close {
                flush!();
                let mut inner = p + ticks;
                let mut inner_len = close - inner;
                if inner_len >= 2 && s[inner] == b' ' && s[inner + inner_len - 1] == b' ' {
                    inner += 1;
                    inner_len -= 2;
                }
                emit(out, flags | SPAN_CODE, &s[inner..inner + inner_len], None);
                p = close + ticks;
                continue;
            }
            plain.extend_from_slice(&s[p..p + ticks]);
            p += ticks;
            continue;
        }
        if triple_emphasis_open(s, text, p, end) {
            let marker: &[u8] = if c == b'*' { b"***" } else { b"___" };
            if let Some(close) = find_close(s, p + 3, end, marker).filter(|&close| close > p + 3) {
                flush!();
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
            let word_before = p > text && (s[p - 1].is_ascii_alphanumeric() || s[p - 1] == b'_');
            if content < end && !is_space(s[content]) && !(c == b'_' && word_before) {
                if let Some(close) = find_close(s, content, end, marker).filter(|&close| close > content) {
                    flush!();
                    parse_inline(out, s, content, close, flags | if doubled { SPAN_BOLD } else { SPAN_ITALIC });
                    p = close + m;
                    continue;
                }
            }
            plain.push(c);
            p += 1;
            continue;
        }
        if c == b'[' {
            let mut close = None;
            let mut depth = 0;
            for (q, &ch) in s.iter().enumerate().take(end).skip(p) {
                if ch == b'[' {
                    depth += 1;
                } else if ch == b']' {
                    depth -= 1;
                    if depth == 0 {
                        close = Some(q);
                        break;
                    }
                }
            }
            if let Some(close) = close.filter(|&close| close + 1 < end && s[close + 1] == b'(') {
                // Parentheses inside the URL come in pairs, as in Wikipedia's links; in angle brackets they are any.
                let mut from = close + 2;
                if from < end && s[from] == b'<' {
                    if let Some(angle) = angle_close(s, from, end) {
                        from = angle + 1;
                    }
                }
                let mut paren = None;
                let mut parens = 0i32;
                for (q, &ch) in s.iter().enumerate().take(end).skip(from) {
                    if ch == b'(' {
                        parens += 1;
                    } else if ch == b')' {
                        if parens == 0 {
                            paren = Some(q);
                            break;
                        }
                        parens -= 1;
                    }
                }
                if let Some(paren) = paren {
                    let url = link_destination(s, close + 2, paren);
                    flush!();
                    let link = flags | SPAN_LINK | if image { SPAN_IMAGE } else { 0 };
                    let mut label = Vec::new();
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
                        if image {
                            if let Some(last) = out.last_mut() {
                                last.image = Some(url.clone());
                            }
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
        if c == b'<' && is_url_start(&s[..end], p + 1) {
            if let Some(close) = s[p..end].iter().position(|&ch| ch == b'>').map(|k| p + k) {
                flush!();
                let url = String::from_utf8_lossy(&s[p + 1..close]).into_owned();
                emit(out, flags | SPAN_LINK, url.as_bytes(), Some(&url));
                p = close + 1;
                continue;
            }
        }
        if is_url_start(&s[..end], p) && (p == text || !s[p - 1].is_ascii_alphanumeric()) {
            let mut q = p;
            while q < end && !is_space(s[q]) && !matches!(s[q], b'<' | b'>' | b'"' | b')') {
                q += 1;
            }
            while q > p && b".,;:!?".contains(&s[q - 1]) {
                q -= 1;
            }
            flush!();
            let url = String::from_utf8_lossy(&s[p..q]).into_owned();
            emit(out, flags | SPAN_LINK, url.as_bytes(), Some(&url));
            p = q;
            continue;
        }
        plain.push(c);
        p += 1;
    }
    flush!();
}

/// Inline syntax: `code`, **bold**, *italic*, ~~strike~~, [text](url), ![alt](url), <url>, bare URLs and HTML
/// entities. A link's address may be in angle brackets and be followed by a title, which is dropped. Newlines stay in
/// the text.
pub fn md_inline(text: &str) -> Vec<MdSpan> {
    let mut out = Vec::new();
    let s = text.as_bytes();
    parse_inline(&mut out, s, 0, s.len(), 0);
    out
}

/// The text with inline markers removed.
pub fn md_plain(text: &str) -> String {
    md_inline(text).into_iter().map(|s| s.text).collect()
}

// MARK: - Pictures

// TODO(wire): core::remote_image. `remote_image_address` and `remote_image_url` from core/remote_image.c.
fn authority_end(s: &str) -> usize {
    s.find(['/', '?', '#']).unwrap_or(s.len())
}

/// Whether a picture may be fetched from `url`: HTTPS, with a host and no credentials in it.
fn remote_image_address(url: &str) -> bool {
    if url.len() < 8 || !url.is_char_boundary(8) || !url[..8].eq_ignore_ascii_case("https://") {
        return false;
    }
    let authority = &url[8..];
    let end = authority_end(authority);
    // The host ends at a path or at the end, and is spelled with nothing but what a host name, a port or an IPv6
    // literal has.
    if end == 0 || authority.starts_with(':') || (end < authority.len() && authority.as_bytes()[end] != b'/') {
        return false;
    }
    if !authority[..end].bytes().all(|c| c.is_ascii_alphanumeric() || b"-._:[]".contains(&c)) {
        return false;
    }
    authority[end..].bytes().all(|c| c > 32 && c != 127 && c != b'\\')
}

/// The same, for a link whose path ends in a picture file's extension, whatever its query.
fn remote_image_url(url: &str) -> bool {
    if !remote_image_address(url) {
        return false;
    }
    let rest = &url[8..];
    let path = &rest[authority_end(rest)..];
    let path = &path[..path.find(['?', '#']).unwrap_or(path.len())];
    let name = &path[path.rfind('/').map_or(0, |k| k + 1)..];
    let Some(dot) = name.rfind('.') else { return false };
    let ext = &name[dot..];
    [".png", ".jpg", ".jpeg", ".gif", ".bmp", ".webp"].iter().any(|e| ext.eq_ignore_ascii_case(e))
}

/// The address of the picture a span stands for: an image's own, or a link's when it names a picture file.
fn span_picture(span: &MdSpan) -> Option<&str> {
    if let Some(image) = &span.image {
        return remote_image_address(image).then_some(image.as_str());
    }
    span.url.as_deref().filter(|u| remote_image_url(u))
}

/// The pictures a block links to, in order and each address once: `![alt](url)` over HTTPS, and any link to a picture
/// file. Code has none.
pub fn md_block_images(block: &MdBlock) -> Vec<MdImage> {
    let texts: &[String] = match block.kind {
        MdBlockKind::Table => &block.cells,
        MdBlockKind::Code | MdBlockKind::Rule => &[],
        _ => std::slice::from_ref(&block.text),
    };
    let mut images: Vec<MdImage> = Vec::new();
    for text in texts {
        // Nothing is fetched but over HTTPS, so most text is passed without reading its spans.
        if !icontains(text, "https://") {
            continue;
        }
        let spans = md_inline(text);
        // The picture the span before stood for, whose words the next may continue.
        let mut last: Option<&str> = None;
        for span in &spans {
            let picture = span_picture(span);
            let continues = matches!((picture, last), (Some(a), Some(b)) if a == b);
            last = picture;
            let Some(picture) = picture else { continue };
            if continues {
                if let Some(prev) = images.last_mut() {
                    prev.alt.push_str(&span.text);
                    continue;
                }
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
/// blocks kept whole; trimmed.
pub fn visible_markdown(body: &str) -> String {
    let mut bare = String::new();
    let mut p = body;
    while !p.is_empty() {
        if let Some(rest) = p.strip_prefix("<!--") {
            match rest.find("-->") {
                Some(end) => p = &rest[end + 3..],
                None => break,
            }
            continue;
        }
        let ch = p.chars().next().unwrap_or_default();
        bare.push(ch);
        p = &p[ch.len_utf8()..];
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_of_each_kind() {
        let b = md_parse("# Title\n\nPara one\nline two\n\n- a\n- [x] done\n2. two\n\n> quote\n\n```rust\nfn x() {}\n```\n\n---\n");
        let kinds: Vec<MdBlockKind> = b.iter().map(|b| b.kind).collect();
        use MdBlockKind::*;
        assert_eq!(kinds, [Heading, Paragraph, Bullet, Bullet, Bullet, Quote, Code, Rule]);
        assert_eq!(b[0].text, "Title");
        assert_eq!(b[1].text, "Para one\nline two");
        assert_eq!(b[3].task, 2);
        assert_eq!(b[3].text, "done");
        assert_eq!(b[4].marker, "2.");
        assert_eq!(b[6].language.as_deref(), Some("rust"));
        assert_eq!(b[6].text, "fn x() {}");
    }

    #[test]
    fn tables_round_trip() {
        let b = md_parse("| A | B |\n|:-:|--:|\n| 1 | x \\| y |\n| 2 |");
        assert_eq!(b.len(), 1);
        let t = &b[0];
        assert_eq!((t.rows, t.cols), (3, 2));
        assert_eq!(t.aligns, ['c', 'r']);
        assert_eq!(t.cells[3], "x | y");
        assert_eq!(t.cells[5], "");
        assert_eq!(md_table_source(t), "| A | B |\n| :---: | ---: |\n| 1 | x \\| y |\n| 2 |  |");
    }

    #[test]
    fn inline_spans() {
        let s = md_inline("a **b** *c* `d` ~~e~~ [f](https://x.io/) snake_case_name");
        assert_eq!(md_plain("a **b** *c* `d` ~~e~~ [f](https://x.io/)"), "a b c d e f");
        assert!(s.iter().any(|s| s.flags == SPAN_BOLD && s.text == "b"));
        assert!(s.iter().any(|s| s.flags == SPAN_ITALIC && s.text == "c"));
        assert!(s.iter().any(|s| s.flags == SPAN_CODE && s.text == "d"));
        assert!(s.iter().any(|s| s.flags == SPAN_STRIKE && s.text == "e"));
        assert!(s.iter().any(|s| s.flags == SPAN_LINK && s.text == "f" && s.url.as_deref() == Some("https://x.io/")));
        assert!(s.last().unwrap().text.ends_with("snake_case_name"));
        let bare = md_inline("see https://example.com/a.");
        assert_eq!(bare[1].url.as_deref(), Some("https://example.com/a"));
        assert_eq!(md_plain("&lt;b&gt; \\*"), "<b> *");
    }

    #[test]
    fn block_images() {
        let b = md_parse("![cat](https://h.io/c.png) and [pic](https://h.io/d.jpg?x=1) and [page](https://h.io/p)");
        let images = md_block_images(&b[0]);
        assert_eq!(images, [
            MdImage { url: "https://h.io/c.png".into(), alt: "cat".into() },
            MdImage { url: "https://h.io/d.jpg?x=1".into(), alt: "pic".into() },
        ]);
        assert!(md_block_images(&md_parse("```\nhttps://h.io/c.png\n```")[0]).is_empty());
    }

    #[test]
    fn visible_markdown_drops_html() {
        assert_eq!(visible_markdown("<!-- c -->\nHi\n<img src=x>\n```\n<kept>\n```\n"), "Hi\n```\n<kept>\n```");
    }
}
