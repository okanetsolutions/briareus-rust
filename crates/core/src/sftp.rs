//! Port of core/sftp.c: what the SFTP sessions tab says to OpenSSH's sftp client and reads back: paths written as
//! sftp's command line wants them, the long listing `ls -la` prints, and remote path arithmetic. Also the arguments
//! every OpenSSH program here (terminal, SFTP and SQL sessions) runs with, so they share one host key policy.

/// One row of `ls -la`: "drwxr-xr-x    2 root     root         4096 Jan  1 12:00 name".
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SftpEntry {
    pub name: String,
    /// The ten mode characters.
    pub perms: String,
    pub dir: bool,
    pub link: bool,
    pub size: i64,
    /// "Jan 1 12:00" or "Jan 1 2024".
    pub when: String,
}

fn is_space(c: u8) -> bool {
    c == b' ' || c == b'\t'
}

/// The next whitespace-separated field from `*p`, which moves past it; empty at the end of the line.
fn next_field<'a>(b: &'a [u8], p: &mut usize) -> &'a [u8] {
    let mut s = *p;
    while s < b.len() && is_space(b[s]) {
        s += 1;
    }
    let mut e = s;
    while e < b.len() && !is_space(b[e]) && b[e] != b'\r' && b[e] != b'\n' {
        e += 1;
    }
    *p = e;
    &b[s..e]
}

/// Reads one line of a long listing; `None` for anything else (an error, a blank line) and for "." and "..".
pub fn sftp_parse_entry(line: &str) -> Option<SftpEntry> {
    let b = line.as_bytes();
    let mut p = 0;
    let mut f: [&[u8]; 8] = [&[]; 8];
    for field in f.iter_mut() {
        *field = next_field(b, &mut p);
        if field.is_empty() {
            return None;
        }
    }
    // The mode: ten characters, the first the type.
    let mode = f[0];
    if mode.len() < 10 || !b"-dlcbps".contains(&mode[0]) {
        return None;
    }
    if !mode[1..10].iter().all(|c| b"-rwxsStTl".contains(c)) {
        return None;
    }
    if !f[4].iter().all(u8::is_ascii_digit) {
        return None;
    }
    // The name is the rest of the line after one run of spaces, kept as it is (names may hold spaces).
    if !b.get(p).copied().is_some_and(is_space) {
        return None;
    }
    while b.get(p).copied().is_some_and(is_space) {
        p += 1;
    }
    // Every delimiter is ASCII, so each cut falls on a character boundary.
    let mut name = line[p..].trim_end_matches(['\r', '\n']);
    if name.is_empty() {
        return None;
    }
    if mode[0] == b'l' {
        if let Some(arrow) = name.find(" -> ") {
            name = &name[..arrow];
        }
    }
    // Listing a path given in full prints each entry under it in full: the entry is the last part.
    if let Some(slash) = name.rfind('/') {
        name = &name[slash + 1..];
    }
    if name.is_empty() || name == "." || name == ".." {
        return None;
    }
    let text = |f: &[u8]| String::from_utf8_lossy(f).into_owned();
    Some(SftpEntry {
        name: name.to_string(),
        perms: text(&mode[..10]),
        dir: mode[0] == b'd',
        link: mode[0] == b'l',
        // strtoll saturates.
        size: std::str::from_utf8(f[4]).ok().and_then(|s| s.parse().ok()).unwrap_or(i64::MAX),
        when: format!("{} {} {}", text(f[5]), text(f[6]), text(f[7])),
    })
}

/// A path as one word of sftp's command line: every character outside letters, digits and `/._-+,=@%:` escaped with
/// a backslash (which also keeps glob characters literal), and "./" before a leading '-'. `None` when it is empty or
/// holds a line break or another control character, which the command line cannot carry.
pub fn sftp_quote(path: &str) -> Option<String> {
    if path.is_empty() {
        return None;
    }
    let mut s = String::with_capacity(path.len() + 8);
    if path.starts_with('-') {
        s.push_str("./");
    }
    for c in path.chars() {
        if (c as u32) < 0x20 || c == '\u{7f}' {
            return None;
        }
        let plain = !c.is_ascii() || c.is_ascii_alphanumeric() || "/._-+,=@%:".contains(c);
        if !plain {
            s.push('\\');
        }
        s.push(c);
    }
    Some(s)
}

/// `dir` + '/' + `name`, without doubling the slash.
pub fn sftp_join(dir: &str, name: &str) -> String {
    if dir.is_empty() {
        return name.to_string();
    }
    format!("{dir}{}{name}", if dir.ends_with('/') { "" } else { "/" })
}

/// The folder holding `path`: "/" for "/x", `None` for "/" itself (and for "").
pub fn sftp_parent(path: &str) -> Option<String> {
    let b = path.as_bytes();
    if b.is_empty() {
        return None;
    }
    let mut n = b.len();
    while n > 1 && b[n - 1] == b'/' {
        n -= 1;
    }
    if n == 1 && b[0] == b'/' {
        return None;
    }
    while n > 0 && b[n - 1] != b'/' {
        n -= 1;
    }
    if n == 0 {
        return Some(".".into());
    }
    while n > 1 && b[n - 1] == b'/' {
        n -= 1;
    }
    Some(path[..n].to_string())
}

/// The last component of `path` ("/" for "/").
pub fn sftp_basename(path: &str) -> &str {
    if path == "/" {
        return path;
    }
    match path.rfind('/') {
        Some(slash) if slash + 1 < path.len() => &path[slash + 1..],
        _ => path,
    }
}

/// Whether `path` is `folder` or inside it.
pub fn sftp_path_within(path: &str, folder: &str) -> bool {
    if folder == "/" {
        return path.starts_with('/');
    }
    path.as_bytes().starts_with(folder.as_bytes()) && matches!(path.as_bytes().get(folder.len()), None | Some(b'/'))
}

/// A size as Explorer shows it: "512 bytes", "1.4 KB", "3.2 MB".
pub fn sftp_format_size(bytes: i64) -> String {
    if bytes < 1024 {
        return format!("{bytes} byte{}", if bytes == 1 { "" } else { "s" });
    }
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    let mut v = bytes as f64;
    let mut u = 0;
    v /= 1024.0;
    while v >= 1024.0 && u < 3 {
        v /= 1024.0;
        u += 1;
    }
    if v < 10.0 { format!("{v:.1} {}", UNITS[u]) } else { format!("{v:.0} {}", UNITS[u]) }
}

// accept-new needs OpenSSH 7.6; Windows' own client ships 7.7 or later and Git for Windows' is newer.
const HOST_KEY_OPTION: &str = "-o StrictHostKeyChecking=accept-new";

/// Interactive ssh: "-p PORT -l USER -o StrictHostKeyChecking=accept-new -- HOST". Every argument is a plain word, so
/// Git for Windows' (msys) and Windows' own OpenSSH split them alike. accept-new saves a new server's host key without
/// asking and still refuses one that differs from the saved key.
pub fn openssh_terminal_args(user: &str, host: &str, port: i32) -> String {
    format!("-p {port} -l {user} {HOST_KEY_OPTION} -- {host}")
}

/// sftp, keeping idle connections alive:
/// "-P PORT -o User=USER -o ServerAliveInterval=30 -o StrictHostKeyChecking=accept-new -- HOST".
pub fn openssh_sftp_args(user: &str, host: &str, port: i32) -> String {
    format!("-P {port} -o User={user} -o ServerAliveInterval=30 {HOST_KEY_OPTION} -- {host}")
}

/// SQL over ssh without a terminal, the remote command to follow: "-T -o ServerAliveInterval=30 -o LogLevel=ERROR "
/// and the interactive arguments.
pub fn openssh_query_args(user: &str, host: &str, port: i32) -> String {
    format!("-T -o ServerAliveInterval=30 -o LogLevel=ERROR {}", openssh_terminal_args(user, host, port))
}
