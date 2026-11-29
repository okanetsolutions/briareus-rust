//! Port of core/highlight.c (declared in repo.h): the colours of a source file in the Files tab. A small lexer per family
//! of languages, picked by the file's name, marks comments, strings, numbers, keywords and type names. It reads a file
//! line after line, carrying a block comment or a multi-line string from one line into the next; what it does not know
//! stays plain. The Mac app's CodeHighlight.
//!
//! Lines are bytes and runs are byte offsets into them. Every delimiter is ASCII and bytes from 0x80 up read as letters,
//! so on UTF-8 text a run always starts and ends on a character boundary.

/// What a run of a line is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CodeKind {
    Plain,
    Keyword,
    String,
    Comment,
    Number,
    Type,
    Variable,
}

/// A run of one line, as byte offsets into the line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CodeToken {
    pub start: usize,
    pub len: usize,
    pub kind: CodeKind,
}

/// How a language is read.
#[derive(Debug)]
pub struct CodeLanguage {
    name: &'static str,
    line_comments: &'static [&'static str],
    /// The block comment's opening and closing marks, when the language has one.
    block: Option<(&'static str, &'static str)>,
    /// The quotes that open a string ending on the same line.
    quotes: &'static str,
    /// Delimiters of strings that may run across lines: """ in Python, ` in JavaScript.
    multiline: &'static [&'static str],
    keywords: [&'static [&'static str]; 2],
    /// Keywords in any case (SQL).
    keywords_ci: bool,
    /// `$name` reads as a variable (PHP, shell).
    dollar: bool,
    /// Capitalised words read as type names.
    types: bool,
}

impl CodeLanguage {
    /// "PHP", "Text", ...
    pub fn name(&self) -> &'static str {
        self.name
    }
    fn is_plain(&self) -> bool {
        std::ptr::eq(self, &PLAIN)
    }
}

// MARK: - Keywords

const SWIFT: &[&str] = &["actor", "any", "as", "associatedtype", "async", "await", "break", "case", "catch", "class", "continue", "default", "defer", "deinit", "do", "else", "enum", "extension", "fallthrough", "false", "fileprivate", "final", "for", "func", "guard", "if", "import", "in", "init", "inout", "internal", "is", "lazy", "let", "mutating", "nil", "nonisolated", "open", "operator", "override", "private", "protocol", "public", "repeat", "rethrows", "return", "self", "Self", "some", "static", "struct", "subscript", "super", "switch", "throw", "throws", "true", "try", "typealias", "var", "weak", "where", "while", "willSet", "didSet", "get", "set"];
const PHP: &[&str] = &["abstract", "and", "array", "as", "break", "callable", "case", "catch", "class", "clone", "const", "continue", "declare", "default", "do", "echo", "else", "elseif", "empty", "enum", "extends", "false", "final", "finally", "fn", "for", "foreach", "function", "global", "if", "implements", "include", "include_once", "instanceof", "insteadof", "interface", "isset", "list", "match", "namespace", "new", "null", "or", "print", "private", "protected", "public", "readonly", "require", "require_once", "return", "self", "static", "parent", "switch", "throw", "trait", "true", "try", "unset", "use", "var", "while", "xor", "yield", "int", "string", "bool", "float", "void", "mixed", "never", "object", "iterable"];
const JAVASCRIPT: &[&str] = &["async", "await", "break", "case", "catch", "class", "const", "continue", "debugger", "default", "delete", "do", "else", "export", "extends", "false", "finally", "for", "from", "function", "get", "if", "import", "in", "instanceof", "let", "new", "null", "of", "return", "set", "static", "super", "switch", "this", "throw", "true", "try", "typeof", "undefined", "var", "void", "while", "with", "yield"];
const TYPESCRIPT: &[&str] = &["abstract", "any", "as", "boolean", "declare", "enum", "implements", "interface", "keyof", "namespace", "never", "number", "private", "protected", "public", "readonly", "satisfies", "string", "type", "unknown"];
const JAVA: &[&str] = &["abstract", "assert", "boolean", "break", "byte", "case", "catch", "char", "class", "const", "continue", "default", "do", "double", "else", "enum", "extends", "false", "final", "finally", "float", "for", "if", "implements", "import", "instanceof", "int", "interface", "long", "new", "null", "package", "private", "protected", "public", "record", "return", "short", "static", "super", "switch", "synchronized", "this", "throw", "throws", "true", "try", "var", "void", "volatile", "while"];
const KOTLIN: &[&str] = &["as", "break", "class", "companion", "continue", "data", "do", "else", "enum", "false", "for", "fun", "if", "import", "in", "interface", "internal", "is", "lateinit", "null", "object", "open", "override", "package", "private", "protected", "public", "return", "sealed", "super", "suspend", "this", "throw", "true", "try", "typealias", "val", "var", "when", "while", "def", "new"];
const GO: &[&str] = &["break", "case", "chan", "const", "continue", "default", "defer", "else", "fallthrough", "false", "for", "func", "go", "goto", "if", "import", "interface", "iota", "map", "nil", "package", "range", "return", "select", "struct", "switch", "true", "type", "var"];
const RUST: &[&str] = &["as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum", "extern", "false", "fn", "for", "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut", "pub", "ref", "return", "self", "Self", "static", "struct", "super", "trait", "true", "type", "unsafe", "use", "where", "while"];
const C_WORDS: &[&str] = &["auto", "break", "case", "char", "const", "continue", "default", "do", "double", "else", "enum", "extern", "float", "for", "goto", "if", "inline", "int", "long", "register", "return", "short", "signed", "sizeof", "static", "struct", "switch", "typedef", "union", "unsigned", "void", "volatile", "while", "NULL", "true", "false", "bool", "#include", "#define", "#ifdef", "#ifndef", "#endif", "#if", "#else", "#pragma"];
const CPP: &[&str] = &["class", "namespace", "template", "typename", "public", "private", "protected", "virtual", "override", "new", "delete", "this", "nullptr", "using", "try", "catch", "throw", "constexpr", "auto", "noexcept"];
const OBJC: &[&str] = &["@interface", "@implementation", "@end", "@property", "@protocol", "@class", "self", "nil", "YES", "NO", "id"];
const CSHARP: &[&str] = &["abstract", "as", "async", "await", "base", "bool", "break", "case", "catch", "class", "const", "continue", "default", "do", "else", "enum", "false", "finally", "for", "foreach", "if", "in", "int", "interface", "internal", "is", "namespace", "new", "null", "out", "override", "private", "protected", "public", "readonly", "record", "ref", "return", "sealed", "static", "string", "struct", "switch", "this", "throw", "true", "try", "using", "var", "virtual", "void", "while"];
const DART: &[&str] = &["abstract", "as", "async", "await", "break", "case", "catch", "class", "const", "continue", "default", "do", "else", "enum", "extends", "false", "final", "finally", "for", "if", "implements", "import", "in", "is", "late", "new", "null", "required", "return", "super", "switch", "this", "throw", "true", "try", "var", "void", "while", "with"];
const PYTHON: &[&str] = &["and", "as", "assert", "async", "await", "break", "class", "continue", "def", "del", "elif", "else", "except", "False", "finally", "for", "from", "global", "if", "import", "in", "is", "lambda", "None", "nonlocal", "not", "or", "pass", "raise", "return", "self", "True", "try", "while", "with", "yield"];
const RUBY: &[&str] = &["alias", "and", "begin", "break", "case", "class", "def", "defined?", "do", "else", "elsif", "end", "ensure", "false", "for", "if", "in", "module", "next", "nil", "not", "or", "redo", "rescue", "retry", "return", "self", "super", "then", "true", "undef", "unless", "until", "when", "while", "yield", "require", "attr_accessor", "attr_reader"];
const SHELL: &[&str] = &["if", "then", "else", "elif", "fi", "case", "esac", "for", "while", "until", "do", "done", "in", "function", "return", "export", "local", "readonly", "set", "unset", "echo", "exit", "source", "true", "false"];
const DOCKER: &[&str] = &["from", "run", "cmd", "copy", "add", "env", "arg", "workdir", "expose", "entrypoint", "user", "volume", "label", "as"];
const SQL: &[&str] = &["select", "from", "where", "and", "or", "not", "insert", "into", "values", "update", "set", "delete", "create", "table", "alter", "drop", "index", "primary", "key", "foreign", "references", "join", "left", "right", "inner", "outer", "on", "as", "group", "by", "order", "having", "limit", "offset", "null", "is", "in", "like", "distinct", "union", "all", "case", "when", "then", "else", "end", "default", "unique", "constraint", "exists", "if", "begin", "commit", "rollback", "int", "varchar", "text", "boolean", "timestamp", "true", "false"];
const CSS: &[&str] = &["!important", "@media", "@import", "@keyframes", "@font-face", "@supports", "@apply", "@tailwind", "@layer", "@use", "@mixin", "@include"];
const LUA: &[&str] = &["and", "break", "do", "else", "elseif", "end", "false", "for", "function", "if", "in", "local", "nil", "not", "or", "repeat", "return", "then", "true", "until", "while"];
const ELIXIR: &[&str] = &["def", "defp", "defmodule", "do", "end", "fn", "if", "else", "case", "cond", "with", "true", "false", "nil", "when", "import", "alias", "use", "require"];
const YAML: &[&str] = &["true", "false", "null", "yes", "no", "on", "off"];
const CONFIG: &[&str] = &["true", "false"];
const JSON_WORDS: &[&str] = &["true", "false", "null"];
const NONE: &[&str] = &[];

// MARK: - Languages

const QUOTES: &str = "\"'";

/// A language of C's family: `//` and `/* */` comments, capitalised words as types.
const fn c_like(
    name: &'static str,
    k1: &'static [&'static str],
    k2: &'static [&'static str],
    quotes: &'static str,
    line_comments: &'static [&'static str],
    dollar: bool,
    multiline: &'static [&'static str],
) -> CodeLanguage {
    CodeLanguage { name, line_comments, block: Some(("/*", "*/")), quotes, multiline, keywords: [k1, k2], keywords_ci: false, dollar, types: true }
}

#[allow(clippy::too_many_arguments)]
const fn other(
    name: &'static str,
    line_comments: &'static [&'static str],
    block: Option<(&'static str, &'static str)>,
    quotes: &'static str,
    multiline: &'static [&'static str],
    keywords: [&'static [&'static str]; 2],
    keywords_ci: bool,
    dollar: bool,
    types: bool,
) -> CodeLanguage {
    CodeLanguage { name, line_comments, block, quotes, multiline, keywords, keywords_ci, dollar, types }
}

/// Plain text: no colours at all.
static PLAIN: CodeLanguage = other("Text", &[], None, "", &[], [NONE, NONE], false, false, false);

const SLASHES: &[&str] = &["//"];
const HASH: &[&str] = &["#"];
const MARKUP: Option<(&str, &str)> = Some(("<!--", "-->"));
const C_BLOCK: Option<(&str, &str)> = Some(("/*", "*/"));

static LANGUAGES: [CodeLanguage; 35] = [
    c_like("Swift", SWIFT, NONE, "\"", SLASHES, false, &["\"\"\""]),
    c_like("PHP", PHP, NONE, QUOTES, &["//", "#"], true, &[]),
    c_like("JavaScript", JAVASCRIPT, NONE, QUOTES, SLASHES, false, &["`"]),
    c_like("TypeScript", JAVASCRIPT, TYPESCRIPT, QUOTES, SLASHES, false, &["`"]),
    c_like("Java", JAVA, NONE, QUOTES, SLASHES, false, &["\"\"\""]),
    c_like("Kotlin", KOTLIN, NONE, QUOTES, SLASHES, false, &["\"\"\""]),
    c_like("Go", GO, NONE, QUOTES, SLASHES, false, &["`"]),
    c_like("Rust", RUST, NONE, "\"", SLASHES, false, &[]),
    c_like("C", C_WORDS, NONE, QUOTES, SLASHES, false, &[]),
    c_like("C++", C_WORDS, CPP, QUOTES, SLASHES, false, &[]),
    c_like("Objective-C", C_WORDS, OBJC, QUOTES, SLASHES, false, &[]),
    c_like("C#", CSHARP, NONE, QUOTES, SLASHES, false, &[]),
    c_like("Dart", DART, NONE, QUOTES, SLASHES, false, &["'''", "\"\"\""]),
    c_like("Scala", KOTLIN, NONE, QUOTES, SLASHES, false, &["\"\"\""]),
    c_like("Groovy", KOTLIN, JAVA, QUOTES, SLASHES, false, &["\"\"\"", "'''"]),
    other("Python", HASH, None, QUOTES, &["\"\"\"", "'''"], [PYTHON, NONE], false, false, true),
    other("Ruby", HASH, None, QUOTES, &[], [RUBY, NONE], false, false, true),
    other("Shell", HASH, None, QUOTES, &[], [SHELL, NONE], false, true, false),
    other("Dockerfile", HASH, None, QUOTES, &[], [SHELL, DOCKER], true, true, false),
    other("Makefile", HASH, None, QUOTES, &[], [SHELL, NONE], false, true, false),
    other("YAML", HASH, None, QUOTES, &[], [YAML, NONE], false, false, false),
    other("Config", &["#", ";"], None, QUOTES, &[], [CONFIG, NONE], false, false, false),
    other("JSON", SLASHES, C_BLOCK, "\"", &[], [JSON_WORDS, NONE], false, false, false),
    other("SQL", &["--", "#"], C_BLOCK, "'\"`", &[], [SQL, NONE], true, false, false),
    other("HTML", &[], MARKUP, QUOTES, &[], [NONE, NONE], false, false, false),
    other("XML", &[], MARKUP, QUOTES, &[], [NONE, NONE], false, false, false),
    other("Vue", &[], MARKUP, QUOTES, &[], [NONE, NONE], false, false, false),
    other("Svelte", &[], MARKUP, QUOTES, &[], [NONE, NONE], false, false, false),
    other("Blade", &[], MARKUP, QUOTES, &[], [NONE, NONE], false, false, false),
    other("CSS", &[], C_BLOCK, QUOTES, &[], [CSS, NONE], false, false, false),
    other("SCSS", SLASHES, C_BLOCK, QUOTES, &[], [CSS, NONE], false, false, false),
    other("Sass", SLASHES, C_BLOCK, QUOTES, &[], [CSS, NONE], false, false, false),
    other("Less", SLASHES, C_BLOCK, QUOTES, &[], [CSS, NONE], false, false, false),
    other("Lua", &["--"], Some(("--[[", "]]")), QUOTES, &[], [LUA, NONE], false, false, true),
    other("Elixir", HASH, None, QUOTES, &["\"\"\""], [ELIXIR, NONE], false, false, true),
];

fn language_named(name: &str) -> &'static CodeLanguage {
    LANGUAGES.iter().find(|l| l.name == name).unwrap_or(&PLAIN)
}

/// The plain-text language: no colours.
pub fn code_language_plain() -> &'static CodeLanguage {
    &PLAIN
}

const NAMES: &[(&str, &str)] = &[
    ("dockerfile", "Dockerfile"), ("containerfile", "Dockerfile"), ("makefile", "Makefile"), ("gnumakefile", "Makefile"),
    (".env", "Config"), (".gitignore", "Config"), (".dockerignore", "Config"), (".editorconfig", "Config"), (".npmrc", "Config"),
];
const EXTENSIONS: &[(&str, &str)] = &[
    ("swift", "Swift"), ("php", "PHP"), ("phtml", "PHP"),
    ("js", "JavaScript"), ("mjs", "JavaScript"), ("cjs", "JavaScript"), ("jsx", "JavaScript"),
    ("ts", "TypeScript"), ("mts", "TypeScript"), ("cts", "TypeScript"), ("tsx", "TypeScript"),
    ("java", "Java"), ("kt", "Kotlin"), ("kts", "Kotlin"), ("go", "Go"), ("rs", "Rust"),
    ("c", "C"), ("h", "C"), ("cc", "C++"), ("cpp", "C++"), ("cxx", "C++"), ("hpp", "C++"), ("hh", "C++"), ("hxx", "C++"),
    ("m", "Objective-C"), ("mm", "Objective-C"), ("cs", "C#"), ("dart", "Dart"), ("scala", "Scala"),
    ("gradle", "Groovy"), ("groovy", "Groovy"), ("py", "Python"), ("pyi", "Python"),
    ("rb", "Ruby"), ("rake", "Ruby"), ("gemspec", "Ruby"),
    ("sh", "Shell"), ("bash", "Shell"), ("zsh", "Shell"), ("fish", "Shell"), ("command", "Shell"),
    ("yml", "YAML"), ("yaml", "YAML"),
    ("toml", "Config"), ("ini", "Config"), ("cfg", "Config"), ("conf", "Config"), ("properties", "Config"),
    ("json", "JSON"), ("jsonc", "JSON"), ("json5", "JSON"), ("lock", "JSON"), ("sql", "SQL"),
    ("html", "HTML"), ("htm", "HTML"), ("xml", "XML"), ("svg", "XML"), ("plist", "XML"), ("xib", "XML"), ("storyboard", "XML"),
    ("vue", "Vue"), ("svelte", "Svelte"), ("css", "CSS"), ("scss", "SCSS"), ("sass", "Sass"), ("less", "Less"),
    ("lua", "Lua"), ("ex", "Elixir"), ("exs", "Elixir"),
];

/// The language a file is read in, from its name; plain text when none fits.
pub fn code_language_of(path: &str) -> &'static CodeLanguage {
    let base = path.rsplit_once('/').map_or(path, |(_, name)| name);
    let name = base.to_ascii_lowercase();
    let mut language = NAMES.iter().find(|(n, _)| *n == name).map(|(_, l)| *l);
    if language.is_none() && name.ends_with(".blade.php") {
        language = Some("Blade");
    }
    if language.is_none()
        && let Some((_, ext)) = name.rsplit_once('.')
    {
        language = EXTENSIONS.iter().find(|(e, _)| *e == ext).map(|(_, l)| *l);
    }
    language.map_or(&PLAIN, language_named)
}

/// "PHP", "Text", ...
pub fn code_language_name(language: &CodeLanguage) -> &'static str {
    language.name
}

// MARK: - Lexer

fn is_letter(c: u8) -> bool {
    c.is_ascii_alphabetic() || c >= 0x80
}
fn is_variable_start(c: u8) -> bool {
    is_letter(c) || c == b'_' || c == b'{'
}
fn is_word_char(c: u8) -> bool {
    is_letter(c) || c.is_ascii_digit() || c == b'_'
}
fn is_word_start(c: u8) -> bool {
    is_letter(c) || c == b'_' || c == b'@' || c == b'#'
}

fn matches(token: &str, s: &[u8], i: usize) -> bool {
    !token.is_empty() && s.get(i..).is_some_and(|rest| rest.starts_with(token.as_bytes()))
}

/// Where `token` ends (the index after it) from `from` on, a backslash escaping the character after it when `escapes`;
/// `None` when it is not there.
fn find(token: &str, s: &[u8], from: usize, escapes: bool) -> Option<usize> {
    let mut i = from;
    while i < s.len() {
        if escapes && s[i] == b'\\' {
            i += 2;
            continue;
        }
        if matches(token, s, i) {
            return Some(i + token.len());
        }
        i += 1;
    }
    None
}

/// Whether a backslash escapes the character after it in a string `delim` opens: not in Go's raw `...` strings, nor
/// in Kotlin's and Scala's raw """...""" ones.
fn escapes_in(l: &CodeLanguage, delim: &str) -> bool {
    match delim {
        "`" => l.name != "Go",
        "\"\"\"" => l.name != "Kotlin" && l.name != "Scala",
        _ => true,
    }
}

fn is_keyword(l: &CodeLanguage, word: &[u8]) -> bool {
    l.keywords.iter().flat_map(|list| list.iter()).any(|w| {
        let w = w.as_bytes();
        if l.keywords_ci { w.eq_ignore_ascii_case(word) } else { w == word }
    })
}

/// Adds [start, end) as `kind`, joined to the run before when it is the same kind.
fn emit(t: &mut Vec<CodeToken>, start: usize, end: usize, kind: CodeKind) {
    if end <= start {
        return;
    }
    if let Some(last) = t.last_mut()
        && last.kind == kind
        && last.start + last.len == start
    {
        last.len += end - start;
        return;
    }
    t.push(CodeToken { start, len: end - start, kind });
}

/// Reads a file line after line, carrying a block comment or a multi-line string from one line into the next.
#[derive(Clone, Copy, Debug)]
pub struct CodeLexer {
    pub language: &'static CodeLanguage,
    pub open_comment: bool,
    /// The delimiter of a multi-line string still open.
    pub open_string: Option<&'static str>,
}

impl CodeLexer {
    /// A lexer at the start of a file; `None` reads plain text.
    pub fn new(language: Option<&'static CodeLanguage>) -> CodeLexer {
        CodeLexer { language: language.unwrap_or(&PLAIN), open_comment: false, open_string: None }
    }

    /// A line's runs in order, plain ones included and neighbours of one kind merged, so together they cover the line.
    /// Empty for an empty line.
    pub fn line(&mut self, s: &[u8]) -> Vec<CodeToken> {
        let l = self.language;
        let n = s.len();
        let mut t = Vec::new();
        // Plain text has no colours at all, numbers included.
        if l.is_plain() {
            emit(&mut t, 0, n, CodeKind::Plain);
            return t;
        }
        let mut i = 0;
        // Carried over from the line before.
        if let (true, Some((_, close))) = (self.open_comment, l.block) {
            let Some(end) = find(close, s, 0, false) else {
                emit(&mut t, 0, n, CodeKind::Comment);
                return t;
            };
            emit(&mut t, 0, end, CodeKind::Comment);
            i = end;
            self.open_comment = false;
        } else if let Some(delim) = self.open_string {
            let Some(end) = find(delim, s, 0, escapes_in(l, delim)) else {
                emit(&mut t, 0, n, CodeKind::String);
                return t;
            };
            emit(&mut t, 0, end, CodeKind::String);
            i = end;
            self.open_string = None;
        }
        let mut plain = i;
        while i < n {
            let c = s[i];
            // A block comment first, so Lua's --[[ is not taken for its line comment.
            if let Some((open, close)) = l.block
                && matches(open, s, i)
            {
                emit(&mut t, plain, i, CodeKind::Plain);
                let Some(end) = find(close, s, i + open.len(), false) else {
                    emit(&mut t, i, n, CodeKind::Comment);
                    self.open_comment = true;
                    return t;
                };
                emit(&mut t, i, end, CodeKind::Comment);
                i = end;
                plain = end;
                continue;
            }
            // A comment to the line's end; "#" only where it does not end a word or follow a "$" (shell's `$#`).
            let line_comment = l.line_comments.iter().find(|m| matches(m, s, i));
            if let Some(&m) = line_comment
                && (m != "#" || i == 0 || (!is_letter(s[i - 1]) && s[i - 1] != b'$'))
            {
                emit(&mut t, plain, i, CodeKind::Plain);
                emit(&mut t, i, n, CodeKind::Comment);
                return t;
            }
            if let Some(&delim) = l.multiline.iter().find(|m| matches(m, s, i)) {
                emit(&mut t, plain, i, CodeKind::Plain);
                let Some(end) = find(delim, s, i + delim.len(), escapes_in(l, delim)) else {
                    emit(&mut t, i, n, CodeKind::String);
                    self.open_string = Some(delim);
                    return t;
                };
                emit(&mut t, i, end, CodeKind::String);
                i = end;
                plain = end;
                continue;
            }
            if c != 0 && l.quotes.as_bytes().contains(&c) {
                emit(&mut t, plain, i, CodeKind::Plain);
                let quote = [c];
                // A quote is ASCII, so it is a one-character string.
                let quote = std::str::from_utf8(&quote).unwrap_or("\"");
                let end = find(quote, s, i + 1, true).unwrap_or(n);
                emit(&mut t, i, end, CodeKind::String);
                i = end;
                plain = end;
                continue;
            }
            if l.dollar && c == b'$' && i + 1 < n && is_variable_start(s[i + 1]) {
                emit(&mut t, plain, i, CodeKind::Plain);
                let mut j = i + 1;
                if s[j] == b'{' {
                    while j < n && s[j] != b'}' {
                        j += 1;
                    }
                    j = if j < n { j + 1 } else { n };
                } else {
                    while j < n && is_word_char(s[j]) {
                        j += 1;
                    }
                }
                emit(&mut t, i, j, CodeKind::Variable);
                i = j;
                plain = j;
                continue;
            }
            if c.is_ascii_digit() && (i == 0 || !is_word_char(s[i - 1])) {
                emit(&mut t, plain, i, CodeKind::Plain);
                let mut j = i + 1;
                while j < n && (s[j].is_ascii_hexdigit() || matches!(s[j], b'.' | b'_' | b'x' | b'X')) {
                    j += 1;
                }
                emit(&mut t, i, j, CodeKind::Number);
                i = j;
                plain = j;
                continue;
            }
            if is_word_start(c) && (i == 0 || !is_word_char(s[i - 1])) {
                let mut j = i + 1;
                while j < n && is_word_char(s[j]) {
                    j += 1;
                }
                // A keyword may end in ? (Ruby's defined?).
                if j < n && s[j] == b'?' && is_keyword(l, &s[i..j + 1]) {
                    j += 1;
                }
                if is_keyword(l, &s[i..j]) {
                    emit(&mut t, plain, i, CodeKind::Plain);
                    emit(&mut t, i, j, CodeKind::Keyword);
                    plain = j;
                } else if l.types {
                    let first = i + s[i..j].iter().take_while(|&&b| b == b'@' || b == b'#').count();
                    let lower = s[first..j].iter().any(u8::is_ascii_lowercase);
                    if first < j && s[first].is_ascii_uppercase() && lower {
                        emit(&mut t, plain, i, CodeKind::Plain);
                        emit(&mut t, i, j, CodeKind::Type);
                        plain = j;
                    }
                }
                i = j;
                continue;
            }
            i += 1;
        }
        emit(&mut t, plain, n, CodeKind::Plain);
        t
    }
}
