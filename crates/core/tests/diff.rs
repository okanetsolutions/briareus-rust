//! Port of tests/core_diff_tests.c.

use briareus_core::diff::{DiffKind, diff_parse};

/// Lines written out one per row as "kind old new text", kinds as @ + - = \.
fn diff_desc(patch: &str) -> String {
    let mut s = String::new();
    for l in diff_parse(patch) {
        let kind = match l.kind {
            DiffKind::Hunk => '@',
            DiffKind::Added => '+',
            DiffKind::Removed => '-',
            DiffKind::Context => '=',
            DiffKind::Note => '\\',
        };
        s.push_str(&format!("{kind} {} {} {}\n", l.old_line, l.new_line, l.text));
    }
    s
}

#[test]
fn null_and_empty_patches_have_no_lines() {
    // A NULL patch has no counterpart: the parser takes &str.
    assert!(diff_parse("").is_empty());
}

#[test]
fn a_lone_newline_is_one_empty_context_line() {
    assert_eq!(diff_desc("\n"), "= 0 0 \n");
}

#[test]
fn counts_in_hunk_headers_are_optional() {
    assert_eq!(diff_desc("@@ -5 +7 @@\n a\n-b\n+c"), "@ 0 0 @@ -5 +7 @@\n= 5 7 a\n- 6 0 b\n+ 0 8 c\n");
    assert_eq!(diff_desc("@@ -5,2 +7 @@\n a"), "@ 0 0 @@ -5,2 +7 @@\n= 5 7 a\n");
    assert_eq!(diff_desc("@@ -5 +7,3 @@\n a"), "@ 0 0 @@ -5 +7,3 @@\n= 5 7 a\n");
    // Without the closing @@ the numbers still read.
    assert_eq!(diff_desc("@@ -3 +4\n a"), "@ 0 0 @@ -3 +4\n= 3 4 a\n");
}

#[test]
fn hunk_text_keeps_the_whole_header_with_its_context() {
    let lines = diff_parse("@@ -1,2 +1,2 @@ static int main(void) {\n x");
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0].kind, DiffKind::Hunk);
    assert_eq!(lines[0].text, "@@ -1,2 +1,2 @@ static int main(void) {");
    assert_eq!(lines[0].old_line, 0);
    assert_eq!(lines[0].new_line, 0);
}

#[test]
fn added_removed_and_context_lines_count_their_own_sides() {
    assert_eq!(
        diff_desc("@@ -10,4 +20,5 @@\n keep\n-gone1\n-gone2\n+new1\n+new2\n+new3\n keep2\n-last"),
        "@ 0 0 @@ -10,4 +20,5 @@\n= 10 20 keep\n- 11 0 gone1\n- 12 0 gone2\n+ 0 21 new1\n+ 0 22 new2\n+ 0 23 new3\n= 13 24 keep2\n- 14 0 last\n"
    );
}

#[test]
fn each_hunk_restarts_the_numbering() {
    assert_eq!(
        diff_desc("@@ -1,2 +1,2 @@\n-a\n+b\n c\n@@ -50,1 +60,2 @@\n x\n+y\n@@ -100 +101 @@\n-z"),
        concat!(
            "@ 0 0 @@ -1,2 +1,2 @@\n- 1 0 a\n+ 0 1 b\n= 2 2 c\n",
            "@ 0 0 @@ -50,1 +60,2 @@\n= 50 60 x\n+ 0 61 y\n",
            "@ 0 0 @@ -100 +101 @@\n- 100 0 z\n"
        )
    );
}

#[test]
fn new_and_deleted_files_number_from_their_single_side() {
    assert_eq!(diff_desc("@@ -0,0 +1,3 @@\n+one\n+two\n+three\n"), "@ 0 0 @@ -0,0 +1,3 @@\n+ 0 1 one\n+ 0 2 two\n+ 0 3 three\n");
    assert_eq!(diff_desc("@@ -1,2 +0,0 @@\n-one\n-two\n"), "@ 0 0 @@ -1,2 +0,0 @@\n- 1 0 one\n- 2 0 two\n");
}

#[test]
fn no_newline_notes_take_no_line_number() {
    assert_eq!(
        diff_desc("@@ -1 +1 @@\n-old\n\\ No newline at end of file\n+new\n\\ No newline at end of file\n"),
        "@ 0 0 @@ -1 +1 @@\n- 1 0 old\n\\ 0 0 No newline at end of file\n+ 0 1 new\n\\ 0 0 No newline at end of file\n"
    );
    assert_eq!(diff_desc("@@ -1 +1 @@\n\\No space\n\\   many\n\\"), "@ 0 0 @@ -1 +1 @@\n\\ 0 0 No space\n\\ 0 0 many\n\\ 0 0 \n");
    // A note between context lines leaves the count running.
    assert_eq!(diff_desc("@@ -7 +7 @@\n a\n\\ note\n b"), "@ 0 0 @@ -7 +7 @@\n= 7 7 a\n\\ 0 0 note\n= 8 8 b\n");
}

#[test]
fn line_text_drops_only_the_first_column() {
    assert_eq!(
        diff_desc("@@ -1 +1 @@\n+  indented\n-\t tab\n   two spaces\n+\n-\n \n++x\n--y"),
        "@ 0 0 @@ -1 +1 @@\n+ 0 1   indented\n- 1 0 \t tab\n= 2 2   two spaces\n+ 0 3 \n- 3 0 \n= 4 4 \n+ 0 5 +x\n- 5 0 -y\n"
    );
}

#[test]
fn empty_lines_inside_a_hunk_are_context() {
    assert_eq!(diff_desc("@@ -1,3 +1,3 @@\n a\n\n b"), "@ 0 0 @@ -1,3 +1,3 @@\n= 1 1 a\n= 2 2 \n= 3 3 b\n");
}

#[test]
fn only_one_final_newline_is_dropped() {
    assert_eq!(diff_desc("@@ -1 +1 @@\n a\n"), "@ 0 0 @@ -1 +1 @@\n= 1 1 a\n");
    assert_eq!(diff_desc("@@ -1 +1 @@\n a\n\n"), "@ 0 0 @@ -1 +1 @@\n= 1 1 a\n= 2 2 \n");
    assert_eq!(diff_desc("@@ -1 +1 @@\n a"), "@ 0 0 @@ -1 +1 @@\n= 1 1 a\n");
}

#[test]
fn crlf_and_lone_cr_end_lines_like_lf() {
    assert_eq!(diff_desc("@@ -1,2 +1,2 @@\r\n a\r\n-b\r\n+c\r\n"), "@ 0 0 @@ -1,2 +1,2 @@\n= 1 1 a\n- 2 0 b\n+ 0 2 c\n");
    assert_eq!(diff_desc("@@ -1 +1 @@\r-b\r+c\r"), "@ 0 0 @@ -1 +1 @@\n- 1 0 b\n+ 0 1 c\n");
    // CR LF is one break, LF CR is two.
    assert_eq!(diff_desc("@@ -1 +1 @@\n a\n\r b"), "@ 0 0 @@ -1 +1 @@\n= 1 1 a\n= 2 2 \n= 3 3 b\n");
    let lines = diff_parse("+x\r\n");
    assert_eq!(lines.len(), 1);
    assert!(!lines[0].text.contains('\r'));
}

#[test]
fn malformed_hunk_headers_keep_the_running_numbers() {
    assert_eq!(diff_desc("@@ -3 +4 @@\n a\n@@ bogus @@\n b"), "@ 0 0 @@ -3 +4 @@\n= 3 4 a\n@ 0 0 @@ bogus @@\n= 4 5 b\n");
    assert_eq!(diff_desc("@@ -3 +4 @@\n a\n@@ -x +1 @@\n b"), "@ 0 0 @@ -3 +4 @@\n= 3 4 a\n@ 0 0 @@ -x +1 @@\n= 4 5 b\n");
    assert_eq!(diff_desc("@@ -3 +4 @@\n a\n@@ -1 +y @@\n b"), "@ 0 0 @@ -3 +4 @@\n= 3 4 a\n@ 0 0 @@ -1 +y @@\n= 4 5 b\n");
    assert_eq!(diff_desc("@@ -3 +4 @@\n a\n@@ -1;2 +1 @@\n b"), "@ 0 0 @@ -3 +4 @@\n= 3 4 a\n@ 0 0 @@ -1;2 +1 @@\n= 4 5 b\n");
    assert_eq!(diff_desc("@@ -3 +4 @@\n a\n@@ +1 -1 @@\n b"), "@ 0 0 @@ -3 +4 @@\n= 3 4 a\n@ 0 0 @@ +1 -1 @@\n= 4 5 b\n");
    assert_eq!(diff_desc("@@ -3 +4 @@\n a\n@@\n b"), "@ 0 0 @@ -3 +4 @@\n= 3 4 a\n@ 0 0 @@\n= 4 5 b\n");
    assert_eq!(diff_desc("@@ -3 +4 @@\n a\n@@ -9\n b"), "@ 0 0 @@ -3 +4 @@\n= 3 4 a\n@ 0 0 @@ -9\n= 4 5 b\n");
}

#[test]
fn ids_follow_the_line_order() {
    let lines = diff_parse("@@ -1 +1 @@\n a\n\\ note\n-b\n+c\n@@ -9 +9 @@\n d");
    assert_eq!(lines.len(), 7);
    for (i, l) in lines.iter().enumerate() {
        assert_eq!(l.id, i as i32);
    }
}

#[test]
fn long_patches_keep_every_line() {
    let mut patch = String::from("@@ -1,300 +1,300 @@\n");
    for i in 0..300 {
        let c = match i % 3 {
            0 => ' ',
            1 => '-',
            _ => '+',
        };
        patch.push_str(&format!("{c}{i}\n"));
    }
    let lines = diff_parse(&patch);
    assert_eq!(lines.len(), 301);
    assert_eq!(lines[300].id, 300);
    assert_eq!(lines[300].kind, DiffKind::Added);
    assert_eq!(lines[300].text, "299");
    assert_eq!(lines[300].new_line, 200);
    assert_eq!(lines[298].kind, DiffKind::Context);
    assert_eq!(lines[298].old_line, 199);
    assert_eq!(lines[298].new_line, 199);
    assert_eq!(lines[299].kind, DiffKind::Removed);
    assert_eq!(lines[299].old_line, 200);
}

// MARK: - From tests/core_tests.c

#[test]
fn diff_lines_are_numbered_from_hunk_headers() {
    let lines = diff_parse("@@ -10,3 +10,4 @@ func a()\n one\n-two\n+2\n+3\n\n\\ No newline at end of file\n@@ -40 +41 @@\n-x\r\n+y\n");
    assert_eq!(lines.len(), 10);
    use DiffKind::*;
    let kinds = [Hunk, Context, Removed, Added, Added, Context, Note, Hunk, Removed, Added];
    let olds = [0, 10, 11, 0, 0, 12, 0, 0, 40, 0];
    let news = [0, 10, 0, 11, 12, 13, 0, 0, 0, 41];
    for i in 0..10 {
        assert_eq!(lines[i].kind, kinds[i], "{i}");
        assert_eq!(lines[i].old_line, olds[i], "{i}");
        assert_eq!(lines[i].new_line, news[i], "{i}");
    }
    assert_eq!(lines[2].text, "two");
    assert_eq!(lines[6].text, "No newline at end of file");
    assert_eq!(lines[8].text, "x");
    assert!(diff_parse("").is_empty());
}