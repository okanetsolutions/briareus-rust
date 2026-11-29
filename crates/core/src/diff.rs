//! Port of core/diff.c: one line of a unified diff patch, numbered from its hunk header.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiffKind {
    Hunk,
    Added,
    Removed,
    Context,
    Note,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffLine {
    pub id: i32,
    pub kind: DiffKind,
    pub text: String,
    /// 0 when the side has no number.
    pub old_line: i32,
    pub new_line: i32,
}

/// C's `strtol` in base 10: leading whitespace, an optional sign, then digits. The value and how many bytes were read
/// (0 when there were no digits).
pub(crate) fn strtol(s: &[u8]) -> (i64, usize) {
    let mut p = 0;
    while p < s.len() && crate::strutil::is_space(s[p]) {
        p += 1;
    }
    let mut negative = false;
    if p < s.len() && (s[p] == b'+' || s[p] == b'-') {
        negative = s[p] == b'-';
        p += 1;
    }
    let start = p;
    let mut v: i64 = 0;
    while p < s.len() && s[p].is_ascii_digit() {
        v = v.saturating_mul(10).saturating_add((s[p] - b'0') as i64);
        p += 1;
    }
    if p == start {
        return (0, 0);
    }
    (if negative { -v } else { v }, p)
}

/// "@@ -10,3 +10,4 @@ context": where each side starts.
fn hunk_start(header: &str) -> Option<(i32, i32)> {
    let parts: Vec<&str> = header.split(' ').collect();
    if parts.len() < 3 || !parts[1].starts_with('-') || !parts[2].starts_with('+') {
        return None;
    }
    let side = |part: &str| -> Option<i32> {
        let rest = &part.as_bytes()[1..];
        let (v, n) = strtol(rest);
        (n != 0 && (n == rest.len() || rest[n] == b',')).then_some(v as i32)
    };
    Some((side(parts[1])?, side(parts[2])?))
}

/// Parses a patch into lines. Lines split on any newline (LF, CR LF or a lone CR); a trailing empty line is the
/// patch's final newline, not content.
pub fn diff_parse(patch: &str) -> Vec<DiffLine> {
    let b = patch.as_bytes();
    let mut raw: Vec<&str> = Vec::new();
    let mut p = 0usize;
    loop {
        let mut end = p;
        while end < b.len() && b[end] != b'\n' && b[end] != b'\r' {
            end += 1;
        }
        raw.push(&patch[p..end]);
        if end >= b.len() {
            break;
        }
        if b[end] == b'\r' && b.get(end + 1) == Some(&b'\n') {
            end += 1;
        }
        p = end + 1;
    }
    if raw.last().is_some_and(|l| l.is_empty()) {
        raw.pop();
    }
    let (mut old_line, mut new_line) = (0, 0);
    let mut lines = Vec::with_capacity(raw.len());
    for (i, line) in raw.iter().enumerate() {
        let mut d = DiffLine { id: i as i32, kind: DiffKind::Context, text: String::new(), old_line: 0, new_line: 0 };
        if line.starts_with("@@") {
            if let Some((o, w)) = hunk_start(line) {
                old_line = o;
                new_line = w;
            }
            d.kind = DiffKind::Hunk;
            d.text = line.to_string();
        } else if let Some(rest) = line.strip_prefix('\\') {
            d.kind = DiffKind::Note;
            d.text = rest.trim_start_matches(' ').to_string();
        } else if let Some(rest) = line.strip_prefix('+') {
            d.kind = DiffKind::Added;
            d.text = rest.to_string();
            d.new_line = new_line;
            new_line += 1;
        } else if let Some(rest) = line.strip_prefix('-') {
            d.kind = DiffKind::Removed;
            d.text = rest.to_string();
            d.old_line = old_line;
            old_line += 1;
        } else {
            // The first column is dropped whatever it is; an empty line is context as it stands.
            // (C drops one byte; a whole character keeps the text UTF-8.)
            let mut chars = line.chars();
            chars.next();
            d.text = chars.as_str().to_string();
            d.old_line = old_line;
            d.new_line = new_line;
            old_line += 1;
            new_line += 1;
        }
        lines.push(d);
    }
    lines
}
