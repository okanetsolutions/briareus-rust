//! Port of tests/core_sftp_tests.c: the long listing, quoting paths for sftp's command line, and remote path
//! arithmetic.

use briareus_core::sftp::*;

#[test]
fn sftp_parses_a_long_listing() {
    let e = sftp_parse_entry("drwxr-xr-x    2 root     root         4096 Jan  1 12:00 www").unwrap();
    assert_eq!(e.name, "www");
    assert!(e.dir && !e.link);
    assert_eq!(e.size, 4096);
    assert_eq!(e.when, "Jan 1 12:00");
    assert_eq!(e.perms, "drwxr-xr-x");
    // Names keep their spaces; OpenSSH's own server writes "?" for the link count on Windows; a carriage return goes.
    let e = sftp_parse_entry("-rw-r--r--    ? nadin    197609          3 Oct  1 19:34 a  b.txt\r").unwrap();
    assert_eq!(e.name, "a  b.txt");
    assert!(!e.dir);
    assert_eq!(e.size, 3);
    let e = sftp_parse_entry("-rw-------    1 1000     1000     123456789012 Mar 14  2023 big.iso").unwrap();
    assert_eq!(e.size, 123456789012);
    assert_eq!(e.when, "Mar 14 2023");
}

#[test]
fn sftp_reads_links_and_skips_the_dot_entries() {
    let e = sftp_parse_entry("lrwxrwxrwx    1 root     root            7 Jan  1 12:00 bin -> usr/bin").unwrap();
    assert_eq!(e.name, "bin");
    assert!(e.link && !e.dir);
    assert!(sftp_parse_entry("drwxr-xr-x    2 root     root         4096 Jan  1 12:00 .").is_none());
    assert!(sftp_parse_entry("drwxr-xr-x    2 root     root         4096 Jan  1 12:00 ..").is_none());
    // `ls -la /dir/` prints the entries under their full paths.
    assert!(sftp_parse_entry("drwxr-xr-x    ? nadin    197609          0 Aug 23 14:27 /c/Users/.").is_none());
    let e = sftp_parse_entry("lrwxrwxrwx    ? nadin    197609         14 Apr  1  2024 /c/Users/All Users").unwrap();
    assert_eq!(e.name, "All Users");
    assert!(e.link);
    let e = sftp_parse_entry("-rw-r--r--    1 root     root            0 Jan  1 12:00 .bashrc").unwrap();
    assert_eq!(e.name, ".bashrc");
}

#[test]
fn sftp_refuses_lines_that_are_not_entries() {
    assert!(sftp_parse_entry("Can't ls: \"/nope\" not found").is_none());
    assert!(sftp_parse_entry("sftp> ls -la /").is_none());
    assert!(sftp_parse_entry("").is_none());
    // A NULL line has no counterpart: the argument is `&str`.
    assert!(sftp_parse_entry("drwxr-xr-x    2 root     root         4096 Jan  1 12:00").is_none());
    assert!(sftp_parse_entry("drwxr-xr-x    2 root     root         40x6 Jan  1 12:00 a").is_none());
    assert!(sftp_parse_entry("Fetching /a to C:/b").is_none());
}

#[test]
fn sftp_quotes_paths_for_the_command_line() {
    assert_eq!(sftp_quote("/home/me/file.txt").as_deref(), Some("/home/me/file.txt"));
    assert_eq!(sftp_quote("/srv/a b/up[1].txt").as_deref(), Some("/srv/a\\ b/up\\[1\\].txt"));
    assert_eq!(sftp_quote("q\"u'o*te?").as_deref(), Some("q\\\"u\\'o\\*te\\?"));
    assert_eq!(sftp_quote("C:/Users/me/x.zip").as_deref(), Some("C:/Users/me/x.zip"));
    assert_eq!(sftp_quote("~/#notes").as_deref(), Some("\\~/\\#notes"));
    assert_eq!(sftp_quote("back\\slash").as_deref(), Some("back\\\\slash"));
    assert_eq!(sftp_quote("-rf").as_deref(), Some("./-rf"));
    assert_eq!(sftp_quote("/caf\u{e9}").as_deref(), Some("/caf\u{e9}"));
    assert!(sftp_quote("two\nlines").is_none());
    assert!(sftp_quote("").is_none());
}

#[test]
fn sftp_does_path_arithmetic() {
    assert_eq!(sftp_join("/", "etc"), "/etc");
    assert_eq!(sftp_join("/home/me", "a b"), "/home/me/a b");
    assert_eq!(sftp_join("/home/me/", "x"), "/home/me/x");
    assert_eq!(sftp_parent("/home/me").as_deref(), Some("/home"));
    assert_eq!(sftp_parent("/home").as_deref(), Some("/"));
    assert_eq!(sftp_parent("/home/me/").as_deref(), Some("/home"));
    assert!(sftp_parent("/").is_none());
    assert_eq!(sftp_basename("/home/me"), "me");
    assert_eq!(sftp_basename("/"), "/");
    assert!(sftp_path_within("/home/me/x", "/home/me"));
    assert!(sftp_path_within("/home/me", "/home/me"));
    assert!(!sftp_path_within("/home/meow", "/home/me"));
    assert!(sftp_path_within("/etc", "/"));
}

#[test]
fn sftp_formats_sizes() {
    assert_eq!(sftp_format_size(1), "1 byte");
    assert_eq!(sftp_format_size(512), "512 bytes");
    assert_eq!(sftp_format_size(1536), "1.5 KB");
    assert_eq!(sftp_format_size(52428800), "50 MB");
}

#[test]
fn openssh_arguments_share_the_accept_new_host_key_policy() {
    assert_eq!(
        openssh_terminal_args("deploy", "example.test", 2222),
        "-p 2222 -l deploy -o StrictHostKeyChecking=accept-new -- example.test"
    );
    assert_eq!(
        openssh_sftp_args("deploy", "[fe80::1%eth0]", 22),
        "-P 22 -o User=deploy -o ServerAliveInterval=30 -o StrictHostKeyChecking=accept-new -- [fe80::1%eth0]"
    );
    assert_eq!(
        openssh_query_args("domain\\user", "db.example.test", 22),
        "-T -o ServerAliveInterval=30 -o LogLevel=ERROR -p 22 -l domain\\user -o StrictHostKeyChecking=accept-new -- db.example.test"
    );
}
