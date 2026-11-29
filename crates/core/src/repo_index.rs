//! Port of core/repo_index.c (declared in repo.h): a repository's files kept on this PC for the Files tab's searches.
//! Which files are worth keeping, the declarations found in them, the bytes on disk, bringing the index in line with a
//! newer tree, and Go to Class, Go to Symbol and Find in Files over it.

use crate::highlight::{CodeKind, CodeLexer, code_language_of};
use crate::json::Json;
use crate::repo::{RepoTree, query_key, repo_lines, repo_match_score};

/// The most files an index holds; GitHub's rate limit makes more a long wait.
pub const REPO_INDEX_MAX_FILES: usize = 5000;
/// The most bytes of source: the cache reads back no file over 256 MB, so an index past that would be read anew on
/// every launch.
pub const REPO_INDEX_MAX_BYTES: usize = 192 * 1024 * 1024;

// MARK: - What is indexed

const SKIPPED_FOLDERS: &[&str] =
    &["vendor", "node_modules", "bower_components", "dist", "build", "coverage", ".git", ".next", ".nuxt", ".cache", "target"];
const SKIPPED_SUFFIXES: &[&str] = &[".min.js", ".min.css", ".map", ".lock", "-lock.json", "-lock.yaml", ".bundle.js"];
const TEXT_EXTENSIONS: &[&str] = &["md", "markdown", "txt", "rst"];

fn in_list(list: &[&str], word: &[u8]) -> bool {
    list.iter().any(|w| w.as_bytes() == word)
}

/// Whether a file of the tree is worth indexing: source or text in a language the colours know, at most 1 MB, and not
/// under a folder of dependencies or build output (vendor/, node_modules/, dist/, ...), minified, a source map or a
/// lock file (`repo_indexable`).
pub fn repo_indexable(path: &str, size: i64) -> bool {
    if path.is_empty() || size > 1024 * 1024 || path.contains(['\r', '\n']) {
        return false;
    }
    let lower = path.to_ascii_lowercase();
    // A folder of dependencies or build output anywhere above the file.
    let folders = lower.rsplit_once('/').map_or("", |(dir, _)| dir);
    if !folders.is_empty() && folders.split('/').any(|f| in_list(SKIPPED_FOLDERS, f.as_bytes())) {
        return false;
    }
    if SKIPPED_SUFFIXES.iter().any(|s| lower.ends_with(s)) {
        return false;
    }
    if code_language_of(path).name() == "Text" {
        let name = lower.rsplit_once('/').map_or(lower.as_str(), |(_, n)| n);
        return name.rsplit_once('.').is_some_and(|(_, ext)| in_list(TEXT_EXTENSIONS, ext.as_bytes()));
    }
    true
}

// MARK: - Declarations

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SymbolKind {
    /// A class, interface, trait, enum, struct, type, ...
    Class,
    /// A function or method.
    Function,
    Constant,
}

/// A declaration found in a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepoSymbol {
    pub name: String,
    /// The class a method or constant is declared in; `None` at the top level.
    pub container: Option<String>,
    pub kind: SymbolKind,
    /// The index's file it is in.
    pub file: usize,
    /// From 1.
    pub line: i32,
}

fn ident_start(c: u8) -> bool {
    c.is_ascii_alphabetic() || c == b'_' || c == b'$' || c >= 0x80
}
fn ident_char(c: u8) -> bool {
    ident_start(c) || c.is_ascii_digit()
}
fn is_blank(c: u8) -> bool {
    c == b' ' || c == b'\t'
}
fn skip_spaces(s: &[u8], mut i: usize) -> usize {
    while i < s.len() && is_blank(s[i]) {
        i += 1;
    }
    i
}
fn ident_end(s: &[u8], mut i: usize) -> usize {
    while i < s.len() && ident_char(s[i]) {
        i += 1;
    }
    i
}
/// `list` names languages separated by "|".
fn language_in(language: &str, list: &str) -> bool {
    list.split('|').any(|l| l == language)
}

/// A word that declares what follows it, in the languages that have it (`None`: every language).
struct Declarer {
    word: &'static str,
    kind: SymbolKind,
    languages: Option<&'static str>,
}

const fn declarer(word: &'static str, kind: SymbolKind, languages: Option<&'static str>) -> Declarer {
    Declarer { word, kind, languages }
}

const DECLARERS: &[Declarer] = &[
    declarer("class", SymbolKind::Class, None),
    declarer("interface", SymbolKind::Class, None),
    declarer("enum", SymbolKind::Class, None),
    declarer("trait", SymbolKind::Class, Some("PHP|Rust|Scala")),
    declarer("struct", SymbolKind::Class, Some("C|C++|Objective-C|C#|Rust|Swift")),
    declarer("union", SymbolKind::Class, Some("C|C++")),
    declarer("record", SymbolKind::Class, Some("Java|C#")),
    declarer("protocol", SymbolKind::Class, Some("Swift")),
    declarer("object", SymbolKind::Class, Some("Kotlin|Scala")),
    declarer("module", SymbolKind::Class, Some("Ruby")),
    declarer("defmodule", SymbolKind::Class, Some("Elixir")),
    declarer("type", SymbolKind::Class, Some("TypeScript|Go")),
    declarer("function", SymbolKind::Function, Some("PHP|JavaScript|TypeScript|Lua|Shell")),
    declarer("def", SymbolKind::Function, Some("Python|Ruby|Scala|Groovy|Elixir")),
    declarer("defp", SymbolKind::Function, Some("Elixir")),
    declarer("fn", SymbolKind::Function, Some("Rust")),
    declarer("func", SymbolKind::Function, Some("Go|Swift")),
    declarer("fun", SymbolKind::Function, Some("Kotlin")),
    declarer("const", SymbolKind::Constant, Some("PHP|Go|Rust|JavaScript|TypeScript")),
];
/// Languages whose methods are declared without a keyword: `public void save(...) {`, `async load() {`.
const METHOD_LANGUAGES: &str = "Java|C#|C|C++|Objective-C|Dart|JavaScript|TypeScript|Groovy";
/// Words before a parenthesis that are not a declaration's name, or start a statement that is not one.
const NOT_NAMES: &[&str] = &[
    "if", "for", "while", "switch", "try", "catch", "return", "new", "else", "sizeof", "typeof", "function", "await", "throw", "yield",
    "case", "do", "delete", "in", "of", "using", "lock", "foreach", "synchronized", "super", "this", "assert", "with", "when",
    "match", "elif", "until", "unless", "defined", "decltype", "alignof", "static_assert", "operator", "echo", "print",
];
/// The words JavaScript and TypeScript allow before a method's name.
const JS_MODIFIERS: &[&str] = &["async", "static", "get", "set", "public", "private", "protected", "readonly", "abstract", "override"];

/// The declarer `word` is in `language`.
fn declarer_of(word: &[u8], language: &str) -> Option<&'static Declarer> {
    DECLARERS.iter().find(|d| d.word.as_bytes() == word && d.languages.is_none_or(|l| language_in(language, l)))
}

fn declaration_context(code: &[u8], before: usize) -> bool {
    if before == 0 {
        return true;
    }
    let prev = code[before - 1];
    if b".:$<,".contains(&prev) {
        return false;
    }
    !(prev == b'>' && before >= 2 && code[before - 2] == b'-')
}

fn declaration_keyword_name(name: &[u8], language: &str, code: &[u8], after: usize) -> bool {
    if name == b"import" || name == b"extends" || name == b"implements" {
        return true;
    }
    declarer_of(name, language).is_some() && after < code.len() && ident_start(code[after])
}

/// A declaration's name in a line: where it starts, its length and its kind.
struct Found {
    at: usize,
    len: usize,
    kind: SymbolKind,
}

/// A declaration introduced by one of DECLARERS on a line, outside comments and strings.
fn keyword_declaration(code: &[u8], indent: i32, language: &str) -> Option<Found> {
    let n = code.len();
    let first_word = skip_spaces(code, 0);
    let mut i = 0;
    while i < n {
        if !ident_start(code[i]) || (i > 0 && ident_char(code[i - 1])) {
            i += 1;
            continue;
        }
        let j = ident_end(code, i);
        let mut before = i;
        while before > 0 && is_blank(code[before - 1]) {
            before -= 1;
        }
        // `Foo::class`, `$this->type`, `options.type` name a word; they declare nothing. Nor does C++'s template
        // parameter, `template <class K, class V>`: the class is declared after its `>`.
        let Some(d) = declarer_of(&code[i..j], language).filter(|_| declaration_context(code, before)) else {
            i = j;
            continue;
        };
        let mut k = skip_spaces(code, j);
        // PHP's `function &name` returns a reference; JavaScript's `function* name` is a generator.
        if d.word == "function" && k < n && (code[k] == b'&' || code[k] == b'*') {
            k = skip_spaces(code, k + 1);
        }
        // Go's receiver: func (r *Repo) Name(. A `func(` further into the line is a function literal, named nothing.
        if d.word == "func" && i == first_word && k < n && code[k] == b'(' {
            let mut depth = 0;
            while k < n {
                if code[k] == b'(' {
                    depth += 1;
                } else if code[k] == b')' {
                    depth -= 1;
                    if depth == 0 {
                        k += 1;
                        break;
                    }
                }
                k += 1;
            }
            k = skip_spaces(code, k);
        }
        if k >= n || !ident_start(code[k]) || code[k] == b'$' {
            i = j;
            continue;
        }
        let mut e = ident_end(code, k);
        // A function named through what holds it, Ruby's `def self.name` or Lua's `function M.name`: its last part.
        while d.kind == SymbolKind::Function && e + 1 < n && (code[e] == b'.' || code[e] == b':') && code[e + 1] != b':' && ident_start(code[e + 1]) {
            k = e + 1;
            e = ident_end(code, k);
        }
        // A class named through its namespace, Ruby's `class Admin::UsersController`: its last part too.
        while d.kind == SymbolKind::Class && e + 2 < n && code[e] == b':' && code[e + 1] == b':' && ident_start(code[e + 2]) {
            k = e + 2;
            e = ident_end(code, k);
        }
        // Elixir's `defmodule MyApp.Accounts.User`.
        while d.word == "defmodule" && e + 1 < n && code[e] == b'.' && ident_start(code[e + 1]) {
            k = e + 1;
            e = ident_end(code, k);
        }
        let after = skip_spaces(code, e);
        // A keyword in the name's place: Kotlin's `enum class Color` and `fun interface Runner` declare with the next
        // word, and Python's `from enum import`, or JavaScript's `class extends Base`, declare nothing here.
        if declaration_keyword_name(&code[k..e], language, code, after) {
            i = j;
            continue;
        }
        let mut ok = true;
        // `type` and `module` lead their line, after `export` or `declare` at most.
        if d.word == "type" || d.word == "module" {
            let mut w = first_word;
            while w < i {
                let we = ident_end(code, w);
                if &code[w..we] != b"export" && &code[w..we] != b"declare" {
                    ok = false;
                    break;
                }
                w = skip_spaces(code, we);
            }
        }
        // In C a struct, union or enum is declared where a body or nothing follows its name; elsewhere it is a type in use.
        if language_in(language, "C|C++|Objective-C") && matches!(d.word, "struct" | "union" | "enum") {
            ok = ok && (after >= n || code[after] == b'{' || code[after] == b':');
        }
        if d.kind == SymbolKind::Constant {
            ok = ok && after < n && (code[after] == b'=' || code[after] == b':');
            // JavaScript's const is a module's constant at the top level only; inside a function it is a local.
            if language_in(language, "JavaScript|TypeScript") {
                ok = ok && indent == 0;
            }
        }
        if !ok {
            i = j;
            continue;
        }
        let mut kind = d.kind;
        // A constant holding a function is one.
        if d.kind == SymbolKind::Constant {
            let rest = &code[after..];
            let rn = rest.len();
            for r in 0..rn.saturating_sub(1) {
                if (rest[r] == b'=' && rest[r + 1] == b'>') || (r + 8 <= rn && &rest[r..r + 8] == b"function") {
                    kind = SymbolKind::Function;
                    break;
                }
            }
        }
        return Some(Found { at: k, len: e - k, kind });
    }
    None
}

/// A method declared without a keyword: its name right before the first parenthesis, only modifiers and a type before
/// it, and a line that does not end as a statement does. The container is set for C++'s `Type::name(`. A line that
/// starts with `?`, `,`, `&&` or `<<` continues an expression, `? foo(a)` or `, m_bar(2)`, and declares nothing.
fn method_declaration(code: &[u8], language: &str) -> Option<(Found, Option<String>)> {
    let a = skip_spaces(code, 0);
    let mut b = code.len();
    while b > a && is_blank(code[b - 1]) {
        b -= 1;
    }
    if b <= a || code[b - 1] == b';' || code[a] == b'?' || code[a] == b',' {
        return None;
    }
    if b - a >= 2 && (&code[a..a + 2] == b"&&" || &code[a..a + 2] == b"<<") {
        return None;
    }
    let p = a + code[a..b].iter().position(|&c| c == b'(')?;
    let mut e = p;
    while e > a && is_blank(code[e - 1]) {
        e -= 1;
    }
    // A generic method's type parameters, C#'s `T Get<T>(` or TypeScript's `map<T>(`, sit between its name and `(`.
    if e > a && code[e - 1] == b'>' {
        let mut g = e;
        let mut depth = 0;
        while g > a {
            if code[g - 1] == b'>' {
                depth += 1;
            } else if code[g - 1] == b'<' {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
            g -= 1;
        }
        if g == a {
            return None;
        }
        e = g - 1;
        while e > a && is_blank(code[e - 1]) {
            e -= 1;
        }
    }
    let mut s = e;
    while s > a && ident_char(code[s - 1]) {
        s -= 1;
    }
    // An annotation, @Get(...), names no method.
    if s == e || !ident_start(code[s]) || in_list(NOT_NAMES, &code[s..e]) || (s > a && code[s - 1] == b'@') {
        return None;
    }
    // C++'s destructor ~Name.
    let prefix_end = if s > a && code[s - 1] == b'~' { s - 1 } else { s };
    let js = language_in(language, "JavaScript|TypeScript");
    let mut scope: Option<String> = None;
    let mut i = a;
    while i < prefix_end {
        let c = code[i];
        if ident_start(c) {
            let mut j = i;
            while j < prefix_end && ident_char(code[j]) {
                j += 1;
            }
            let first = i == a;
            if (first && in_list(NOT_NAMES, &code[i..j])) || (js && !in_list(JS_MODIFIERS, &code[i..j])) {
                return None;
            }
            // Type::name(
            if j + 2 == prefix_end && code[j] == b':' && code[j + 1] == b':' {
                scope = Some(String::from_utf8_lossy(&code[i..j]).into_owned());
            }
            i = j;
            continue;
        }
        if c == b':' && i + 1 < prefix_end && code[i + 1] == b':' {
            i += 2;
            continue;
        }
        if !b" \t*&<>[],?@0123456789".contains(&c) {
            return None;
        }
        i += 1;
    }
    // The parameters close on the line, and a body, a return type or `throws` follows; or they run on to the next line.
    // A body opens at the line's end, or closes there too: `int getX() { return x; }`.
    // A call passing a callback, `describe('x', () => {`, leaves its parenthesis open with a body after it. A call in a
    // list, Dart's `const SizedBox(height: 8),`, has a comma after it; and Groovy's are written without parentheses
    // around them, `implementation project(':core')`, so its methods need a body on the line.
    let mut close = p;
    let mut depth = 0;
    while close < b {
        if code[close] == b'(' {
            depth += 1;
        } else if code[close] == b')' {
            depth -= 1;
            if depth == 0 {
                break;
            }
        }
        close += 1;
    }
    let last = code[b - 1];
    let declared = if close < b {
        let mut after = skip_spaces(&code[..b], close + 1);
        if after < b && code[after] == b',' {
            return None;
        }
        // C++'s `const`, `override` and `noexcept`, and Java's `throws A, B`, sit between the parameters and the body.
        if prefix_end != a {
            while after < b && (ident_char(code[after]) || matches!(code[after], b',' | b'.' | b' ')) {
                after += 1;
            }
        }
        if after >= b {
            prefix_end != a && language != "Groovy"
        } else {
            (code[after] == b'{' && (after == b - 1 || last == b'}')) || code[after] == b':' || code[after..b].starts_with(b"throws")
        }
    } else {
        prefix_end != a && (last == b',' || last == b'(' || ident_char(last))
    };
    if !declared {
        return None;
    }
    Some((Found { at: prefix_end, len: e - prefix_end, kind: SymbolKind::Function }, scope))
}

/// C's anonymous `typedef struct {`, named by the `} Name;` that closes it: true when the line opens one.
fn anonymous_typedef(code: &[u8]) -> bool {
    let i = skip_spaces(code, 0);
    let e = ident_end(code, i);
    if &code[i..e] != b"typedef" {
        return false;
    }
    let i = skip_spaces(code, e);
    let e = ident_end(code, i);
    if !matches!(&code[i..e], b"struct" | b"union" | b"enum") {
        return false;
    }
    let e = skip_spaces(code, e);
    e >= code.len() || code[e] == b'{'
}

/// The declarations of one file, found line by line outside comments and strings; `file` is 0 in each
/// (`repo_symbols_of`).
pub fn repo_symbols_of(path: &str, content: &str) -> Vec<RepoSymbol> {
    let lang = code_language_of(path);
    let language = lang.name();
    let mut out = Vec::new();
    if content.is_empty() || language_in(language, "Text|Config|YAML|JSON|SQL|HTML|XML|Vue|Svelte|Blade|CSS|SCSS|Sass|Less|Makefile|Dockerfile") {
        return out;
    }
    let text = content.as_bytes();
    let mut lexer = CodeLexer::new(Some(lang));
    // The class the lines below are in: the last one declared, while lines are indented past it.
    let mut scope: Option<(String, i32)> = None;
    let methods = language_in(language, METHOD_LANGUAGES);
    let c_like = language_in(language, "C|C++|Objective-C");
    // An anonymous typedef being read: the line it opens on, and how deep its braces are (-1: none).
    let (mut typedef_line, mut typedef_depth) = (0i32, -1i32);
    for (i, l) in repo_lines(content).into_iter().enumerate() {
        let line = &text[l.start..l.start + l.len];
        // The line with its comments and strings blanked, so nothing in them reads as a declaration.
        let mut code = line.to_vec();
        for t in lexer.line(line) {
            if t.kind == CodeKind::Comment || t.kind == CodeKind::String {
                code[t.start..t.start + t.len].fill(b' ');
            }
        }
        let code = code.as_slice();
        let n = code.len();
        let indent: i32 = code.iter().take_while(|&&c| is_blank(c)).map(|&c| if c == b'\t' { 4 } else { 1 }).sum();
        let mut owner = None;
        let mut found = keyword_declaration(code, indent, language);
        if found.is_none()
            && methods
            && let Some((f, container)) = method_declaration(code, language)
        {
            found = Some(f);
            owner = container;
        }
        let mut line_no = i as i32 + 1;
        if c_like && typedef_depth < 0 && anonymous_typedef(code) {
            typedef_line = line_no;
            typedef_depth = 0;
        }
        let mut k = 0;
        while typedef_depth >= 0 && k < n {
            if code[k] == b'{' {
                typedef_depth += 1;
            } else if code[k] == b'}' {
                typedef_depth -= 1;
                if typedef_depth <= 0 {
                    // The body closes: the first name after it, `} Name;` or `} Name, *NamePtr;`.
                    typedef_depth = -1;
                    let mut s = k + 1;
                    while s < n && matches!(code[s], b' ' | b'\t' | b'*') {
                        s += 1;
                    }
                    let e = ident_end(code, s);
                    if found.is_none() && e > s && ident_start(code[s]) {
                        found = Some(Found { at: s, len: e - s, kind: SymbolKind::Class });
                        line_no = typedef_line;
                    }
                }
            }
            k += 1;
        }
        let Some(f) = found else { continue };
        // Leaving the class: a declaration as far left as it.
        if scope.as_ref().is_some_and(|(_, at)| indent <= *at) {
            scope = None;
        }
        let name = String::from_utf8_lossy(&code[f.at..f.at + f.len]).into_owned();
        let container = owner.or_else(|| scope.as_ref().map(|(s, _)| s.clone()));
        if f.kind == SymbolKind::Class {
            scope = Some((name.clone(), indent));
        }
        out.push(RepoSymbol { name, container, kind: f.kind, file: 0, line: line_no });
    }
    out
}

// MARK: - The index

/// One file of an index.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RepoIndexFile {
    pub path: String,
    pub size: i64,
    pub content: String,
}

impl RepoIndexFile {
    /// The content's length in bytes.
    pub fn len(&self) -> usize {
        self.content.len()
    }
    pub fn is_empty(&self) -> bool {
        self.content.is_empty()
    }
}

/// A repository's indexable files as text on this PC, for Go to Class, Go to Symbol and Find in Files.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RepoIndex {
    /// The branch it follows; `None` for the default one.
    pub git_ref: Option<String>,
    /// The commit every file is at; `None` while it is being built.
    pub sha: Option<String>,
    /// The commit a build not yet finished reads its files at.
    pub partial: Option<String>,
    /// Files keep their place as others are added, so the symbols' `file` stays right while an index is filled;
    /// removing one moves those after it, and [`RepoIndex::symbols`] is then due.
    pub files: Vec<RepoIndexFile>,
    /// The files' contents, together.
    pub bytes: usize,
    /// Indices into `files` by path.
    pub order: Vec<usize>,
    /// From [`RepoIndex::symbols`].
    pub symbols: Vec<RepoSymbol>,
}

/// "BRIAREUS-INDEX 1", then a `ref`, `sha` and `partial` line each (empty for none) and `files <n>`; then per file a
/// line `<size> <length> <path>` and its bytes, each followed by a line break.
const MAGIC: &[u8] = b"BRIAREUS-INDEX 1\n";

impl RepoIndex {
    /// An empty index (`repo_index_init`).
    pub fn new() -> RepoIndex {
        RepoIndex::default()
    }

    /// How many files it holds.
    pub fn count(&self) -> usize {
        self.files.len()
    }

    /// Where `path` is or would go in the order by path.
    fn slot(&self, path: &str) -> Result<usize, usize> {
        self.order.binary_search_by(|&f| self.files[f].path.as_str().cmp(path))
    }

    /// The file with this path (`repo_index_find`).
    pub fn find(&self, path: &str) -> Option<usize> {
        self.slot(path).ok().map(|at| self.order[at])
    }

    /// Adds a file, or replaces the one at its path; the content is copied (`repo_index_put`).
    pub fn put(&mut self, path: &str, size: i64, content: Option<&str>) {
        let content = content.unwrap_or("").to_string();
        let file = match self.slot(path) {
            Ok(at) => {
                let file = self.order[at];
                self.bytes -= self.files[file].content.len();
                file
            }
            Err(at) => {
                let file = self.files.len();
                self.order.insert(at, file);
                self.files.push(RepoIndexFile { path: path.to_string(), size: 0, content: String::new() });
                file
            }
        };
        self.bytes += content.len();
        self.files[file].size = size;
        self.files[file].content = content;
    }

    /// Removes the file with this path; false when there is none (`repo_index_remove`).
    pub fn remove(&mut self, path: &str) -> bool {
        let Ok(at) = self.slot(path) else { return false };
        let file = self.order.remove(at);
        self.bytes -= self.files[file].content.len();
        self.files.remove(file);
        for o in &mut self.order {
            if *o > file {
                *o -= 1;
            }
        }
        true
    }

    /// Every file's declarations, worked out again (`repo_index_symbols`).
    pub fn symbols(&mut self) {
        let mut symbols = Vec::new();
        for &i in &self.order {
            let f = &self.files[i];
            symbols.extend(repo_symbols_of(&f.path, &f.content).into_iter().map(|mut s| {
                s.file = i;
                s
            }));
        }
        self.symbols = symbols;
    }

    /// The index as bytes for the disk (`repo_index_serialize`).
    pub fn serialize(&self) -> Vec<u8> {
        let mut s = Vec::with_capacity(self.bytes + 64 * self.files.len() + 128);
        s.extend_from_slice(MAGIC);
        let opt = |v: &Option<String>| v.clone().unwrap_or_default();
        s.extend_from_slice(
            format!("ref {}\nsha {}\npartial {}\nfiles {}\n", opt(&self.git_ref), opt(&self.sha), opt(&self.partial), self.files.len()).as_bytes(),
        );
        for &i in &self.order {
            let f = &self.files[i];
            s.extend_from_slice(format!("{} {} {}\n", f.size, f.content.len(), f.path).as_bytes());
            s.extend_from_slice(f.content.as_bytes());
            s.push(b'\n');
        }
        s
    }

    /// The index back from bytes; `None` on anything it did not write (`repo_index_parse`).
    pub fn parse(data: &[u8]) -> Option<RepoIndex> {
        if !data.starts_with(MAGIC) {
            return None;
        }
        let mut at = MAGIC.len();
        let mut out = RepoIndex::new();
        out.git_ref = header(data, &mut at, "ref")?;
        out.sha = header(data, &mut at, "sha")?;
        out.partial = header(data, &mut at, "partial")?;
        let files = header(data, &mut at, "files")??;
        if files.is_empty() || !files.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
        let count: u64 = files.parse().ok()?;
        for _ in 0..count {
            let line = next_line(data, &mut at)?;
            let (size, n, path) = file_line(line)?;
            if n > data.len() - at || at + n >= data.len() || data[at + n] != b'\n' {
                return None;
            }
            let content = std::str::from_utf8(&data[at..at + n]).ok()?;
            let path = std::str::from_utf8(path).ok()?;
            out.put(path, size, Some(content));
            at += n + 1;
        }
        Some(out)
    }
}

/// The line at `*at` without its break, moving past it; `None` at the end.
fn next_line<'a>(data: &'a [u8], at: &mut usize) -> Option<&'a [u8]> {
    let rest = data.get(*at..).filter(|r| !r.is_empty())?;
    let nl = rest.iter().position(|&c| c == b'\n')?;
    *at += nl + 1;
    Some(&rest[..nl])
}

/// "<name> <value>": the value, `None` inside when empty; `None` outside for another name.
fn header(data: &[u8], at: &mut usize, name: &str) -> Option<Option<String>> {
    let line = next_line(data, at)?;
    let value = line.strip_prefix(name.as_bytes())?.strip_prefix(b" ")?;
    let value = std::str::from_utf8(value).ok()?;
    Some((!value.is_empty()).then(|| value.to_string()))
}

/// `<size> <length> <path>` as the C's `sscanf("%lld %llu %n")` read it: blanks between the fields, and a path that
/// is not empty.
fn file_line(line: &[u8]) -> Option<(i64, usize, &[u8])> {
    let ws = |s: &[u8], mut i: usize| {
        while i < s.len() && crate::strutil::is_space(s[i]) {
            i += 1;
        }
        i
    };
    let digits = |s: &[u8], i: usize| s[i..].iter().take_while(|c| c.is_ascii_digit()).count();
    let mut i = ws(line, 0);
    let negative = line.get(i) == Some(&b'-');
    if matches!(line.get(i), Some(b'-' | b'+')) {
        i += 1;
    }
    let d = digits(line, i);
    if d == 0 {
        return None;
    }
    let magnitude: i64 = std::str::from_utf8(&line[i..i + d]).ok()?.parse().ok()?;
    let size = if negative { -magnitude } else { magnitude };
    i = ws(line, i + d);
    if line.get(i) == Some(&b'+') {
        i += 1;
    }
    let d = digits(line, i);
    if d == 0 {
        return None;
    }
    let n: usize = std::str::from_utf8(&line[i..i + d]).ok()?.parse().ok()?;
    i = ws(line, i + d);
    (i < line.len()).then(|| (size, n, &line[i..]))
}

// MARK: - Keeping up with the tree

/// Brings the index in line with a tree before it is read at the tree's commit: drops the files the tree no longer has
/// or that are not indexable, and those `changed` names (they are read again), then lists the indexable files of the
/// tree the index lacks, up to REPO_INDEX_MAX_FILES and REPO_INDEX_MAX_BYTES (as the tree gives sizes) in all. Returns
/// the paths to fetch (`repo_index_reconcile`).
pub fn repo_index_reconcile(index: &mut RepoIndex, tree: &RepoTree, changed: &[String]) -> Vec<String> {
    for path in changed {
        index.remove(path);
    }
    for i in (0..index.files.len()).rev() {
        let keep = tree.find(&index.files[i].path).is_some_and(|at| {
            let e = &tree.entries[at];
            !e.folder && repo_indexable(&e.path, e.size)
        });
        if !keep {
            let path = index.files[i].path.clone();
            index.remove(&path);
        }
    }
    let mut bytes = index.bytes;
    let mut out = Vec::new();
    for e in &tree.entries {
        if index.files.len() + out.len() >= REPO_INDEX_MAX_FILES {
            break;
        }
        if e.folder || !repo_indexable(&e.path, e.size) || index.find(&e.path).is_some() {
            continue;
        }
        // A size the tree does not give counts for nothing here; the file is held to the limit once read.
        if e.size > 0 {
            if bytes > REPO_INDEX_MAX_BYTES || e.size as u64 > (REPO_INDEX_MAX_BYTES - bytes) as u64 {
                continue;
            }
            bytes += e.size as usize;
        }
        out.push(e.path.clone());
    }
    out
}

/// What `GET /commits/{sha}` says for walking back to the index's commit.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CommitChanges {
    /// The paths it changed, old names of renamed files too.
    pub paths: Vec<String>,
    /// Its first parent; `None` for none.
    pub parent: Option<String>,
    /// GitHub cut the list short.
    pub truncated: bool,
}

/// Reads a commit for walking back; `None` without a `commit` object and a `files` array (`repo_commit_changes`).
pub fn repo_commit_changes(value: &Json) -> Option<CommitChanges> {
    let files = value.get("files");
    let commit = value.get("commit");
    if !commit.is_object() || !files.is_array() {
        return None;
    }
    let mut paths = Vec::new();
    for f in files.items() {
        if let Some(name) = f.get("filename").str_nonempty() {
            paths.push(name.to_string());
        }
        if let Some(before) = f.get("previousFilename").str_nonempty() {
            paths.push(before.to_string());
        }
    }
    Some(CommitChanges { paths, parent: commit.get("parents").at(0).dup_str(), truncated: value.get("truncated").bool_is(true) })
}

// MARK: - Searching

/// The declarations a query finds, best first, as indices into `index.symbols`: classes alone when `classes` is set.
/// Matched against the name as Go to File matches a file's name (`repo_index_find_symbols`).
pub fn repo_index_find_symbols(index: &RepoIndex, query: &str, classes: bool, limit: usize) -> Vec<usize> {
    let q = query_key(query);
    if q.is_empty() || limit == 0 {
        return Vec::new();
    }
    let mut found: Vec<(i32, usize)> = Vec::new();
    for (i, s) in index.symbols.iter().enumerate() {
        if classes && s.kind != SymbolKind::Class {
            continue;
        }
        let Some(mut score) = repo_match_score(&q, &s.name) else { continue };
        // The name itself, case ignored, before names that only hold the letters.
        if s.name.eq_ignore_ascii_case(&q) {
            score += 500;
        }
        found.push((score, i));
    }
    let rank = |&(score, i): &(i32, usize)| {
        let s = &index.symbols[i];
        (score, s.name.len(), s.name.as_str(), index.files[s.file].path.as_str())
    };
    found.sort_by(|a, b| {
        let (sa, la, na, pa) = rank(a);
        let (sb, lb, nb, pb) = rank(b);
        sb.cmp(&sa).then(la.cmp(&lb)).then_with(|| na.cmp(nb)).then_with(|| pa.cmp(pb))
    });
    found.truncate(limit);
    found.into_iter().map(|(_, i)| i).collect()
}

/// A line holding the text searched for; `start` is where the line begins in the file's content.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RepoTextHit {
    pub file: usize,
    pub line: i32,
    pub column: usize,
    pub start: usize,
}

/// The lines holding `query`, case ignored, file by file in path order, at most `limit`; the count is of them all
/// (`repo_index_find_text`).
pub fn repo_index_find_text(index: &RepoIndex, query: &str, limit: usize) -> (Vec<RepoTextHit>, usize) {
    let mut out = Vec::new();
    let mut total = 0usize;
    let q = query.to_ascii_lowercase().into_bytes();
    let qn = q.len();
    if qn == 0 {
        return (out, total);
    }
    for &f in &index.order {
        let s = index.files[f].content.as_bytes();
        let n = s.len();
        let (mut line, mut line_start) = (1i32, 0usize);
        let mut i = 0usize;
        while i + qn <= n {
            if s[i] == b'\n' {
                line += 1;
                line_start = i + 1;
                i += 1;
                continue;
            }
            if s[i..i + qn].iter().zip(&q).any(|(c, q)| c.to_ascii_lowercase() != *q) {
                i += 1;
                continue;
            }
            total += 1;
            if out.len() < limit {
                out.push(RepoTextHit { file: f, line, column: i - line_start, start: line_start });
            }
            // One hit per line: the rest of it is skipped.
            match s[i..].iter().position(|&c| c == b'\n') {
                Some(nl) => i += nl,
                None => break,
            }
        }
    }
    (out, total)
}
