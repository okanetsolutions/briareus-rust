//! Port of tests/core_markdown_tests.c.

use briareus_core::markdown::*;

/// Blocks written out as one string: <kind attrs>text for each, so a whole parse reads as one expectation.
fn blocks_desc(source: &str) -> String {
    let mut s = String::new();
    for k in md_parse(source) {
        match k.kind {
            MdBlockKind::Paragraph => s.push_str("<p>"),
            MdBlockKind::Heading => s.push_str(&format!("<h{}>", k.level)),
            MdBlockKind::Bullet => s.push_str(&format!(
                "<li{} {}{}>",
                k.indent,
                k.marker.as_deref().unwrap_or(""),
                match k.task {
                    1 => " [ ]",
                    2 => " [x]",
                    _ => "",
                }
            )),
            MdBlockKind::Quote => s.push_str("<quote>"),
            MdBlockKind::Code => match &k.language {
                Some(l) => s.push_str(&format!("<code {l}>")),
                None => s.push_str("<code>"),
            },
            MdBlockKind::Rule => s.push_str("<hr>"),
            MdBlockKind::Table => {
                s.push_str(&format!("<table {} {}x{}>", k.aligns, k.rows, k.cols));
                s.push_str(&k.cells.join("|"));
            }
        }
        if let Some(t) = &k.text {
            s.push_str(t);
        }
    }
    s
}

/// Spans written out as [flags:text@url], flags as B I C L S P.
fn spans_desc(text: &str) -> String {
    let mut s = String::new();
    for span in md_inline(text) {
        let f = span.flags;
        s.push('[');
        for (bit, c) in [(SPAN_BOLD, 'B'), (SPAN_ITALIC, 'I'), (SPAN_CODE, 'C'), (SPAN_LINK, 'L'), (SPAN_STRIKE, 'S'), (SPAN_IMAGE, 'P')] {
            if f & bit != 0 {
                s.push(c);
            }
        }
        s.push(':');
        s.push_str(&span.text);
        if let Some(url) = &span.url {
            s.push('@');
            s.push_str(url);
        }
        // A picture's own address, where it is not what a click opens.
        if let Some(image) = &span.image
            && Some(image) != span.url.as_ref()
        {
            s.push('!');
            s.push_str(image);
        }
        if span.image.is_some() != (f & SPAN_IMAGE != 0) {
            s.push('?');
        }
        s.push(']');
    }
    s
}

/// A block's pictures written out as `alt@url`, one per line.
fn images_desc(source: &str) -> String {
    let mut s = String::new();
    for b in md_parse(source) {
        for image in md_block_images(&b) {
            s.push_str(&format!("{}@{}\n", image.alt, image.url));
        }
    }
    s
}

// MARK: - Blocks

#[test]
fn empty_and_null_sources_have_no_blocks() {
    // A NULL source has no counterpart: the parser takes &str.
    assert!(md_parse("").is_empty());
    assert!(md_parse("\n\n  \n\t\n").is_empty());
}


#[test]
fn headings_take_one_to_six_hashes_and_a_space() {
    assert_eq!(blocks_desc("# One\n## Two\n### Three\n#### Four\n##### Five\n###### Six"), "<h1>One<h2>Two<h3>Three<h4>Four<h5>Five<h6>Six");
    assert_eq!(blocks_desc("####### Seven"), "<p>####### Seven");
    assert_eq!(blocks_desc("#nospace"), "<p>#nospace");
    assert_eq!(blocks_desc("#\ttab"), "<p>#\ttab");
    assert_eq!(blocks_desc("#"), "<p>#");
    assert_eq!(blocks_desc("#   Spaced   out   "), "<h1>Spaced   out");
    assert_eq!(blocks_desc("   ## Indented"), "<h2>Indented");
    assert_eq!(blocks_desc("## Keeps **bold** markers"), "<h2>Keeps **bold** markers");
}

#[test]
fn headings_and_rules_end_a_paragraph() {
    assert_eq!(blocks_desc("intro\n# Title\nbody"), "<p>intro<h1>Title<p>body");
    assert_eq!(blocks_desc("above\n---\nbelow"), "<p>above<hr><p>below");
}

#[test]
fn paragraph_lines_join_and_blank_lines_split_them() {
    assert_eq!(blocks_desc("one\ntwo\nthree"), "<p>one\ntwo\nthree");
    assert_eq!(blocks_desc("one\n\ntwo"), "<p>one<p>two");
    assert_eq!(blocks_desc("one\n   \n\t\ntwo"), "<p>one<p>two");
    assert_eq!(blocks_desc("\n\none\n\n\n"), "<p>one");
    // Paragraph lines are kept as written, indentation included.
    assert_eq!(blocks_desc("  indented\nflush"), "<p>  indented\nflush");
}

#[test]
fn crlf_sources_parse_like_lf() {
    assert_eq!(blocks_desc("# Title\r\none\r\ntwo\r\n\r\n- item\r\n```c\r\nx\r\n```\r\n"), "<h1>Title<p>one\ntwo<li0 \u{2022}>item<code c>x");
}

#[test]
fn rules_need_three_of_the_same_mark() {
    assert_eq!(blocks_desc("---"), "<hr>");
    assert_eq!(blocks_desc("***"), "<hr>");
    assert_eq!(blocks_desc("___"), "<hr>");
    assert_eq!(blocks_desc("- - -"), "<hr>");
    assert_eq!(blocks_desc("* * *"), "<hr>");
    assert_eq!(blocks_desc("----------"), "<hr>");
    assert_eq!(blocks_desc("  ---  "), "<hr>");
    assert_eq!(blocks_desc("--"), "<p>--");
    assert_eq!(blocks_desc("-*-"), "<p>-*-");
    assert_eq!(blocks_desc("--- x"), "<p>--- x");
    assert_eq!(blocks_desc("==="), "<p>===");
}

#[test]
fn bullets_take_dash_star_or_plus_and_nest_by_two_spaces() {
    assert_eq!(blocks_desc("- dash\n* star\n+ plus"), "<li0 \u{2022}>dash<li0 \u{2022}>star<li0 \u{2022}>plus");
    assert_eq!(blocks_desc("- a\n  - b\n    - c\n   - d\n\t- e\n\t\t- f"),
                    "<li0 \u{2022}>a<li1 \u{2022}>b<li2 \u{2022}>c<li1 \u{2022}>d<li0 \u{2022}>e<li1 \u{2022}>f");
    assert_eq!(blocks_desc("-nospace"), "<p>-nospace");
    assert_eq!(blocks_desc("- "), "<li0 \u{2022}>");
    assert_eq!(blocks_desc("-  two spaces"), "<li0 \u{2022}> two spaces");
}

#[test]
fn ordered_markers_keep_their_number_with_a_dot() {
    assert_eq!(blocks_desc("1. one\n2) two\n10. ten\n999. big"), "<li0 1.>one<li0 2.>two<li0 10.>ten<li0 999.>big");
    assert_eq!(blocks_desc("  3. nested"), "<li1 3.>nested");
    assert_eq!(blocks_desc("1000. too long"), "<p>1000. too long");
    assert_eq!(blocks_desc("1.no space"), "<p>1.no space");
    assert_eq!(blocks_desc("1:x"), "<p>1:x");
    assert_eq!(blocks_desc("v1. not a number"), "<p>v1. not a number");
}

#[test]
fn a_paragraph_ends_where_a_list_starts() {
    assert_eq!(blocks_desc("Steps:\n1. one\n2. two\nafter"), "<p>Steps:<li0 1.>one<li0 2.>two<p>after");
}

#[test]
fn indented_lines_continue_the_list_item_above() {
    assert_eq!(blocks_desc("- one\n  more\n   and more\nflush"), "<li0 \u{2022}>one\nmore\nand more<p>flush");
    // An indented line after a blank line still belongs to the item.
    assert_eq!(blocks_desc("- one\n\n  later"), "<li0 \u{2022}>one\nlater");
    assert_eq!(blocks_desc("- one\n\tafter tab"), "<li0 \u{2022}>one<p>\tafter tab");
}

#[test]
fn task_items_carry_their_box() {
    assert_eq!(blocks_desc("- [ ] open\n- [x] done\n- [X] Done\n+ [ ]\n- [x]\n1. [x] numbered"),
                    "<li0 \u{2022} [ ]>open<li0 \u{2022} [x]>done<li0 \u{2022} [x]>Done<li0 \u{2022} [ ]><li0 \u{2022} [x]><li0 1. [x]>numbered");
    assert_eq!(blocks_desc("- [ ]tight"), "<li0 \u{2022}>[ ]tight");
    assert_eq!(blocks_desc("- [y] other"), "<li0 \u{2022}>[y] other");
    assert_eq!(blocks_desc("- [] empty"), "<li0 \u{2022}>[] empty");
    assert_eq!(blocks_desc("  - [ ] nested"), "<li1 \u{2022} [ ]>nested");
    assert_eq!(blocks_desc("[ ] not a bullet"), "<p>[ ] not a bullet");
}

#[test]
fn quotes_gather_lines_without_their_marker() {
    assert_eq!(blocks_desc("> one\n>two\n>   three  "), "<quote>one\ntwo\nthree");
    assert_eq!(blocks_desc("> a\n>\n> b"), "<quote>a\n\nb");
    assert_eq!(blocks_desc("> > nested"), "<quote>> nested");
    assert_eq!(blocks_desc("  > indented"), "<quote>indented");
    assert_eq!(blocks_desc("> # not a heading"), "<quote># not a heading");
}

#[test]
fn quotes_end_at_blank_lines_and_other_blocks() {
    assert_eq!(blocks_desc("> q\n\n> r"), "<quote>q<quote>r");
    assert_eq!(blocks_desc("> q\nplain"), "<quote>q<p>plain");
    assert_eq!(blocks_desc("para\n> q"), "<p>para<quote>q");
    assert_eq!(blocks_desc("> q\n# H"), "<quote>q<h1>H");
    assert_eq!(blocks_desc("> q\n- item"), "<quote>q<li0 \u{2022}>item");
    assert_eq!(blocks_desc("> q\n```\nc\n```"), "<quote>q<code>c");
    assert_eq!(blocks_desc("> q\n---"), "<quote>q<hr>");
}

#[test]
fn fences_keep_their_lines_verbatim() {
    assert_eq!(blocks_desc("```\n  indented\n# not heading\n- not bullet\n\n> not quote\n```"), "<code>  indented\n# not heading\n- not bullet\n\n> not quote");
    assert_eq!(blocks_desc("```python  \nx = 1\n```"), "<code python>x = 1");
    assert_eq!(blocks_desc("```   js\nx\n```"), "<code js>x");
    assert_eq!(blocks_desc("~~~sh\nls\n~~~"), "<code sh>ls");
    assert_eq!(blocks_desc("```\n```"), "<code>");
    assert_eq!(blocks_desc("```\n\n```"), "<code>");
    assert_eq!(blocks_desc("  ```\nx\n  ```  "), "<code>x");
    assert_eq!(blocks_desc("```\ncode\n```\nafter"), "<code>code<p>after");
    assert_eq!(blocks_desc("before\n```\ncode\n```"), "<p>before<code>code");
}

#[test]
fn a_fence_closes_only_on_its_own_mark_at_least_as_long() {
    assert_eq!(blocks_desc("````\n```\n````"), "<code>```");
    assert_eq!(blocks_desc("```\n~~~\n```"), "<code>~~~");
    assert_eq!(blocks_desc("~~~\n```\n~~~"), "<code>```");
    assert_eq!(blocks_desc("```\nx\n``````"), "<code>x");
    assert_eq!(blocks_desc("```\n``` not closing\n```"), "<code>``` not closing");
}

#[test]
fn an_unterminated_fence_runs_to_the_end() {
    assert_eq!(blocks_desc("```go\nfunc a() {}\n\n# still code"), "<code go>func a() {}\n\n# still code");
    assert_eq!(blocks_desc("text\n```"), "<p>text<code>");
    assert_eq!(blocks_desc("````\n```"), "<code>```");
}

#[test]
fn tables_read_alignments_from_the_delimiter_row() {
    assert_eq!(blocks_desc("| a | b | c | d |\n| --- | :--- | :---: | ---: |\n| 1 | 2 | 3 | 4 |"), "<table llcr 2x4>a|b|c|d|1|2|3|4");
    assert_eq!(blocks_desc("|a|b|\n|-|:-:|"), "<table lc 1x2>a|b");
    assert_eq!(blocks_desc("a | b\n--|--\n1 | 2"), "<table ll 2x2>a|b|1|2");
    assert_eq!(blocks_desc("| a |\n|---|\n| 1 |"), "<table l 2x1>a|1");
}

#[test]
fn table_rows_are_padded_or_cut_to_the_header() {
    assert_eq!(blocks_desc("| a | b | c |\n|---|---|---|\n| 1 |\n| 1 | 2 | 3 | 4 | 5 |\n| | x | |"), "<table lll 4x3>a|b|c|1|||1|2|3||x|");
}

#[test]
fn table_cells_unescape_pipes() {
    let b = md_parse("| code | note |\n|---|---|\n| `a \\| b` | trailing \\|\n");
    assert_eq!(b.len(), 1);
    assert_eq!(b[0].rows, 2);
    assert_eq!(b[0].cols, 2);
    assert_eq!(b[0].cells[2], "`a | b`");
    assert_eq!(b[0].cells[3], "trailing |");
    // Written back, the table reads the same.
    assert_eq!(md_table_source(&b[0]), "| code | note |\n| --- | --- |\n| `a \\| b` | trailing \\| |");
}

#[test]
fn tables_end_at_a_blank_line_or_a_line_without_a_pipe() {
    assert_eq!(blocks_desc("| a |\n|---|\n| 1 |\n\n| 2 |"), "<table l 2x1>a|1<p>| 2 |");
    assert_eq!(blocks_desc("| a |\n|---|\n| 1 |\nafter"), "<table l 2x1>a|1<p>after");
    assert_eq!(blocks_desc("| a |\n|---|"), "<table l 1x1>a");
    assert_eq!(blocks_desc("intro\n| a |\n|---|\n| 1 |"), "<p>intro<table l 2x1>a|1");
    assert_eq!(blocks_desc("> q\n| a |\n|---|"), "<quote>q<table l 1x1>a");
    assert_eq!(blocks_desc("| a | b |\n|---|---|\n| 1 | 2 |\n| 3 | 4 |\n# Next"), "<table ll 3x2>a|b|1|2|3|4<h1>Next");
}

#[test]
fn pipes_without_a_matching_delimiter_row_are_text() {
    assert_eq!(blocks_desc("| a | b |"), "<p>| a | b |");
    assert_eq!(blocks_desc("| a | b |\n|---|\n"), "<p>| a | b |\n|---|");
    assert_eq!(blocks_desc("| a | b |\n| --- | x |"), "<p>| a | b |\n| --- | x |");
    assert_eq!(blocks_desc("| a |\n|:|"), "<p>| a |\n|:|");
    assert_eq!(blocks_desc("a | b\n---"), "<p>a | b<hr>");
    assert_eq!(blocks_desc("| a | b |\n\n|---|---|"), "<p>| a | b |<p>|---|---|");
}

#[test]
fn a_full_reply_mixes_every_block() {
    let reply =
        concat!("# Summary\n",
        "I changed **two** files:\n",
        "\n",
        "1. `core/a.c`\n",
        "   - [x] parse\n",
        "   - [ ] free\n",
        "2. `core/b.c`\n",
        "\n",
        "> Note: run the tests\n",
        "\n",
        "| File | Lines |\n",
        "|:-----|------:|\n",
        "| a.c | 12 |\n",
        "\n",
        "```diff\n",
        "-old\n",
        "+new\n",
        "```\n",
        "***\n",
        "Done.");
    assert_eq!(blocks_desc(reply),
                    concat!("<h1>Summary<p>I changed **two** files:<li0 1.>`core/a.c`<li1 ",
        "\u{2022}",
        " [x]>parse<li1 ",
        "\u{2022}",
        " [ ]>free<li0 2.>`core/b.c`",
        "<quote>Note: run the tests<table lr 2x2>File|Lines|a.c|12<code diff>-old\n+new<hr><p>Done."));
}

// MARK: - Inline

#[test]
fn plain_text_is_one_span_without_a_url() {
    let s = md_inline("just words");
    assert_eq!(s.len(), 1);
    assert_eq!(s[0].flags, 0);
    assert_eq!(s[0].text, "just words");
    assert!(s[0].url.is_none());
    assert!(md_inline("").is_empty());
    // NULL text has no counterpart: md_inline takes &str.
}

#[test]
fn newlines_stay_in_the_text() {
    assert_eq!(spans_desc("a\nb\n**c\nd**"), "[:a\nb\n][B:c\nd]");
}

#[test]
fn code_spans_take_matching_backtick_runs() {
    assert_eq!(spans_desc("`x`"), "[C:x]");
    assert_eq!(spans_desc("``a ` b``"), "[C:a ` b]");
    assert_eq!(spans_desc("`` `ticks` ``"), "[C:`ticks`]");
    assert_eq!(spans_desc("` x`"), "[C: x]");
    assert_eq!(spans_desc("`**not bold** &amp; [no](https://x.y)`"), "[C:**not bold** &amp; [no](https://x.y)]");
    assert_eq!(spans_desc("a `b` c `d`"), "[:a ][C:b][: c ][C:d]");
}

#[test]
fn unclosed_backticks_are_literal() {
    assert_eq!(spans_desc("`open"), "[:`open]");
    assert_eq!(spans_desc("``a`"), "[:``a`]");
    assert_eq!(spans_desc("a ``` b"), "[:a ``` b]");
    assert_eq!(spans_desc("``"), "[:``]");
}

#[test]
fn bold_italic_and_strike_markers() {
    assert_eq!(spans_desc("**b** __b__ *i* _i_ ~~s~~"), "[B:b][: ][B:b][: ][I:i][: ][I:i][: ][S:s]");
    assert_eq!(spans_desc("**bold *it* x**"), "[B:bold ][BI:it][B: x]");
    assert_eq!(spans_desc("~~**gone**~~"), "[BS:gone]");
    assert_eq!(spans_desc("_**both**_"), "[BI:both]");
}

#[test]
fn tripled_markers_are_bold_and_italic() {
    assert_eq!(spans_desc("***bi***"), "[BI:bi]");
    assert_eq!(spans_desc("a ___bi___ b"), "[:a ][BI:bi][: b]");
    assert_eq!(spans_desc("a___b___c"), "[:a___b___c]");
    assert_eq!(spans_desc("***open"), "[:***open]");
    assert_eq!(spans_desc("___"), "[:___]");
    assert_eq!(spans_desc("___ spaced___"), "[B:_ spaced][:_]");
    assert_eq!(spans_desc("_prefix___tail___"), "[I:prefix][:__tail___]");
    assert_eq!(spans_desc("word***emphasis***"), "[:word][BI:emphasis]");
}

#[test]
fn italics_step_over_bold_inside_them() {
    assert_eq!(spans_desc("*a **b** c*"), "[I:a ][BI:b][I: c]");
    assert_eq!(spans_desc("_a __b__ c_"), "[I:a ][BI:b][I: c]");
    assert_eq!(spans_desc("*a **b***"), "[I:a ][BI:b]");
    // A doubled marker that closes nothing is still the italic's end.
    assert_eq!(spans_desc("*a**"), "[I:a][:*]");
}

#[test]
fn emphasis_needs_text_hugging_its_markers() {
    assert_eq!(spans_desc("2 * 3 * 4"), "[:2 * 3 * 4]");
    assert_eq!(spans_desc("* not*"), "[:* not*]");
    assert_eq!(spans_desc("*not *"), "[:*not *]");
    assert_eq!(spans_desc("** no**"), "[:** no**]");
    assert_eq!(spans_desc("~~ no~~"), "[:~~ no~~]");
    assert_eq!(spans_desc("~one~"), "[:~one~]");
    assert_eq!(spans_desc("**"), "[:**]");
    assert_eq!(spans_desc("*"), "[:*]");
    assert_eq!(spans_desc("~~~~"), "[:~~~~]");
}

#[test]
fn unclosed_emphasis_is_literal() {
    assert_eq!(spans_desc("**open"), "[:**open]");
    assert_eq!(spans_desc("*open"), "[:*open]");
    assert_eq!(spans_desc("~~open"), "[:~~open]");
    assert_eq!(spans_desc("__open"), "[:__open]");
}

#[test]
fn intraword_underscores_are_literal() {
    assert_eq!(spans_desc("snake_case_name"), "[:snake_case_name]");
    assert_eq!(spans_desc("a__b__c"), "[:a__b__c]");
    assert_eq!(spans_desc("x_1 and _real_"), "[:x_1 and ][I:real]");
    // Asterisks still work inside words.
    assert_eq!(spans_desc("un*frigging*believable"), "[:un][I:frigging][:believable]");
}

#[test]
fn backslash_escapes_drop_the_backslash() {
    assert_eq!(spans_desc("\\*not\\*"), "[:*not*]");
    assert_eq!(spans_desc("\\- item \\+ item 1\\. item 2\\) item"), "[:- item + item 1. item 2) item]");
    assert_eq!(spans_desc("\\`x\\` \\[a\\](b) \\_ \\# \\~ \\! \\| \\< \\> \\( \\)"), "[:`x` [a](b) _ # ~ ! | < > ( )]");
    assert_eq!(spans_desc("\\\\"), "[:\\]");
    assert_eq!(spans_desc("\\a \\n"), "[:\\a \\n]");
    assert_eq!(spans_desc("end\\"), "[:end\\]");
    assert_eq!(spans_desc("*a\\*b*"), "[I:a*b]");
    assert_eq!(spans_desc("**a\\**b**"), "[B:a**b]");
}

#[test]
fn links_carry_their_url_on_every_label_span() {
    assert_eq!(spans_desc("[text](https://a.example/x)"), "[L:text@https://a.example/x]");
    assert_eq!(spans_desc("[rel](docs/readme.md)"), "[L:rel@docs/readme.md]");
    assert_eq!(spans_desc("[a **b** c](u)"), "[L:a @u][BL:b@u][L: c@u]");
    assert_eq!(spans_desc("[`code`](u)"), "[CL:code@u]");
    assert_eq!(spans_desc("**[bold link](u)**"), "[BL:bold link@u]");
    assert_eq!(spans_desc("[t](https://a.example \"Title\")"), "[L:t@https://a.example]");
    assert_eq!(spans_desc("[a [b] c](u)"), "[L:a [b] c@u]");
    assert_eq!(spans_desc("go [here](u) now"), "[:go ][L:here@u][: now]");
}

#[test]
fn link_urls_keep_balanced_parentheses() {
    assert_eq!(spans_desc("[w](https://en.wikipedia.org/wiki/A_(b))"), "[L:w@https://en.wikipedia.org/wiki/A_(b)]");
    assert_eq!(spans_desc("([w](u)) x"), "[:(][L:w@u][:) x]");
    assert_eq!(spans_desc("[w](u(v)"), "[:[w](u(v)]");
}

#[test]
fn links_with_an_empty_label_show_their_url() {
    assert_eq!(spans_desc("see [](https://a.example) now"), "[:see ][L:https://a.example@https://a.example][: now]");
    assert_eq!(spans_desc("[]()"), "");
}

#[test]
fn adjacent_links_stay_separate_spans() {
    assert_eq!(spans_desc("[a](u)[b](u)"), "[L:a@u][L:b@u]");
    assert_eq!(spans_desc("[a](u) [b](v)"), "[L:a@u][: ][L:b@v]");
}

#[test]
fn brackets_that_are_not_links_are_literal() {
    assert_eq!(spans_desc("[just brackets]"), "[:[just brackets]]");
    assert_eq!(spans_desc("[text] (u)"), "[:[text] (u)]");
    assert_eq!(spans_desc("[text](unclosed"), "[:[text](unclosed]");
    assert_eq!(spans_desc("[open"), "[:[open]");
    assert_eq!(spans_desc("a]b(c)"), "[:a]b(c)]");
    assert_eq!(spans_desc("arr[0](x)"), "[:arr][L:0@x]");
}

#[test]
fn images_show_their_alt_text_as_a_link() {
    assert_eq!(spans_desc("![diagram](https://x.example/d.png)"), "[LP:diagram@https://x.example/d.png]");
    assert_eq!(spans_desc("Wow! [x](u)"), "[:Wow! ][L:x@u]");
    assert_eq!(spans_desc("!["), "[:[]");
    assert_eq!(spans_desc("!"), "[:!]");
}

#[test]
fn angle_autolinks() {
    assert_eq!(spans_desc("<https://a.example/p?q=1>"), "[L:https://a.example/p?q=1@https://a.example/p?q=1]");
    assert_eq!(spans_desc("see <http://x.y>."), "[:see ][L:http://x.y@http://x.y][:.]");
    assert_eq!(spans_desc("<notaurl>"), "[:<notaurl>]");
    assert_eq!(spans_desc("<ftp://x.y>"), "[:<ftp://x.y>]");
    assert_eq!(spans_desc("<https://open"), "[:<][L:https://open@https://open]");
}

#[test]
fn bare_urls_drop_trailing_punctuation() {
    assert_eq!(spans_desc("https://a.example/x"), "[L:https://a.example/x@https://a.example/x]");
    assert_eq!(spans_desc("See https://a.example/x."), "[:See ][L:https://a.example/x@https://a.example/x][:.]");
    assert_eq!(spans_desc("http://a.b/c?!,;:"), "[L:http://a.b/c@http://a.b/c][:?!,;:]");
    assert_eq!(spans_desc("(https://a.b/c)"), "[:(][L:https://a.b/c@https://a.b/c][:)]");
    assert_eq!(spans_desc("\"https://a.b\""), "[:\"][L:https://a.b@https://a.b][:\"]");
    assert_eq!(spans_desc("https://a.b/c d"), "[L:https://a.b/c@https://a.b/c][: d]");
    assert_eq!(spans_desc("https://a.b/q?x=1&y=2#frag"), "[L:https://a.b/q?x=1&y=2#frag@https://a.b/q?x=1&y=2#frag]");
    assert_eq!(spans_desc("**https://a.b**"), "[BL:https://a.b@https://a.b]");
}

#[test]
fn url_schemes_inside_words_are_not_links() {
    assert_eq!(spans_desc("xhttps://a.b"), "[:xhttps://a.b]");
    assert_eq!(spans_desc("ftp://a.b"), "[:ftp://a.b]");
    assert_eq!(spans_desc("https:/a.b"), "[:https:/a.b]");
    assert_eq!(spans_desc("-https://a.b"), "[:-][L:https://a.b@https://a.b]");
}

#[test]
fn html_entities_are_decoded() {
    assert_eq!(spans_desc("&amp; &lt; &gt; &quot; &#39; &apos; &nbsp;"), "[:& < > \" ' ' \u{a0}]");
    assert_eq!(spans_desc("&unknown; & &amp &#40;"), "[:&unknown; & &amp &#40;]");
    assert_eq!(spans_desc("&amp;lt;"), "[:&lt;]");
    assert_eq!(spans_desc("**&lt;tag&gt;**"), "[B:<tag>]");
    assert_eq!(spans_desc("&"), "[:&]");
}

#[test]
fn spans_with_the_same_style_merge() {
    let s = md_inline("a &amp; b \\* c [x");
    assert_eq!(s.len(), 1);
    assert_eq!(s[0].text, "a & b * c [x");
    assert_eq!(spans_desc("**a****b**"), "[B:ab]");
    assert_eq!(spans_desc("*a**b*"), "[I:ab]");
    assert_eq!(spans_desc("**a** **b**"), "[B:a][: ][B:b]");
}

#[test]
fn link_addresses_take_angle_brackets_and_titles() {
    assert_eq!(spans_desc("[shot](<https://x.example/files/ab/my shot.png>)"), "[L:shot@https://x.example/files/ab/my shot.png]");
    assert_eq!(spans_desc("[shot](<https://x.example/a.png> \"A title\")"), "[L:shot@https://x.example/a.png]");
    assert_eq!(spans_desc("[shot](https://x.example/a.png \"A title\")"), "[L:shot@https://x.example/a.png]");
    assert_eq!(spans_desc("[shot]( https://x.example/a.png )"), "[L:shot@https://x.example/a.png]");
    assert_eq!(spans_desc("[](<https://x.example/a.png>)"), "[L:https://x.example/a.png@https://x.example/a.png]");
    // In angle brackets a parenthesis needs no partner.
    assert_eq!(spans_desc("[shot](<https://x.example/a).png>) after"), "[L:shot@https://x.example/a).png][: after]");
    // A `>` further on that no title or parenthesis follows closes nothing: the link ends at the first parenthesis.
    assert_eq!(spans_desc("[x](<oops) and 5 > 3)"), "[L:x@<oops][: and 5 > 3)]");
}

#[test]
fn images_are_links_marked_as_pictures() {
    assert_eq!(spans_desc("see ![the **chart**](https://x.example/c) now"),
                    "[:see ][LP:the @https://x.example/c][BLP:chart@https://x.example/c][: now]");
    assert_eq!(spans_desc("![](https://x.example/c.png)"), "[LP:https://x.example/c.png@https://x.example/c.png]");
    assert_eq!(spans_desc("[a link](https://x.example/c.png)"), "[L:a link@https://x.example/c.png]");
    // A picture inside a link opens the link, as a badge does, and keeps its own address to show.
    assert_eq!(spans_desc("[![badge](https://x.example/b.png) status](https://x.example/page)"),
                    "[LP:badge@https://x.example/page!https://x.example/b.png][L: status@https://x.example/page]");
    assert_eq!(spans_desc("[https://a.example](https://b.example)"), "[L:https://a.example@https://b.example]");
    assert_eq!(spans_desc("![a [b](https://x.example/inner)](https://x.example/outer.png)"),
                    "[LP:a @https://x.example/outer.png][LP:b@https://x.example/outer.png]");
}

#[test]
fn a_block_lists_the_pictures_it_links_to() {
    assert_eq!(images_desc("Before ![the **chart**](https://x.example/render?id=4) and [shot](<https://x.example/files/ab/my%20shot.png>)."),
                    "the chart@https://x.example/render?id=4\nshot@https://x.example/files/ab/my%20shot.png\n");
    assert_eq!(images_desc("Bare https://x.example/a.PNG, and <https://x.example/b.jpg>"),
                    "https://x.example/a.PNG@https://x.example/a.PNG\nhttps://x.example/b.jpg@https://x.example/b.jpg\n");
    assert_eq!(images_desc("- item ![one](https://x.example/1.png)\n\n> quoted [two](https://x.example/2.gif)\n\n## Title [three](https://x.example/3.webp)"),
                    "one@https://x.example/1.png\ntwo@https://x.example/2.gif\nthree@https://x.example/3.webp\n");
    assert_eq!(images_desc("| Name | Shot |\n| --- | --- |\n| a | ![a](https://x.example/a.png) |"), "a@https://x.example/a.png\n");
    // Each address once in a block, whatever its label.
    assert_eq!(images_desc("![a](https://x.example/a.png) again [a](https://x.example/a.png)"), "a@https://x.example/a.png\n");
    assert_eq!(images_desc("[![badge](https://x.example/b.png)](https://x.example/page)"), "badge@https://x.example/b.png\n");
}

#[test]
fn a_block_lists_the_videos_it_links_to() {
    assert_eq!(images_desc("Here is the video (3 min): https://x.example/session-files/ab/run.mp4"),
                    "https://x.example/session-files/ab/run.mp4@https://x.example/session-files/ab/run.mp4\n");
    assert_eq!(images_desc("[the run](https://x.example/run.webm) and ![shot](https://x.example/a.png)"),
                    "the run@https://x.example/run.webm\nshot@https://x.example/a.png\n");
    assert_eq!(images_desc("[plain](http://x.example/run.mp4) `https://x.example/run.mp4`"), "");
}

#[test]
fn other_links_and_code_show_no_picture() {
    assert_eq!(images_desc("A [report](https://x.example/report.pdf), https://x.example/page and [docs](https://x.example/a.png/readme)."), "");
    assert_eq!(images_desc("![plain](http://x.example/a.png) ![local](shots/a.png) ![auth](https://user@x.example/a.png)"), "");
    assert_eq!(images_desc("[spaced](<https://x.example/my shot.png>)"), "");
    assert_eq!(images_desc("```\n![a](https://x.example/a.png)\n```"), "");
    assert_eq!(images_desc("`![a](https://x.example/a.png)`"), "");
    assert_eq!(images_desc("---"), "");
}

#[test]
fn md_plain_strips_every_marker() {
    assert_eq!(md_plain("# not a block"), "# not a block");
    assert_eq!(md_plain("**b** *i* ~~s~~ `c` [l](u) ![img](u) <https://x.y> &amp;"), "b i s c l img https://x.y &");
    assert_eq!(md_plain("snake_case \\*lit\\*"), "snake_case *lit*");
    assert_eq!(md_plain("line\nbreak"), "line\nbreak");
    assert_eq!(md_plain(""), "");
}

#[test]
fn visible_markdown_preserves_rendered_body() {
    assert_eq!(visible_markdown("  \n\t"), "");
    assert_eq!(visible_markdown("Before<!-- hidden --> after\n<badge>\nTail"), "Before after\nTail");
    assert_eq!(visible_markdown("Before<!-- unfinished"), "Before");
    assert_eq!(visible_markdown("<details>\n<summary>Title</summary>\n  Review text  \n</details>"), "Review text");
    assert_eq!(visible_markdown("```html\n<code>\n```"), "```html\n<code>\n```");
    assert_eq!(visible_markdown("```html\n<code>\n```\n<footer>\nText"), "```html\n<code>\n```\nText");
}


// MARK: - From tests/core_tests.c

#[test]
fn markdown_blocks() {
    let b = md_parse("## Plan\nFirst **line**\nsame paragraph\n\n- one\n  wrapped\n2. two\n\n```swift\nlet x = 1\n\n```\n> quoted\n---\ntail");
    assert_eq!(b.len(), 8);
    assert!(b[0].kind == MdBlockKind::Heading && b[0].level == 2);
    assert_eq!(b[0].text.as_deref(), Some("Plan"));
    assert_eq!(b[1].kind, MdBlockKind::Paragraph);
    assert_eq!(b[1].text.as_deref(), Some("First **line**\nsame paragraph"));
    assert!(b[2].kind == MdBlockKind::Bullet && b[2].indent == 0);
    assert_eq!(b[2].marker.as_deref(), Some("\u{2022}"));
    assert_eq!(b[2].text.as_deref(), Some("one\nwrapped"));
    assert_eq!(b[3].kind, MdBlockKind::Bullet);
    assert_eq!(b[3].marker.as_deref(), Some("2."));
    assert_eq!(b[3].text.as_deref(), Some("two"));
    assert_eq!(b[4].kind, MdBlockKind::Code);
    assert_eq!(b[4].language.as_deref(), Some("swift"));
    assert_eq!(b[4].text.as_deref(), Some("let x = 1\n"));
    assert_eq!(b[5].kind, MdBlockKind::Quote);
    assert_eq!(b[5].text.as_deref(), Some("quoted"));
    assert_eq!(b[6].kind, MdBlockKind::Rule);
    assert_eq!(b[7].kind, MdBlockKind::Paragraph);
    assert_eq!(b[7].text.as_deref(), Some("tail"));
    let b = md_parse("```\nunterminated");
    assert!(b.len() == 1 && b[0].kind == MdBlockKind::Code && b[0].language.is_none());
    assert_eq!(b[0].text.as_deref(), Some("unterminated"));
    let b = md_parse("#hashtag");
    assert!(b.len() == 1 && b[0].kind == MdBlockKind::Paragraph);
    assert_eq!(b[0].text.as_deref(), Some("#hashtag"));
    let spans = md_inline("Use `x_y` and **bold** with [a link](https://example.com/p) and snake_case_name");
    assert_eq!(spans.len(), 7);
    assert_eq!(spans[0].text, "Use ");
    assert_eq!(spans[1].flags, SPAN_CODE);
    assert_eq!(spans[1].text, "x_y");
    assert_eq!(spans[3].flags, SPAN_BOLD);
    assert_eq!(spans[3].text, "bold");
    assert!(spans[5].flags & SPAN_LINK != 0);
    assert_eq!(spans[5].url.as_deref(), Some("https://example.com/p"));
    assert_eq!(md_plain("**a** _b_ `c`"), "a b c");
    // Tables, task lists, strikethrough, images and entities.
    let b = md_parse("| Name | Count |\n|:-----|------:|\n| a \\| b | 1 |\n| c |\n\n- [ ] todo\n- [x] done\n* [X] also");
    assert_eq!(b.len(), 4);
    assert!(b[0].kind == MdBlockKind::Table && b[0].rows == 3 && b[0].cols == 2);
    assert_eq!(b[0].aligns, "lr");
    assert_eq!(b[0].cells, ["Name", "Count", "a | b", "1", "c", ""]);
    assert_eq!(md_table_source(&b[0]), "| Name | Count |\n| --- | ---: |\n| a \\| b | 1 |\n| c |  |");
    assert!(b[1].kind == MdBlockKind::Bullet && b[1].task == 1);
    assert_eq!(b[1].text.as_deref(), Some("todo"));
    assert_eq!(b[2].task, 2);
    assert_eq!(b[2].text.as_deref(), Some("done"));
    assert_eq!(b[3].task, 2);
    assert_eq!(b[3].text.as_deref(), Some("also"));
    let b = md_parse("a | b\nnot a table");
    assert!(b.len() == 1 && b[0].kind == MdBlockKind::Paragraph);
    let spans = md_inline("~~gone~~ &amp; ![pic](https://x.example/p.png) 5 &lt; 6");
    assert_eq!(spans.len(), 4);
    assert_eq!(spans[0].flags, SPAN_STRIKE);
    assert_eq!(spans[0].text, "gone");
    assert_eq!(spans[1].text, " & ");
    assert!(spans[2].flags & SPAN_LINK != 0);
    assert_eq!(spans[2].text, "pic");
    assert_eq!(spans[2].url.as_deref(), Some("https://x.example/p.png"));
    assert_eq!(spans[3].text, " 5 < 6");
}