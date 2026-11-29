//! Port of core/saved_prompt.c: the prompt library (`/prompts`). Lists retain server identities and scope; writes are
//! whitelisted and validated at the wire boundary against the server's limits, measured in UTF-16 units as JavaScript
//! measures them.
//!
//! The C rejected invalid UTF-8 here; a Rust `&str` cannot hold any, so that check has no counterpart.

use crate::json::Json;

/// The longest title the server takes, in UTF-16 units.
pub const TITLE_LIMIT: usize = 120;
/// The longest body the server takes, in UTF-16 units.
pub const BODY_LIMIT: usize = 20000;

/// Whether a token of `permission`, held to `repos`, may save a prompt scoped to `repo` (`None`: every project).
pub fn saved_prompt_scope_allowed(permission: Option<&str>, repos: &[String], repo: Option<&str>) -> bool {
    match permission {
        Some("admin") => true,
        Some("read" | "manage") => repo.is_some_and(|r| repos.iter().any(|x| x == r)),
        _ => false,
    }
}

/// JavaScript's `String.prototype.trim` whitespace.
pub(crate) fn js_space(c: char) -> bool {
    matches!(c as u32, 9..=13 | 0x2000..=0x200a | 32 | 0xa0 | 0x1680 | 0x2028 | 0x2029 | 0x202f | 0x205f | 0x3000 | 0xfeff)
}

/// Server `String.trim` for a title; a body loses surrounding blank lines and trailing whitespace, keeping the
/// indentation before its first nonblank line (savedprompts.js). `None` when nothing is left or it is over `max`.
fn normalized(text: &str, body: bool, max: usize) -> Option<&str> {
    let (mut start, mut end, mut units, mut kept_units) = (0usize, 0usize, 0usize, 0usize);
    let mut leading = true;
    for (i, c) in text.char_indices() {
        let offset = i + c.len_utf8();
        if leading && js_space(c) {
            if !body || c == '\n' {
                start = offset;
            }
        } else {
            leading = false;
            units += c.len_utf16();
            if !js_space(c) {
                end = offset;
                kept_units = units;
            }
        }
    }
    // Leading body indentation counts toward the JS length too.
    if body && end > start {
        kept_units = text[start..end].encode_utf16().count();
    }
    if end == 0 || kept_units > max {
        return None;
    }
    Some(&text[start..end])
}

fn field(out: &mut Json, args: &Json, key: &str, body: bool, max: usize, required: bool) -> bool {
    if !args.has_key(key) && !required {
        return true;
    }
    let Some(value) = args.get(key).str().and_then(|s| normalized(s, body, max)) else { return false };
    out.set(key, value);
    true
}

/// Defense at the wire boundary: whitelists and validates `title`, `body` and, for a create, `repo`; an edit keeps
/// `id` and needs at least one field (a partial PUT). `None` for empty required fields, the wrong types or the
/// server's UTF-16 length limits.
pub fn saved_prompt_wire(args: &Json, create: bool) -> Option<Json> {
    let mut out = Json::object();
    if !(field(&mut out, args, "title", false, TITLE_LIMIT, create) && field(&mut out, args, "body", true, BODY_LIMIT, create)) {
        return None;
    }
    if create {
        let repo = args.get("repo");
        if !repo.is_null() && !repo.is_string() {
            return None;
        }
        if let Some(r) = repo.str_nonempty() {
            out.set("repo", r);
        }
    } else {
        let id = args.get("id").int_or(0);
        if id <= 0 || out.count() == 0 {
            return None;
        }
        out.set_num("id", id as f64);
    }
    Some(out)
}

/// A create, with the chosen scope.
pub fn saved_prompt_create(title: Option<&str>, body: Option<&str>, repo: Option<&str>) -> Option<Json> {
    let mut args = Json::object();
    args.set_str("title", title);
    args.set_str("body", body);
    args.set_str("repo", repo);
    saved_prompt_wire(&args, true)
}

/// An edit of `original`: only a changed title or body, never scope or order. An unchanged edit is an empty object.
pub fn saved_prompt_edit(original: &Json, title: Option<&str>, body: Option<&str>) -> Option<Json> {
    let mut out = saved_prompt_create(title, body, None)?;
    if original.get("id").int_or(0) <= 0 {
        return None;
    }
    if out.get("title").str() == original.get("title").str() {
        out.remove("title");
    }
    if out.get("body").str() == original.get("body").str() {
        out.remove("body");
    }
    if out.count() > 0 {
        out.set("id", original.get("id").clone());
    }
    Some(out)
}

/// The prompts of a `prompts` answer that apply to `repo` (all of them for `None`), by `sortOrder` then title.
/// `None` for a malformed answer; a valid empty one is an empty array.
pub fn saved_prompt_list(answer: &Json, repo: Option<&str>) -> Option<Json> {
    let rows = answer.get("prompts").as_array()?;
    let mut out: Vec<Json> = rows
        .iter()
        .filter(|p| p.get("title").str_nonempty().is_some() && p.get("body").str().is_some())
        .filter(|p| match (repo, p.get("repo").str_nonempty()) {
            (Some(r), Some(scope)) => r == scope,
            _ => true,
        })
        .cloned()
        .collect();
    out.sort_by(|x, y| {
        let xo = x.get("sortOrder").num_or(f64::INFINITY);
        let yo = y.get("sortOrder").num_or(f64::INFINITY);
        xo.partial_cmp(&yo)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| x.get("title").str_or("").as_bytes().cmp(y.get("title").str_or("").as_bytes()))
    });
    Some(Json::Array(out))
}

/// The row with that id, or `None` (always for an id below 1).
pub fn saved_prompt_find(rows: &Json, id: i32) -> Option<&Json> {
    if id <= 0 {
        return None;
    }
    rows.items().iter().find(|r| r.get("id").int_or(0) == id)
}

/// A prompt's body put into a draft: after a blank line when the draft has text, else the body alone.
pub fn saved_prompt_insert(draft: Option<&str>, body: Option<&str>) -> String {
    let draft = draft.unwrap_or("");
    let body = body.unwrap_or("");
    if normalized(draft, false, usize::MAX).is_some() { format!("{draft}\n\n{body}") } else { body.to_string() }
}
