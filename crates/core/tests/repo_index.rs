//! Port of tests/core_repo_index_tests.c: which files are indexed, the declarations found in them, the index on disk,
//! keeping up with a newer tree, and Go to Class, Go to Symbol and Find in Files.

use briareus_core::json::Json;
use briareus_core::repo::RepoTree;
use briareus_core::repo_index::*;

#[test]
fn picks_the_files_worth_indexing() {
    assert!(repo_indexable("app/Models/User.php", 1200));
    assert!(repo_indexable("README.md", 10));
    assert!(repo_indexable("docs/notes.TXT", 10));
    assert!(repo_indexable("src/index.ts", -1));
    assert!(repo_indexable("Dockerfile", 10));
    assert!(!repo_indexable("vendor/laravel/framework/src/Foo.php", 10));
    assert!(!repo_indexable("web/node_modules/a/index.js", 10));
    assert!(!repo_indexable("public/build/app.js", 10));
    assert!(!repo_indexable("public/js/app.min.js", 10));
    assert!(!repo_indexable("public/js/app.js.map", 10));
    assert!(!repo_indexable("composer.lock", 10));
    assert!(!repo_indexable("package-lock.json", 10));
    assert!(!repo_indexable("big.php", 2 * 1024 * 1024));
    assert!(!repo_indexable("logo.png", 10));
    assert!(!repo_indexable("LICENSE", 10));
    assert!(!repo_indexable("a\nb.php", 10));
    assert!(!repo_indexable("", 10));
    // A NULL path has no counterpart: the parameter is a &str.
}

/// The declarations of a file as "kind:name@line" (with "<container" when in a class), joined with spaces.
fn symbols_of(path: &str, text: &str) -> String {
    repo_symbols_of(path, text)
        .iter()
        .map(|s| {
            let kind = match s.kind {
                SymbolKind::Class => 'c',
                SymbolKind::Function => 'f',
                SymbolKind::Constant => 'k',
            };
            let mut out = format!("{kind}:{}@{}", s.name, s.line);
            if let Some(c) = &s.container {
                out.push('<');
                out.push_str(c);
            }
            out
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[test]
fn rejects_words_used_as_members_and_template_parameters() {
    assert_eq!(symbols_of("a.php", "Foo::class;\n$this->type;\n$function fake;\nclass Real {}\n"), "c:Real@4");
    assert_eq!(symbols_of("a.ts", "options.type;\nclass extends Base {}\ninterface implements X {}\ntype Real = string;\n"), "c:Real@4");
    assert_eq!(symbols_of("a.cpp", "template <class K, class V>\nclass Real {};\n"), "c:Real@2");
    assert_eq!(symbols_of("a.kt", "enum class Color {}\nfun interface Runner {}\n"), "c:Color@1 c:Runner@2");
}

#[test]
fn finds_declarations_in_php() {
    assert_eq!(
        symbols_of(
            "app/User.php",
            "<?php\n\
             namespace App;\n\
             // class NotThis\n\
             final class User extends Model implements HasName\n\
             {\n    const ROLE = 'admin';\n    public static function &find($id) { return Foo::class; }\n    $s = 'function fake()';\n    private function save(): void\n\
             }\n\
             function helper() {}\n\
             interface HasName {}\n\
             trait Greets {}\n\
             enum Status: string {}\n"
        ),
        "c:User@4 k:ROLE@6<User f:find@7<User f:save@9<User f:helper@11 c:HasName@12 c:Greets@13 c:Status@14"
    );
}

#[test]
fn finds_declarations_in_javascript_and_typescript() {
    assert_eq!(
        symbols_of(
            "src/a.ts",
            "export default class Store {\n  async load(id: string): Promise<void> {\n    const local = 1;\n    this.save(id);\n    if (x) {\n  }\n  static create() {\n}\n\
             export const API_URL = 'x';\n\
             export const handler = async (req) => {\n\
             export type Id = string;\n\
             interface Props {}\n\
             describe('x', () => {\n\
             function plain(a) {\n\
             const options = { type: 'a' };\n\
             function* saga() {\n\
             export function *rootSaga() {}\n"
        ),
        "c:Store@1 f:load@2<Store f:create@7<Store k:API_URL@9 f:handler@10 c:Id@11 c:Props@12 f:plain@14 k:options@15 f:saga@16 f:rootSaga@17"
    );
}

#[test]
fn finds_declarations_in_other_languages() {
    assert_eq!(
        symbols_of("a.py", "class Repo(Base):\n    def __init__(self):\n        pass\ndef main():\n    x = \"def no()\"\n"),
        "c:Repo@1 f:__init__@2<Repo f:main@4"
    );
    assert_eq!(
        symbols_of("a.go", "package main\ntype Server struct {\n}\nfunc (s *Server) Start() error {\nfunc main() {\nconst Limit = 3\n"),
        "c:Server@2 f:Start@4 f:main@5 k:Limit@6"
    );
    // A raw string ending in a backslash closes at its backtick, so the declarations after it are found.
    assert_eq!(
        symbols_of("a.go", "func Fix(p string) string {\n\treturn strings.ReplaceAll(p, `\\`, \"/\")\n}\nfunc Foo() {}\ntype Bar struct {}\n"),
        "f:Fix@1 f:Foo@4 c:Bar@5"
    );
    // Kotlin's and Scala's """ strings are raw too.
    assert_eq!(symbols_of("a.kt", "val p = \"\"\"C:\\\"\"\"\nfun later() {}\nclass Foo {}\n"), "f:later@2 c:Foo@3");
    assert_eq!(symbols_of("a.scala", "val p = \"\"\"C:\\\"\"\"\ndef later() = 1\nclass Foo {}\n"), "f:later@2 c:Foo@3");
    assert_eq!(
        symbols_of("a.rb", "module Billing\n  class Invoice\n    def self.build\n    def total\n"),
        "c:Billing@1 c:Invoice@2<Billing f:build@3<Invoice f:total@4<Invoice"
    );
    // A class named through its namespace is named by its last part.
    assert_eq!(
        symbols_of("a.rb", "class Admin::UsersController < ApplicationController\n  def index\nmodule Api::V1\n"),
        "c:UsersController@1 f:index@2<UsersController c:V1@3"
    );
    // Elixir's dotted module names too.
    assert_eq!(symbols_of("a.ex", "defmodule MyApp.Accounts.User do\n  def create(attrs) do\n"), "c:User@1 f:create@2<User");
    // A template's parameters are no classes; the class after them is.
    assert_eq!(
        symbols_of("a.cpp", "template <class T> class Vector {\n    int size() const {\ntemplate <class K, class V> struct Pair {\n"),
        "c:Vector@1 f:size@2<Vector c:Pair@3"
    );
    // A Go function literal is no declaration, whatever it returns.
    assert_eq!(symbols_of("a.go", "func run() {\n\tsort.Slice(xs, func(i, j int) bool {\n\tf := func(a int) error {\n"), "f:run@1");
    // Generic methods are named without their type parameters.
    assert_eq!(symbols_of("A.cs", "class A {\n    public T Get<T>(string key) {\n    var x = Make<int>(1);\n"), "c:A@1 f:Get@2<A");
    assert_eq!(symbols_of("a.ts", "class L {\n  map<T>(fn: (x: number) => T) {\n"), "c:L@1 f:map@2<L");
    // Calls continuing a list or an expression declare nothing.
    assert_eq!(symbols_of("a.dart", "class W {\n  Widget build(BuildContext context) {\n      const SizedBox(height: 8),\n"), "c:W@1 f:build@2<W");
    assert_eq!(symbols_of("build.gradle", "dependencies {\n    implementation project(':core')\n    implementation platform('x:y:1')\n"), "");
    assert_eq!(
        symbols_of("a.cpp", "Foo::Foo()\n    : m_foo(1)\n    , m_bar(2)\n{\n    std::cout << x\n        << compute(x)\n        && check(b)\n"),
        "f:Foo@1<Foo"
    );
    // An anonymous typedef is named where its body closes; a named one where it opens.
    assert_eq!(
        symbols_of(
            "a.h",
            "typedef struct {\n    union { int a; } u;\n    char *name;\n} RepoEntry;\ntypedef enum { A, B } Kind;\ntypedef struct Foo {\n} Foo;\nstruct Bar {\n};\ntypedef struct\n{\n} Pair, *PairPtr;\n"
        ),
        "c:RepoEntry@1 c:Kind@5 c:Foo@6 c:Bar@8 c:Pair@10"
    );
    // A body that opens and closes on the declaration's line.
    assert_eq!(symbols_of("A.java", "class A {\n    public int getX() { return x; }\n    if (x) { y(); }\n"), "c:A@1 f:getX@2<A");
    assert_eq!(
        symbols_of("a.ts", "class S {\n  constructor(private readonly http: HttpClient) {}\n  get name() { return this._n; }\n"),
        "c:S@1 f:constructor@2<S f:name@3<S"
    );
    assert_eq!(symbols_of("a.c", "static int add(int a, int b) { return a + b; }\n"), "f:add@1");
    assert_eq!(
        symbols_of(
            "a.c",
            "struct point {\n};\nstruct point *p = NULL;\nstatic int add(int a, int b)\n{\n    return add(a, b);\n}\nint main(void) {\n    if (x) {\n    foo(x)\n"
        ),
        "c:point@1 f:add@4 f:main@8"
    );
    assert_eq!(symbols_of("a.cpp", "void Widget::draw(Canvas *cv) const {\n~Widget() {\n"), "f:draw@1<Widget f:~Widget@2");
    assert_eq!(
        symbols_of(
            "A.java",
            "public class A {\n    @Override\n    @GetMapping(\"/x\")\n    public String name()\n    public void run() throws Exception {\n        String s = make(1);\n        return build(\n        new Thread() {\n"
        ),
        "c:A@1 f:name@4<A f:run@5<A"
    );
    // Try-with-resources and a ternary's continuation line declare nothing.
    assert_eq!(
        symbols_of("A.java", "class A {\n    void run() {\n        try (Foo f = new Foo()) {\n        return c\n            ? compute(1)\n            : 0;\n"),
        "c:A@1 f:run@2<A"
    );
    assert_eq!(symbols_of("a.js", "class A {\n  pick() {\n    return cond\n      ? foo(a)\n      : bar(b);\n"), "c:A@1 f:pick@2<A");
    assert_eq!(
        symbols_of("a.rs", "pub struct Config {\npub fn load() -> Config {\nconst MAX: u32 = 1;\ntrait Shape {}\n"),
        "c:Config@1 f:load@2 k:MAX@3 c:Shape@4"
    );
    assert_eq!(symbols_of("a.lua", "local function M.helper()\nfunction obj:method()\n"), "f:helper@1 f:method@2");
    assert_eq!(symbols_of("a.kt", "object Registry {\n    fun get() = 1\n"), "c:Registry@1 f:get@2<Registry");
    // A keyword where the name would be: the declaration is named by the word after it, or there is none.
    assert_eq!(symbols_of("a.kt", "enum class Color { RED }\nfun interface Runner {\n"), "c:Color@1 c:Runner@2");
    assert_eq!(symbols_of("a.cpp", "enum class Mode { On };\n"), "c:Mode@1");
    assert_eq!(symbols_of("a.py", "from enum import Enum\n"), "");
    assert_eq!(symbols_of("a.js", "export default class extends React.Component {\n  render() {\n"), "f:render@2");
    assert_eq!(symbols_of("a.ts", "const type = 'a';\n"), "k:type@1");
    // A default export without a semicolon calls a function; it declares none.
    assert_eq!(symbols_of("a.js", "export default withRouter(App)\n"), "");
    // Languages without declarations of their own, and nothing to read.
    assert_eq!(symbols_of("a.json", "{\"class\": 1}"), "");
    assert_eq!(symbols_of("README.md", "class Foo"), "");
    assert!(repo_symbols_of("a.php", "").is_empty());
}

#[test]
fn keeps_files_in_order_and_on_disk() {
    let mut x = RepoIndex::new();
    x.put("b.php", 5, Some("<?php"));
    x.put("a/c.php", 20, Some("<?php\nclass C {}\n"));
    x.put("b.php", 6, Some("<?php\nfunction b() {}\n"));
    x.put("empty.txt", 0, None);
    // Files keep the place they were added at; the order goes by path.
    assert_eq!(x.count(), 3);
    assert_eq!(x.files[0].path, "b.php");
    assert_eq!(x.files[1].path, "a/c.php");
    assert_eq!(x.files[0].size, 6);
    assert_eq!(x.order, [1, 0, 2]);
    assert_eq!(x.find("b.php"), Some(0));
    assert_eq!(x.find("zz"), None);
    x.symbols();
    assert_eq!(x.symbols.len(), 2);
    assert_eq!(x.symbols[0].name, "C");
    assert_eq!(x.symbols[0].file, 1);
    assert_eq!(x.symbols[1].name, "b");
    assert_eq!(x.symbols[1].file, 0);
    x.git_ref = Some("main".into());
    x.sha = Some("abc".into());
    let bytes = x.serialize();
    let y = RepoIndex::parse(&bytes).unwrap();
    assert_eq!(y.git_ref.as_deref(), Some("main"));
    assert_eq!(y.sha.as_deref(), Some("abc"));
    assert!(y.partial.is_none());
    assert_eq!(y.count(), 3);
    let b = &y.files[y.find("b.php").unwrap()];
    assert_eq!(b.content, "<?php\nfunction b() {}\n");
    assert_eq!(b.len(), 22);
    assert_eq!(y.files[y.find("empty.txt").unwrap()].len(), 0);
    // Anything cut short or not written by the index is refused.
    assert!(RepoIndex::parse(&bytes[..bytes.len() - 3]).is_none());
    assert!(RepoIndex::parse(b"nonsense").is_none());
    assert!(RepoIndex::parse(b"").is_none());
    assert!(RepoIndex::parse(b"BRIAREUS-INDEX 1\nref \nsha \npartial \nfiles x\n").is_none());
    assert!(RepoIndex::parse(b"BRIAREUS-INDEX 1\nref \nsha \nfiles 0\n").is_none());
    let none = RepoIndex::parse(b"BRIAREUS-INDEX 1\nref \nsha \npartial p1\nfiles 0\n").unwrap();
    assert!(none.git_ref.is_none());
    assert_eq!(none.partial.as_deref(), Some("p1"));
    assert_eq!(none.count(), 0);
    // Removing one moves those after it.
    assert!(x.remove("b.php"));
    assert!(!x.remove("b.php"));
    assert_eq!(x.count(), 2);
    assert_eq!(x.files[0].path, "a/c.php");
    assert_eq!(x.find("a/c.php"), Some(0));
    assert_eq!(x.find("empty.txt"), Some(1));
}

#[test]
fn keeps_up_with_the_tree() {
    let j = Json::parse_str(
        "{\"entries\":[{\"path\":\"a.php\",\"type\":\"blob\",\"size\":1},{\"path\":\"b.php\",\"type\":\"blob\",\"size\":1},\
         {\"path\":\"new.php\",\"type\":\"blob\",\"size\":1},{\"path\":\"logo.png\",\"type\":\"blob\",\"size\":1},\
         {\"path\":\"vendor/x.php\",\"type\":\"blob\",\"size\":1},{\"path\":\"src\",\"type\":\"tree\"}]}",
    )
    .unwrap();
    let t = RepoTree::parse(&j).unwrap();
    let mut x = RepoIndex::new();
    x.put("a.php", 1, Some("a"));
    x.put("b.php", 1, Some("b"));
    x.put("gone.php", 1, Some("g"));
    let fetch = repo_index_reconcile(&mut x, &t, &["b.php".to_string()]);
    // Gone and changed files leave; the changed one and the new one are read.
    assert_eq!(x.count(), 1);
    assert_eq!(x.files[0].path, "a.php");
    assert_eq!(fetch, ["b.php", "new.php"]);
}

#[test]
fn holds_to_its_byte_limit() {
    let mut x = RepoIndex::new();
    x.put("a.php", 1, Some("abc"));
    x.put("b.php", 1, Some("de"));
    assert_eq!(x.bytes, 5);
    x.put("a.php", 1, Some("a"));
    assert_eq!(x.bytes, 3);
    x.remove("b.php");
    assert_eq!(x.bytes, 1);
    // A tree of 1 MB files is read only as far as the limit allows, the index's own bytes counted.
    let mut s = String::from("{\"entries\":[");
    for i in 0..300 {
        s.push_str(&format!("{}{{\"path\":\"f{i}.php\",\"type\":\"blob\",\"size\":1048576}}", if i > 0 { "," } else { "" }));
    }
    s.push_str(",{\"path\":\"a.php\",\"type\":\"blob\",\"size\":1},{\"path\":\"small.php\",\"type\":\"blob\",\"size\":-1}]}");
    let t = RepoTree::parse(&Json::parse_str(&s).unwrap()).unwrap();
    let fetch = repo_index_reconcile(&mut x, &t, &[]);
    // 191 whole megabytes fit beside a.php's byte; the file of unknown size is read and held to the limit then.
    assert_eq!(fetch.len(), 192);
    assert_eq!(fetch[191], "small.php");
}

#[test]
fn reads_a_commit_for_walking_back() {
    let j = Json::parse_str(
        "{\"commit\":{\"sha\":\"c2\",\"parents\":[\"c1\",\"m\"]},\"files\":[{\"filename\":\"a.php\"},\
         {\"filename\":\"new.php\",\"previousFilename\":\"old.php\"},{\"status\":\"x\"}],\"truncated\":true}",
    )
    .unwrap();
    let c = repo_commit_changes(&j).unwrap();
    assert_eq!(c.paths, ["a.php", "new.php", "old.php"]);
    assert_eq!(c.parent.as_deref(), Some("c1"));
    assert!(c.truncated);
    let c = repo_commit_changes(&Json::parse_str("{\"commit\":{\"sha\":\"root\",\"parents\":[]},\"files\":[]}").unwrap()).unwrap();
    assert!(c.paths.is_empty());
    assert!(c.parent.is_none());
    assert!(!c.truncated);
    assert!(repo_commit_changes(&Json::parse_str("{\"files\":[]}").unwrap()).is_none());
}

#[test]
fn searches_symbols_and_text() {
    let mut x = RepoIndex::new();
    let user = "<?php\nclass UserController {\n    public function show() {}\n}\n";
    let repo = "<?php\nclass UserRepository {\n    public function findUser() {}\n}\nfunction user() {}\n";
    x.put("app/Http/UserController.php", 1, Some(user));
    x.put("app/UserRepository.php", 1, Some(repo));
    x.symbols();
    let found = repo_index_find_symbols(&x, "UC", true, 10);
    assert_eq!(found.len(), 1);
    assert_eq!(x.symbols[found[0]].name, "UserController");
    // The name itself first; classes alone leave the functions out.
    let found = repo_index_find_symbols(&x, "user", false, 10);
    assert!(found.len() >= 3);
    assert_eq!(x.symbols[found[0]].name, "user");
    assert_eq!(repo_index_find_symbols(&x, "user", true, 10).len(), 2);
    assert_eq!(repo_index_find_symbols(&x, "user", false, 1).len(), 1);
    assert!(repo_index_find_symbols(&x, " ", false, 10).is_empty());
    assert!(repo_index_find_symbols(&x, "zzz", false, 10).is_empty());
    assert!(repo_index_find_symbols(&x, "a", false, 0).is_empty());
    let (hits, total) = repo_index_find_text(&x, "FUNCTION", 2);
    // Case ignored, one hit per line, files in path order; past the limit only counted.
    assert_eq!(total, 3);
    assert_eq!(hits.len(), 2);
    assert_eq!(x.files[hits[0].file].path, "app/Http/UserController.php");
    assert_eq!(hits[0].line, 3);
    assert_eq!(hits[0].column, 11);
    assert_eq!(hits[0].start, 29);
    assert_eq!(x.files[hits[1].file].path, "app/UserRepository.php");
    assert_eq!(hits[1].line, 3);
    assert_eq!(repo_index_find_text(&x, "class user", 10).0.len(), 2);
    let (hits, total) = repo_index_find_text(&x, "", 10);
    assert!(hits.is_empty());
    assert_eq!(total, 0);
    // A NULL query has no counterpart: the parameter is a &str.
    assert!(repo_index_find_text(&x, "nowhere", 10).0.is_empty());
}
