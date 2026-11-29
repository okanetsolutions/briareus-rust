//! Port of core/repo.c: a project's repository as the Files tab browses it. The tree `repo_tree` lists at one branch,
//! in the order the tab shows it (folders before files at every level, names sorted the way people sort them), a file
//! finder that ranks paths against a typed query as PhpStorm's Go to File does, one file as `repo_file` answers it, and
//! that file's lines. The colours are [`crate::highlight`]; the local index is [`crate::repo_index`].
//!
//! The C's `-1` for "not found" is `None` here, and its comparison ints are [`Ordering`].

use crate::json::Json;
use std::cmp::Ordering;

// MARK: - Names

fn lower(c: u8) -> u8 {
    c.to_ascii_lowercase()
}

/// Two names as people sort them: case ignored, and runs of digits by their value ("file2" before "file10")
/// (`repo_name_compare`).
pub fn repo_name_compare(a: &str, b: &str) -> Ordering {
    name_compare(a.as_bytes(), b.as_bytes())
}

fn name_compare(a: &[u8], b: &[u8]) -> Ordering {
    let (alen, blen) = (a.len(), b.len());
    let (mut i, mut j) = (0usize, 0usize);
    let digit = |s: &[u8], k: usize| s.get(k).is_some_and(u8::is_ascii_digit);
    while i < alen && j < blen {
        if digit(a, i) && digit(b, j) {
            // Runs of digits by their value: leading zeros dropped, then the longer run is the larger number.
            while a[i] == b'0' && digit(a, i + 1) {
                i += 1;
            }
            while b[j] == b'0' && digit(b, j + 1) {
                j += 1;
            }
            let (mut ai, mut bj) = (i, j);
            while digit(a, ai) {
                ai += 1;
            }
            while digit(b, bj) {
                bj += 1;
            }
            if ai - i != bj - j {
                return (ai - i).cmp(&(bj - j));
            }
            match a[i..ai].cmp(&b[j..bj]) {
                Ordering::Equal => {}
                c => return c,
            }
            i = ai;
            j = bj;
            continue;
        }
        let (ca, cb) = (lower(a[i]), lower(b[j]));
        if ca != cb {
            return ca.cmp(&cb);
        }
        i += 1;
        j += 1;
    }
    (alen - i).cmp(&(blen - j))
}

// MARK: - Tree

/// A file or folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepoEntry {
    pub path: String,
    /// 0 at the root.
    pub depth: i32,
    pub folder: bool,
    /// A folder the tab shows unfolded; the tab's own state, false as read.
    pub open: bool,
    /// A file's size in bytes; -1 for a folder or when the server sent none.
    pub size: i64,
}

impl RepoEntry {
    /// The name, past the path's last slash.
    pub fn name(&self) -> &str {
        self.path.rsplit_once('/').map_or(&self.path, |(_, name)| name)
    }
}

/// What `repo_tree` answers. `entries` are in the order the tab lists them: each folder followed by everything in it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RepoTree {
    /// The branch, tag or commit read.
    pub git_ref: String,
    /// The commit it pointed at; files are read at it so they match the tree. `None` when not sent.
    pub sha: Option<String>,
    /// GitHub stopped listing early (past 100,000 entries).
    pub truncated: bool,
    pub entries: Vec<RepoEntry>,
    /// Indices into `entries` sorted by path, for [`RepoTree::find`].
    by_path: Vec<usize>,
}

/// Two entries in the order the tab lists them: a folder before what is in it, and at each level folders before files,
/// then by name as people sort them, then byte by byte so the order is total.
fn tree_compare(x: &RepoEntry, y: &RepoEntry) -> Ordering {
    let (mut a, mut b) = (x.path.as_bytes(), y.path.as_bytes());
    loop {
        let as_ = a.iter().position(|&c| c == b'/');
        let bs = b.iter().position(|&c| c == b'/');
        let al = as_.unwrap_or(a.len());
        let bl = bs.unwrap_or(b.len());
        if a[..al] == b[..bl] {
            match (as_, bs) {
                (None, None) => return Ordering::Equal,
                (None, _) => return Ordering::Less, // `x` holds `y`
                (_, None) => return Ordering::Greater,
                (Some(sa), Some(sb)) => {
                    a = &a[sa + 1..];
                    b = &b[sb + 1..];
                    continue;
                }
            }
        }
        let fa = as_.is_some() || x.folder;
        let fb = bs.is_some() || y.folder;
        if fa != fb {
            return if fa { Ordering::Less } else { Ordering::Greater };
        }
        match name_compare(&a[..al], &b[..bl]) {
            Ordering::Equal => {}
            c => return c,
        }
        let m = al.min(bl);
        match a[..m].cmp(&b[..m]) {
            Ordering::Equal => {}
            c => return c,
        }
        return al.cmp(&bl);
    }
}

/// Sorts by path and drops the repeats, keeping the first of each.
fn sort_unique(entries: &mut Vec<RepoEntry>) {
    entries.sort_by(|x, y| x.path.cmp(&y.path));
    entries.dedup_by(|later, kept| later.path == kept.path);
}

impl RepoTree {
    /// Needs an object with an `entries` array; entries without a path are skipped, and the folders a truncated list
    /// skipped are put back above the files in them (`repo_tree_parse`).
    pub fn parse(value: &Json) -> Option<RepoTree> {
        let list = value.get("entries");
        if !value.is_object() || !list.is_array() {
            return None;
        }
        let mut entries: Vec<RepoEntry> = Vec::with_capacity(list.count());
        for e in list.items() {
            let Some(path) = e.get("path").str_nonempty() else { continue };
            let folder = e.get("type").str() == Some("tree");
            let size = if folder { -1 } else { e.get("size").num().filter(|&s| s >= 0.0).map_or(-1, |s| s as i64) };
            entries.push(RepoEntry { path: path.to_string(), depth: 0, folder, open: false, size });
        }
        sort_unique(&mut entries);
        // A folder the list skipped (a truncated tree) is still drawn above the files in it: each round adds the parents
        // missing one level up, until none is.
        loop {
            let before = entries.len();
            let mut added = Vec::new();
            for e in &entries[..before] {
                let Some((parent, _)) = e.path.rsplit_once('/') else { continue };
                if entries[..before].binary_search_by(|x| x.path.as_str().cmp(parent)).is_ok() {
                    continue;
                }
                added.push(RepoEntry { path: parent.to_string(), depth: 0, folder: true, open: false, size: -1 });
            }
            if added.is_empty() {
                break;
            }
            entries.extend(added);
            sort_unique(&mut entries);
        }
        // Listed in the tab's order, remembering each entry's place by path for find.
        let mut ranked: Vec<usize> = (0..entries.len()).collect();
        ranked.sort_by(|&x, &y| tree_compare(&entries[x], &entries[y]));
        let mut by_path = vec![0usize; entries.len()];
        let mut ordered = Vec::with_capacity(entries.len());
        for (i, &rank) in ranked.iter().enumerate() {
            let mut e = entries[rank].clone();
            e.depth = e.path.bytes().filter(|&c| c == b'/').count() as i32;
            by_path[rank] = i;
            ordered.push(e);
        }
        Some(RepoTree {
            git_ref: value.get("ref").str_or("").to_string(),
            sha: value.get("sha").dup_str(),
            truncated: value.get("truncated").bool_is(true),
            entries: ordered,
            by_path,
        })
    }

    /// The entry with this path (`repo_tree_find`).
    pub fn find(&self, path: &str) -> Option<usize> {
        self.by_path
            .binary_search_by(|&index| self.entries[index].path.as_str().cmp(path))
            .ok()
            .map(|at| self.by_path[at])
    }

    /// The entry after `index` and everything in it: the next row when `index` is a folder that is folded
    /// (`repo_tree_skip`).
    pub fn skip(&self, index: usize) -> usize {
        let count = self.entries.len();
        if index >= count {
            return count;
        }
        let mut next = index + 1;
        if self.entries[index].folder {
            while next < count && self.entries[next].depth > self.entries[index].depth {
                next += 1;
            }
        }
        next
    }

    /// Unfolds the folders that hold `path`, so its row shows (`repo_tree_reveal`).
    pub fn reveal(&mut self, path: &str) {
        for (at, _) in path.match_indices('/') {
            if let Some(index) = self.find(&path[..at])
                && self.entries[index].folder
            {
                self.entries[index].open = true;
            }
        }
    }

    /// How many files the tree lists (`repo_tree_file_count`).
    pub fn file_count(&self) -> usize {
        self.entries.iter().filter(|e| !e.folder).count()
    }
}

// MARK: - Go to file

/// A word starts at the path's start, after / _ - . or a space, and at a capital after a small letter.
fn word_start(s: &[u8], i: usize) -> bool {
    if i == 0 {
        return true;
    }
    let prev = s[i - 1];
    matches!(prev, b'/' | b'_' | b'-' | b'.' | b' ') || (s[i].is_ascii_uppercase() && prev.is_ascii_lowercase())
}

/// Greedy from `start`. With `starts`, each character goes at a word's start or right after the last one matched when
/// there is one, else anywhere after the last; without it, at its first place after the last (a plain subsequence).
fn score_from(query: &[u8], path: &[u8], start: usize, starts: bool) -> Option<i32> {
    let n = path.len();
    let mut at = start;
    let mut last: Option<usize> = None;
    let mut total = 0i32;
    let next_to_last = |i: usize, last: Option<usize>| last.is_some_and(|l| i == l + 1);
    for &q in query {
        let mut found = None;
        if starts {
            found = (at..n).find(|&i| lower(path[i]) == q && (word_start(path, i) || next_to_last(i, last)));
        }
        if found.is_none() {
            found = (at..n).find(|&i| lower(path[i]) == q);
        }
        let found = found?;
        if next_to_last(found, last) {
            total += 8;
        }
        if word_start(path, found) {
            total += 5;
        }
        total -= (found - at).min(10) as i32;
        last = Some(found);
        at = found + 1;
    }
    Some(if starts { total } else { total - 10 })
}

/// Word starts first; when that greedy choice leaves the rest of the query unmatched, a plain subsequence, scored lower.
fn score_in(query: &[u8], path: &[u8], start: usize) -> Option<i32> {
    score_from(query, path, start, true).or_else(|| score_from(query, path, start, false))
}

/// A path's score for a query already lowered and stripped of spaces; `None` when the query is not in it in order
/// (`repo_match_score`).
pub fn repo_match_score(query: &str, path: &str) -> Option<i32> {
    if query.is_empty() {
        return None;
    }
    let (q, p) = (query.as_bytes(), path.as_bytes());
    let name = path.rfind('/').map_or(0, |slash| slash + 1);
    // Inside the name alone when the query holds no slash and fits there; otherwise across the whole path.
    if !query.contains('/')
        && let Some(score) = score_in(q, p, name)
    {
        return Some(score + 1000);
    }
    score_in(q, p, 0)
}

/// A query lowered and stripped of spaces and tabs, as the finders match it.
pub(crate) fn query_key(query: &str) -> String {
    query.chars().filter(|&c| c != ' ' && c != '\t').map(|c| c.to_ascii_lowercase()).collect()
}

/// The files a query finds, best first, at most `limit` of them, as indices into `tree.entries`: the query's
/// characters in order, case and spaces ignored, and a "/" in it matching across folders. A match inside the file's own
/// name beats one spread over its folders, a run of characters beats scattered ones, and a match at a word's start
/// beats one inside it. An empty query finds nothing (`repo_find_files`).
pub fn repo_find_files(tree: &RepoTree, query: &str, limit: usize) -> Vec<usize> {
    let q = query_key(query);
    if q.is_empty() || limit == 0 {
        return Vec::new();
    }
    let mut found: Vec<(i32, usize)> = tree
        .entries
        .iter()
        .enumerate()
        .filter(|(_, e)| !e.folder)
        .filter_map(|(i, e)| repo_match_score(&q, &e.path).map(|score| (score, i)))
        .collect();
    found.sort_by(|&(sa, a), &(sb, b)| {
        let (pa, pb) = (&tree.entries[a].path, &tree.entries[b].path);
        sb.cmp(&sa).then(pa.len().cmp(&pb.len())).then_with(|| pa.cmp(pb))
    });
    found.truncate(limit);
    found.into_iter().map(|(_, i)| i).collect()
}

// MARK: - One file

/// What `repo_file` answers for one file.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RepoFile {
    pub path: String,
    pub git_ref: String,
    pub url: Option<String>,
    pub size: i64,
    /// The text; `None` for a file shown only by its size.
    pub content: Option<String>,
    /// It does not read as UTF-8 text.
    pub binary: bool,
    /// It is over 1 MB, and only its size is sent.
    pub too_large: bool,
}

impl RepoFile {
    /// Needs an object with a string `path` (`repo_file_parse`).
    pub fn parse(value: &Json) -> Option<RepoFile> {
        let path = value.get("path").str()?;
        if !value.is_object() {
            return None;
        }
        Some(RepoFile {
            path: path.to_string(),
            git_ref: value.get("ref").str_or("").to_string(),
            url: value.get("url").dup_str(),
            size: value.get("size").num().filter(|&s| s >= 0.0).map_or(0, |s| s as i64),
            content: value.get("content").dup_str(),
            binary: value.get("binary").bool_is(true),
            too_large: value.get("tooLarge").bool_is(true),
        })
    }
}

/// One line of a text, as byte offsets into it: no line break, and no "\r" before one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RepoLine {
    pub start: usize,
    pub len: usize,
}

/// The lines of a text; one that ends in a line break has no empty line after it (`repo_lines`).
pub fn repo_lines(text: &str) -> Vec<RepoLine> {
    let s = text.as_bytes();
    let mut lines = Vec::new();
    let mut start = 0usize;
    for (i, &c) in s.iter().enumerate() {
        if c != b'\n' {
            continue;
        }
        let mut len = i - start;
        if len > 0 && s[i - 1] == b'\r' {
            len -= 1;
        }
        lines.push(RepoLine { start, len });
        start = i + 1;
    }
    if start < s.len() {
        let mut len = s.len() - start;
        if s[s.len() - 1] == b'\r' {
            len -= 1;
        }
        lines.push(RepoLine { start, len });
    }
    lines
}
