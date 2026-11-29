//! The Database tab's SQL over SSH (tests/app_sql_tests.c): mysql --batch output split into cells, and the quoting
//! around names and logins.

use crate::project::db::ssh_query::{SqlLogin, sh_quote, sql_ident, sql_table_parse, ssh_query_remote_command};

#[test]
fn batch_output_splits_into_header_and_rows() {
    let t = sql_table_parse("id\tname\tnote\n1\tAda\tNULL\n2\tGrace\ta\\tb\\nc \\\\ d\n");
    assert_eq!(t.cols, 3);
    assert_eq!(t.rows, 3);
    assert_eq!(t.cell(0, 1), "name");
    assert_eq!(t.cell(1, 2), "NULL");
    assert_eq!(t.cell(2, 1), "Grace");
    assert_eq!(t.cell(2, 2), "a\tb\nc \\ d");
}

#[test]
fn one_column_keeps_empty_values_and_crlf() {
    let t = sql_table_parse("Database\r\ninformation_schema\r\n\r\nshop\r\n");
    assert_eq!(t.cols, 1);
    assert_eq!(t.rows, 4);
    assert_eq!(t.cell(1, 0), "information_schema");
    assert_eq!(t.cell(2, 0), "");
    assert_eq!(t.cell(3, 0), "shop");
}

#[test]
fn short_rows_are_padded_and_empty_output_has_no_rows() {
    let t = sql_table_parse("a\tb\tc\n1\n");
    assert_eq!(t.rows, 2);
    assert_eq!(t.cell(1, 0), "1");
    assert_eq!(t.cell(1, 2), "");
    let t = sql_table_parse("");
    assert_eq!(t.rows, 0);
}

#[test]
fn names_and_logins_are_quoted() {
    assert_eq!(sql_ident("my`table"), "`my``table`");
    assert_eq!(sh_quote("it's"), "'it'\"'\"'s'");
    let login = SqlLogin { host: Some(String::new()), port: 0, user: Some("o'neil".into()), password: Some("secret".into()) };
    let cmd = ssh_query_remote_command(&login);
    assert!(cmd.contains("-h '127.0.0.1' -P 3306 -u 'o'\"'\"'neil'"), "{cmd}");
    // No backslash, which Git's msys ssh.exe would read its own way.
    assert!(!cmd.contains('\\'));
    // The password goes in through standard input, never on the command line.
    assert!(!cmd.contains("secret"));
}
