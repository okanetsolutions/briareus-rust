//! Port of tests/core_repo_tests.c: repo.c and highlight.c. The Files tab's tree order, Go to File, one file and its
//! lines, and the colours of a line.

use briareus_core::highlight::{CodeKind, CodeLexer, code_language_name, code_language_of};
use briareus_core::json::Json;
use briareus_core::repo::*;
use std::cmp::Ordering;

fn tree_of(text: &str) -> Option<RepoTree> {
    RepoTree::parse(&Json::parse_str(text).unwrap())
}

/// The entries' paths in the order the tab lists them, joined with spaces.
fn order_of(t: &RepoTree) -> String {
    t.entries.iter().map(|e| e.path.as_str()).collect::<Vec<_>>().join(" ")
}

#[test]
fn lists_folders_first_in_natural_order() {
    let mut t = tree_of(
        "{\"ref\":\"main\",\"sha\":\"abc\",\"truncated\":false,\"entries\":[\
         {\"path\":\"src/file10.c\",\"type\":\"blob\",\"size\":10},{\"path\":\"README.md\",\"type\":\"blob\",\"size\":5},\
         {\"path\":\"src\",\"type\":\"tree\"},{\"path\":\"src/file2.c\",\"type\":\"blob\",\"size\":2},\
         {\"path\":\"src/lib\",\"type\":\"tree\"},{\"path\":\"src/lib/a.c\",\"type\":\"blob\"},\
         {\"path\":\"Makefile\",\"type\":\"blob\",\"size\":1},{\"path\":\"app\",\"type\":\"tree\"},{\"path\":\"\"},{\"type\":\"blob\"}]}",
    )
    .unwrap();
    assert_eq!(t.git_ref, "main");
    assert_eq!(t.sha.as_deref(), Some("abc"));
    assert!(!t.truncated);
    assert_eq!(order_of(&t), "app src src/lib src/lib/a.c src/file2.c src/file10.c Makefile README.md");
    assert_eq!(t.entries.len(), 8);
    assert_eq!(t.file_count(), 5);
    let lib = t.find("src/lib").unwrap();
    assert!(t.entries[lib].folder);
    assert_eq!(t.entries[lib].name(), "lib");
    assert_eq!(t.entries[lib].depth, 1);
    let a = t.find("src/lib/a.c").unwrap();
    assert_eq!(t.entries[a].size, -1);
    assert_eq!(t.entries[a].depth, 2);
    assert_eq!(t.entries[t.find("src/file10.c").unwrap()].size, 10);
    assert_eq!(t.find("nope"), None);
    // A NULL path has no counterpart: the parameter is a &str.
    // Skipping a folder steps over everything in it; a file is one row.
    let src = t.find("src").unwrap();
    assert_eq!(t.skip(src), t.find("Makefile").unwrap());
    assert_eq!(t.skip(a), a + 1);
    assert_eq!(t.skip(t.entries.len() + 3), t.entries.len());
    // Revealing a file unfolds the folders that hold it, and nothing else.
    t.reveal("src/lib/a.c");
    assert!(t.entries[src].open);
    assert!(t.entries[lib].open);
    assert!(!t.entries[t.find("app").unwrap()].open);
}

#[test]
fn puts_back_folders_a_truncated_list_skipped() {
    let t = tree_of(
        "{\"ref\":\"dev\",\"truncated\":true,\"entries\":[{\"path\":\"a/b/c.txt\",\"type\":\"blob\",\"size\":1},\
         {\"path\":\"a/b/c.txt\",\"type\":\"blob\"},{\"path\":\"z.txt\",\"type\":\"blob\"}]}",
    )
    .unwrap();
    assert!(t.truncated);
    assert!(t.sha.is_none());
    assert_eq!(order_of(&t), "a a/b a/b/c.txt z.txt");
    assert!(t.entries[0].folder);
    assert!(t.entries[1].folder);
    assert_eq!(t.entries[0].size, -1);
    // The first of the repeated entries is kept.
    assert_eq!(t.entries[2].size, 1);
    assert!(tree_of("{\"entries\":{}}").is_none());
    assert!(tree_of("[]").is_none());
    let t = tree_of("{\"entries\":[]}").unwrap();
    assert_eq!(t.entries.len(), 0);
    assert_eq!(t.git_ref, "");
}

#[test]
fn compares_names_as_people_do() {
    assert_eq!(repo_name_compare("file2", "file10"), Ordering::Less);
    assert_eq!(repo_name_compare("File", "file"), Ordering::Equal);
    assert_eq!(repo_name_compare("a", "B"), Ordering::Less);
    assert_eq!(repo_name_compare("v007", "v7"), Ordering::Equal);
    assert_eq!(repo_name_compare("v8", "v007"), Ordering::Greater);
    assert_eq!(repo_name_compare("abc", "ab"), Ordering::Greater);
    assert_eq!(repo_name_compare("x1y", "x1z"), Ordering::Less);
    assert_eq!(repo_name_compare("12", "13"), Ordering::Less);
}

#[test]
fn finds_files_as_go_to_file_does() {
    let t = tree_of(
        "{\"entries\":[{\"path\":\"app/Http/Controllers/UserController.php\",\"type\":\"blob\"},\
         {\"path\":\"app/Models/User.php\",\"type\":\"blob\"},{\"path\":\"user/contracts/notes.md\",\"type\":\"blob\"},\
         {\"path\":\"app/Http\",\"type\":\"tree\"},{\"path\":\"tests/Feature/Http/UserControllerTest.php\",\"type\":\"blob\"}]}",
    )
    .unwrap();
    let found = repo_find_files(&t, "usercon", 10);
    assert!(found.len() >= 2);
    // Matched inside the file's name ranks above a match spread over folders; the shorter path wins a tie.
    assert_eq!(t.entries[found[0]].path, "app/Http/Controllers/UserController.php");
    assert_eq!(t.entries[found[1]].path, "tests/Feature/Http/UserControllerTest.php");
    // Capitals as word starts, case and spaces ignored.
    let found = repo_find_files(&t, "U C", 10);
    assert!(!found.is_empty());
    assert_eq!(t.entries[found[0]].path, "app/Http/Controllers/UserController.php");
    // A slash matches across folders; folders are never found.
    let found = repo_find_files(&t, "models/user", 10);
    assert_eq!(found.len(), 1);
    assert_eq!(t.entries[found[0]].path, "app/Models/User.php");
    assert!(repo_find_files(&t, "   ", 10).is_empty());
    assert!(repo_find_files(&t, "", 10).is_empty());
    assert!(repo_find_files(&t, "zzz", 10).is_empty());
    assert!(repo_find_files(&t, "user", 0).is_empty());
    assert_eq!(repo_find_files(&t, "php", 1).len(), 1);
    assert_eq!(repo_match_score("", "a"), None);
    // A NULL path has no counterpart: the parameter is a &str.
    assert!(repo_match_score("ab", "x/ab").unwrap() > 1000);
    assert!(repo_match_score("xa", "x/ab").unwrap() < 1000);
    // A word start that leaves the rest of the query unmatched (the p of .php) falls back to a match inside a word.
    assert!(repo_match_score("port", "app/Http/Report.php").unwrap() > 1000);
    assert!(repo_match_score("port", "ExportController.php").is_some());
    assert!(repo_match_score("pper", "src/Mapper.php").is_some());
    assert!(repo_match_score("pdate", "UpdateUser.php").is_some());
    assert!(repo_match_score("rco", "UserController_report.php").is_some());
    assert!(repo_match_score("ab", "Tab_a.txt").is_some());
    assert!(repo_match_score("ab", "TabA").is_some());
    let mid = repo_match_score("port", "app/Report.php").unwrap();
    assert!(repo_match_score("port", "app/Port.php").unwrap() > mid);
    assert_eq!(repo_match_score("port", "app/Pot.php"), None);
}

#[test]
fn reads_one_file() {
    let j = Json::parse_str(
        "{\"path\":\"a/b.php\",\"ref\":\"abc\",\"size\":12,\"content\":\"<?php\\necho 1;\\n\",\"binary\":false,\"tooLarge\":false,\"url\":\"https://github.com/o/r/blob/abc/a/b.php\"}",
    )
    .unwrap();
    let f = RepoFile::parse(&j).unwrap();
    assert_eq!(f.path, "a/b.php");
    assert_eq!(f.git_ref, "abc");
    assert_eq!(f.size, 12);
    assert_eq!(f.content.as_deref(), Some("<?php\necho 1;\n"));
    assert!(!f.binary);
    assert!(!f.too_large);
    assert_eq!(f.url.as_deref(), Some("https://github.com/o/r/blob/abc/a/b.php"));
    let j = Json::parse_str("{\"path\":\"big.bin\",\"size\":2000000,\"content\":null,\"binary\":false,\"tooLarge\":true,\"url\":null}").unwrap();
    let f = RepoFile::parse(&j).unwrap();
    assert!(f.content.is_none());
    assert!(f.too_large);
    assert!(f.url.is_none());
    assert_eq!(f.git_ref, "");
    assert!(RepoFile::parse(&Json::parse_str("{\"size\":1}").unwrap()).is_none());
}

#[test]
fn splits_lines() {
    let lines = repo_lines("one\r\ntwo\n\nfour");
    assert_eq!(lines.len(), 4);
    assert_eq!(lines[0].len, 3);
    assert_eq!(lines[1].start, 5);
    assert_eq!(lines[1].len, 3);
    assert_eq!(lines[2].len, 0);
    assert_eq!(lines[3].start, 10);
    assert_eq!(lines[3].len, 4);
    // A final line break ends the last line instead of starting an empty one.
    let lines = repo_lines("a\nb\r\n");
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[1].len, 1);
    let lines = repo_lines("x\r");
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0].len, 1);
    assert!(repo_lines("").is_empty());
    // A NULL text has no counterpart: the parameter is a &str.
    // More lines than the first allocation holds.
    let many = "l\n".repeat(40) + "last";
    assert_eq!(repo_lines(&many).len(), 41);
}

/// A line's runs as "kind:text" joined with "|", the lexer's state carried from the calls before.
fn runs_of(lx: &mut CodeLexer, line: &str) -> String {
    let tokens = lx.line(line.as_bytes());
    let kind = |k: CodeKind| match k {
        CodeKind::Plain => "p",
        CodeKind::Keyword => "k",
        CodeKind::String => "s",
        CodeKind::Comment => "c",
        CodeKind::Number => "n",
        CodeKind::Type => "t",
        CodeKind::Variable => "v",
    };
    // Together the runs give the line back.
    assert_eq!(tokens.iter().map(|t| t.len).sum::<usize>(), line.len());
    tokens.iter().map(|t| format!("{}:{}", kind(t.kind), &line[t.start..t.start + t.len])).collect::<Vec<_>>().join("|")
}

#[test]
fn picks_a_language_by_name() {
    let name = |p: &str| code_language_name(code_language_of(p));
    assert_eq!(name("app/Models/User.php"), "PHP");
    assert_eq!(name("resources/views/home.blade.php"), "Blade");
    assert_eq!(name("Dockerfile"), "Dockerfile");
    assert_eq!(name("deploy/.env"), "Config");
    assert_eq!(name("src/App.TSX"), "TypeScript");
    assert_eq!(name("core/repo.h"), "C");
    assert_eq!(name("README.md"), "Text");
    assert_eq!(name("LICENSE"), "Text");
    assert_eq!(name(""), "Text");
    // NULL paths and languages have no counterpart; plain text is the lexer's own default.
    assert_eq!(CodeLexer::new(None).language.name(), "Text");
    assert_eq!(name("a.less"), "Less");
}

#[test]
fn colours_a_line() {
    let mut lx = CodeLexer::new(Some(code_language_of("x.php")));
    assert_eq!(
        runs_of(&mut lx, "public function show($id) { return 'a\\'b' . 42; } // done"),
        "k:public|p: |k:function|p: show(|v:$id|p:) { |k:return|p: |s:'a\\'b'|p: . |n:42|p:; } |c:// done"
    );
    // A block comment runs into the next line, and ends there.
    assert_eq!(runs_of(&mut lx, "$x = new User(); /* one"), "v:$x|p: = |k:new|p: |t:User|p:(); |c:/* one");
    assert!(lx.open_comment);
    assert_eq!(runs_of(&mut lx, "two */ #[Attr]"), "c:two */|p: |c:#[Attr]");
    assert!(!lx.open_comment);
    assert_eq!(runs_of(&mut lx, ""), "");
    assert_eq!(runs_of(&mut lx, "/* still"), "c:/* still");
    assert_eq!(runs_of(&mut lx, "open"), "c:open");
    // A multi-line string, as Python's """.
    let mut lx = CodeLexer::new(Some(code_language_of("a.py")));
    assert_eq!(runs_of(&mut lx, "def f(): s = \"\"\"start"), "k:def|p: f(): s = |s:\"\"\"start");
    assert_eq!(runs_of(&mut lx, "middle"), "s:middle");
    assert_eq!(runs_of(&mut lx, "end\"\"\" # note"), "s:end\"\"\"|p: |c:# note");
    assert_eq!(runs_of(&mut lx, "x = \"\"\"one line\"\"\" + None"), "p:x = |s:\"\"\"one line\"\"\"|p: + |k:None");
    // An unclosed quote ends with its line; a word's "#" is not a comment in shell, and `${...}` is a variable.
    let mut lx = CodeLexer::new(Some(code_language_of("run.sh")));
    assert_eq!(runs_of(&mut lx, "echo ${HOME}/a#b \"open"), "k:echo|p: |v:${HOME}|p:/a#b |s:\"open");
    assert_eq!(runs_of(&mut lx, "x=$# # c"), "p:x=$# |c:# c");
    assert_eq!(runs_of(&mut lx, "echo ${unterminated"), "k:echo|p: |v:${unterminated");
    assert_eq!(runs_of(&mut lx, "$name $_private $9 $"), "v:$name|p: |v:$_private|p: $|n:9|p: $");
    // SQL's keywords in any case; numbers inside words stay plain; hex numbers.
    let mut lx = CodeLexer::new(Some(code_language_of("q.sql")));
    assert_eq!(
        runs_of(&mut lx, "SELECT a1 FROM t WHERE x = 0x1F -- c"),
        "k:SELECT|p: a1 |k:FROM|p: t |k:WHERE|p: x = |n:0x1F|p: |c:-- c"
    );
    // Ruby's defined?, C's preprocessor words, Lua's block comment.
    let mut lx = CodeLexer::new(Some(code_language_of("a.rb")));
    assert_eq!(runs_of(&mut lx, "defined?(x)"), "k:defined?|p:(x)");
    let mut lx = CodeLexer::new(Some(code_language_of("a.c")));
    assert_eq!(runs_of(&mut lx, "#include <stdio.h>"), "k:#include|p: <stdio.h>");
    let mut lx = CodeLexer::new(Some(code_language_of("a.lua")));
    assert_eq!(runs_of(&mut lx, "--[[ block ]] local x"), "c:--[[ block ]]|p: |k:local|p: x");
    // Plain text has no colours.
    let mut lx = CodeLexer::new(None);
    assert_eq!(runs_of(&mut lx, "if \"x\" 1 # y"), "p:if \"x\" 1 # y");
    // A JavaScript template string across lines.
    let mut lx = CodeLexer::new(Some(code_language_of("a.js")));
    assert_eq!(runs_of(&mut lx, "const s = `a"), "k:const|p: s = |s:`a");
    assert_eq!(runs_of(&mut lx, "b` + ALL"), "s:b`|p: + ALL");
    // Go's raw strings have no escapes: a backslash before the closing backtick does not hide it.
    let mut lx = CodeLexer::new(Some(code_language_of("a.go")));
    assert_eq!(runs_of(&mut lx, "x := `\\` + y"), "p:x := |s:`\\`|p: + y");
    assert_eq!(runs_of(&mut lx, "s := `a"), "p:s := |s:`a");
    assert_eq!(runs_of(&mut lx, "b\\` + y"), "s:b\\`|p: + y");
}
