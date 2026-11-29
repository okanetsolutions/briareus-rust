//! Port of tests/core_cache_tests.c, plus the cache cases of tests/core_tests.c: file names for keys, values and logs,
//! rewrites only when the bytes change, removal and pruning by age. Every test works in a directory of its own under
//! %TEMP%, never the app's own.

use briareus_core::cache::{DiskCache, cache_file_name, cache_now};
use briareus_core::json::Json;
use briareus_core::models::{Event, Transcript, sessions_parse};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// A directory of its own under %TEMP%, not created yet.
fn fresh_directory() -> PathBuf {
    static COUNTER: AtomicU32 = AtomicU32::new(0);
    let ticks = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis());
    std::env::temp_dir().join(format!(
        "briareus-cache-tests-{}-{ticks}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed) + 1
    ))
}
fn remove_tree(dir: &Path) {
    let _ = fs::remove_dir_all(dir);
}
fn exists(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}
fn entry_path(dir: &Path, key: &str) -> PathBuf {
    dir.join(cache_file_name(key))
}
fn read_entry(dir: &Path, key: &str) -> Option<String> {
    fs::read(entry_path(dir, key)).ok().map(|b| String::from_utf8_lossy(&b).into_owned())
}
fn write_entry(dir: &Path, key: &str, bytes: &[u8]) {
    fs::write(entry_path(dir, key), bytes).expect("write entry");
}
fn count_entries(dir: &Path) -> usize {
    fs::read_dir(dir).map_or(0, |d| d.filter_map(Result::ok).filter(|e| e.metadata().is_ok_and(|m| !m.is_dir())).count())
}
fn set_modified(dir: &Path, key: &str, when: i64) {
    let f = OpenOptions::new().write(true).open(entry_path(dir, key)).expect("open entry");
    let t = if when >= 0 { UNIX_EPOCH + Duration::from_secs(when as u64) } else { UNIX_EPOCH - Duration::from_secs((-when) as u64) };
    f.set_modified(t).expect("set modified");
}
fn modified(dir: &Path, key: &str) -> Option<SystemTime> {
    fs::metadata(entry_path(dir, key)).ok()?.modified().ok()
}
fn parse(text: &str) -> Json {
    Json::parse_str(text).unwrap()
}

// MARK: - File names

#[test]
fn file_names_keep_only_letters_and_digits() {
    assert_eq!(cache_file_name("projects"), "projects");
    assert_eq!(cache_file_name("AZaz09"), "AZaz09");
    assert_eq!(cache_file_name("/09:AZ[\\`az{"), "%2F09%3AAZ%5B%5C%60az%7B");
    assert_eq!(cache_file_name(""), "_");
    // A NULL key has no counterpart: the key is a byte string.
    assert_eq!(cache_file_name("sessions:o/r"), "sessions%3Ao%2Fr");
    assert_eq!(cache_file_name("."), "%2E");
    assert_eq!(cache_file_name(".."), "%2E%2E");
    assert_eq!(cache_file_name("../../etc/passwd"), "%2E%2E%2F%2E%2E%2Fetc%2Fpasswd");
    assert_eq!(cache_file_name("C:\\Windows"), "C%3A%5CWindows");
    assert_eq!(cache_file_name("a b"), "a%20b");
    assert_eq!(cache_file_name("_"), "%5F");
    assert_eq!(cache_file_name("-"), "%2D");
    assert_eq!(cache_file_name("%"), "%25");
    assert_eq!(cache_file_name("*?\"<>|"), "%2A%3F%22%3C%3E%7C");
    assert_eq!(cache_file_name("\t\n"), "%09%0A");
    assert_eq!(cache_file_name("\u{e9}"), "%C3%A9");
    assert_eq!(cache_file_name("\u{1F600}"), "%F0%9F%98%80");
    assert_eq!(cache_file_name("pull_files:o/r#12@abc"), "pull%5Ffiles%3Ao%2Fr%2312%40abc");
    assert_eq!(cache_file_name(b"\x7F\xFF"), "%7F%FF");
}

#[test]
fn file_names_never_carry_separators_dots_or_reserved_characters() {
    let key: Vec<u8> = (1..=255u8).collect();
    let name = cache_file_name(&key);
    assert_eq!(name.len(), 62 + (255 - 62) * 3);
    assert!(name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'%'));
}

#[test]
fn similar_keys_get_different_file_names() {
    let keys = [
        "", "_", "%5F", "a/b", "a_b", "a.b", "a%2Fb", "a%252Fb", "a:b", "ab", "a b", "a+b", "a/b/", "/a/b", "a//b", "a\\b",
        "sessions:o/r", "sessions:o/r ", "sessions:o_r", "sessions%3Ao%2Fr", "\u{e9}", "%C3%A9", "e",
    ];
    let names: Vec<String> = keys.iter().map(cache_file_name).collect();
    for i in 0..names.len() {
        for j in i + 1..names.len() {
            assert_ne!(names[i], names[j], "\"{}\" and \"{}\" share {}", keys[i], keys[j], names[i]);
        }
    }
}

// MARK: - Values

#[test]
fn values_round_trip_through_a_directory_made_on_first_write() {
    let root = fresh_directory();
    let dir = root.join("nested").join("deeper");
    let cache = DiskCache::new(&dir);
    assert!(!exists(&root));
    assert!(cache.value("projects").is_none());
    assert!(!exists(&dir));
    let value = parse("{\"z\":1,\"a\":[true,false,null,1.5,-2,\"\u{e9}\\n\\\"q\\\"\"],\"m\":{\"y\":{},\"x\":[]},\"big\":1727000000000}");
    assert!(cache.store(&value, "projects"));
    assert!(exists(&dir));
    let back = cache.value("projects").unwrap();
    assert!(back.equal(&value));
    // Keys come back sorted on disk, so equal values are equal bytes.
    assert_eq!(read_entry(&dir, "projects").as_deref(), Some(value.serialize(true).as_str()));
    // Values of every JSON shape.
    for shape in ["null", "true", "0", "\"text\"", "[]", "{}", "[[[]]]"] {
        let v = parse(shape);
        assert!(cache.store(&v, "shape"));
        assert!(cache.value("shape").is_some_and(|got| got.equal(&v)), "{shape}");
    }
    // No temporary files are left behind.
    assert_eq!(count_entries(&dir), 2);
    cache.remove_all();
    remove_tree(&root);
    assert!(!exists(&root));
}

#[test]
fn bytes_round_trip_as_they_are() {
    let dir = fresh_directory();
    let cache = DiskCache::new(&dir);
    assert!(cache.bytes("repo-index").is_none());
    let bytes = b"BRIAREUS-INDEX 1\n\0binary\xFF";
    assert!(cache.store_bytes(bytes, "repo-index"));
    assert_eq!(cache.bytes("repo-index").as_deref(), Some(&bytes[..]));
    // The C's trailing NUL past the data has no counterpart: the bytes come back as a Vec.
    assert!(cache.store_bytes(b"", "repo-index"));
    assert_eq!(cache.bytes("repo-index").map(|b| b.len()), Some(0));
    cache.remove_all();
    remove_tree(&dir);
}

#[test]
fn keys_with_odd_characters_are_kept_apart() {
    let dir = fresh_directory();
    let cache = DiskCache::new(&dir);
    let keys = ["a/b", "a_b", "a.b", "a%2Fb", "..", ".", "", "\u{e9}t\u{e9}", "a:b", "a\\b", "x*?<>|\""];
    for (i, key) in keys.iter().enumerate() {
        let mut v = Json::object();
        v.set_num("i", i as f64);
        assert!(cache.store(&v, key), "could not store \"{key}\"");
    }
    for (i, key) in keys.iter().enumerate() {
        let v = cache.value(key);
        assert_eq!(v.as_ref().map_or(-1, |v| v.get("i").int_or(-1)), i as i32, "lost \"{key}\"");
    }
    assert_eq!(count_entries(&dir), keys.len());
    // Nothing was written outside the directory.
    assert!(!exists(&dir.parent().unwrap().join("b")));
    cache.remove_all();
    remove_tree(&dir);
}

#[test]
fn long_keys_work_up_to_the_path_limit_and_fail_quietly_beyond() {
    let dir = fresh_directory();
    let cache = DiskCache::new(&dir);
    // As long as the path allows where long paths are off (as on CI): the directory, a separator, the key and ".tmp".
    let dir_len = std::os::windows::ffi::OsStrExt::encode_wide(dir.as_os_str()).count();
    let room = 260 - 1 - dir_len - 1 - 4;
    let key = "k".repeat(room.min(200));
    let v = parse("{\"ok\":true}");
    assert!(cache.store(&v, &key));
    assert!(cache.value(&key).is_some_and(|got| got.equal(&v)));
    // 100 slashes encode to 300 characters, past what a file name may hold: nothing is kept and nothing breaks.
    let key = "/".repeat(100);
    assert!(!cache.store(&v, &key));
    assert!(cache.value(&key).is_none());
    assert_eq!(cache.lines(&key).count(), 0);
    cache.remove(&key);
    cache.remove_all();
    remove_tree(&dir);
}

#[test]
fn an_unchanged_value_is_not_rewritten() {
    let dir = fresh_directory();
    let cache = DiskCache::new(&dir);
    let a = parse("{\"b\":2,\"a\":1,\"list\":[{\"y\":1,\"x\":2}]}");
    let same = parse("{\"list\":[{\"x\":2,\"y\":1}],\"a\":1,\"b\":2}");
    let changed = parse("{\"a\":1,\"b\":3,\"list\":[{\"x\":2,\"y\":1}]}");
    assert!(cache.store(&a, "k"));
    let old = cache_now() - 86400;
    set_modified(&dir, "k", old);
    let before = modified(&dir, "k").unwrap();
    // The same value in another key order costs no write.
    assert!(cache.store(&same, "k"));
    assert_eq!(modified(&dir, "k"), Some(before));
    assert!(cache.store(&a, "k"));
    assert_eq!(modified(&dir, "k"), Some(before));
    assert!(cache.store(&changed, "k"));
    assert!(modified(&dir, "k").unwrap() > before);
    assert!(cache.value("k").unwrap().equal(&changed));
    // A value that only grows a prefix of the old bytes is still written.
    set_modified(&dir, "k", old);
    let longer = parse("{\"a\":1,\"b\":3,\"list\":[{\"x\":2,\"y\":1}],\"z\":0}");
    assert!(cache.store(&longer, "k"));
    assert!(cache.value("k").unwrap().equal(&longer));
    cache.remove_all();
    remove_tree(&dir);
}

#[test]
fn a_damaged_entry_reads_as_missing_and_is_replaced() {
    let dir = fresh_directory();
    let cache = DiskCache::new(&dir);
    let v = parse("{\"a\":1}");
    assert!(cache.store(&v, "k"));
    let damaged: [&[u8]; 6] = [b"", b"{", b"{\"a\":1", b"garbage", b"{\"a\":1}{\"b\":2}", b"\xFF\xFE{"];
    for (i, bytes) in damaged.iter().enumerate() {
        write_entry(&dir, "k", bytes);
        assert!(cache.value("k").is_none(), "read damaged entry {i}");
        assert!(cache.store(&v, "k"));
        assert!(cache.value("k").is_some_and(|got| got.equal(&v)));
    }
    // A cut-short write the same length as the value is not mistaken for it.
    let bytes = v.serialize(true);
    let mut wrong = bytes.clone().into_bytes();
    *wrong.last_mut().unwrap() = b' ';
    write_entry(&dir, "k", &wrong);
    assert!(cache.store(&v, "k"));
    assert_eq!(read_entry(&dir, "k").as_deref(), Some(bytes.as_str()));
    cache.remove_all();
    remove_tree(&dir);
}

// MARK: - Logs

#[test]
fn lines_append_and_replace() {
    let dir = fresh_directory();
    let cache = DiskCache::new(&dir);
    let none = cache.lines("log");
    assert!(none.is_array() && none.count() == 0);
    assert!(!exists(&dir));
    let first = parse("[{\"seq\":1,\"t\":\"a\\nb\"},{\"seq\":2}]");
    let second = parse("[{\"seq\":3,\"b\":1,\"a\":2}]");
    assert!(cache.append(&first, "log"));
    // Each value goes on its own line, after a newline, in the order its keys were given.
    assert_eq!(read_entry(&dir, "log").as_deref(), Some("\n{\"seq\":1,\"t\":\"a\\nb\"}\n{\"seq\":2}"));
    assert!(cache.append(&second, "log"));
    assert_eq!(read_entry(&dir, "log").as_deref(), Some("\n{\"seq\":1,\"t\":\"a\\nb\"}\n{\"seq\":2}\n{\"seq\":3,\"b\":1,\"a\":2}"));
    let lines = cache.lines("log");
    assert_eq!(lines.count(), 3);
    assert_eq!(lines.at(0).get("t").str(), Some("a\nb"));
    assert_eq!(lines.at(2).get("seq").int_or(0), 3);
    // Appending nothing changes nothing.
    let empty = Json::array();
    assert!(cache.append(&empty, "log"));
    assert_eq!(cache.lines("log").count(), 3);
    // Replace starts the log over; replacing with nothing leaves an empty log.
    assert!(cache.replace(&second, "log"));
    assert_eq!(read_entry(&dir, "log").as_deref(), Some("\n{\"seq\":3,\"b\":1,\"a\":2}"));
    assert!(cache.replace(&empty, "log"));
    assert!(exists(&dir));
    assert_eq!(read_entry(&dir, "log").as_deref(), Some(""));
    assert_eq!(cache.lines("log").count(), 0);
    assert!(cache.append(&first, "log"));
    assert_eq!(cache.lines("log").count(), 2);
    // An empty append to a new key makes an empty log.
    assert!(cache.append(&empty, "new"));
    let lines = cache.lines("new");
    assert!(lines.is_array() && lines.count() == 0);
    // Values that are not objects are lines too.
    let mixed = parse("[1,\"two\",[3],null]");
    assert!(cache.replace(&mixed, "mixed"));
    assert!(cache.lines("mixed").equal(&mixed));
    cache.remove_all();
    remove_tree(&dir);
}

#[test]
fn damaged_lines_cost_only_themselves() {
    let dir = fresh_directory();
    let cache = DiskCache::new(&dir);
    assert!(cache.replace(&parse("[{\"seq\":0}]"), "log"));
    let text = "{\"seq\":1}\n\n{\"seq\":\ngarbage\n{\"seq\":2}\r\n{\"seq\":3}\n\n\n{\"seq\":4}";
    write_entry(&dir, "log", text.as_bytes());
    let lines = cache.lines("log");
    let mut seen = [0; 5];
    for l in lines.items() {
        let s = l.get("seq").int_or(-1);
        if (0..5).contains(&s) {
            seen[s as usize] += 1;
        }
    }
    assert!(seen[1] == 1 && seen[3] == 1 && seen[4] == 1);
    assert!((3..=4).contains(&lines.count()));
    // A log interrupted mid-line keeps what came before and after the cut.
    write_entry(&dir, "log", b"\n{\"seq\":1}\n{\"se");
    assert!(cache.append(&parse("[{\"seq\":2}]"), "log"));
    let lines = cache.lines("log");
    assert_eq!(lines.count(), 2);
    assert_eq!(lines.at(0).get("seq").int_or(0), 1);
    assert_eq!(lines.at(1).get("seq").int_or(0), 2);
    // A file holding garbage alone reads as an empty log, never NULL.
    write_entry(&dir, "log", b"\xFF\xFF\xFF");
    let lines = cache.lines("log");
    assert!(lines.is_array() && lines.count() == 0);
    cache.remove_all();
    remove_tree(&dir);
}

#[test]
fn values_and_logs_under_the_same_key_share_one_file() {
    let dir = fresh_directory();
    let cache = DiskCache::new(&dir);
    let v = parse("{\"b\":1,\"a\":2}");
    assert!(cache.store(&v, "k"));
    // A stored value reads as a log of one line.
    let lines = cache.lines("k");
    assert_eq!(lines.count(), 1);
    assert!(lines.at(0).equal(&v));
    // A log of one line reads as a value; of two, it does not.
    let one = parse("[{\"x\":1}]");
    let two = parse("[{\"x\":1},{\"x\":2}]");
    assert!(cache.replace(&one, "k"));
    assert!(cache.value("k").is_some_and(|got| got.equal(one.at(0))));
    assert!(cache.replace(&two, "k"));
    assert!(cache.value("k").is_none());
    cache.remove_all();
    remove_tree(&dir);
}

// MARK: - Removal and pruning

#[test]
fn remove_takes_one_key_and_remove_all_the_directory() {
    let dir = fresh_directory();
    let cache = DiskCache::new(&dir);
    // Nothing to remove yet.
    cache.remove("missing");
    cache.remove_all();
    assert!(!exists(&dir));
    let v = parse("{\"a\":1}");
    let log = parse("[1,2]");
    assert!(cache.store(&v, "a"));
    assert!(cache.store(&v, "b"));
    assert!(cache.append(&log, "c"));
    assert_eq!(count_entries(&dir), 3);
    cache.remove("a");
    assert!(cache.value("a").is_none());
    assert!(cache.value("b").is_some());
    assert_eq!(count_entries(&dir), 2);
    cache.remove("a");
    cache.remove("c");
    assert_eq!(cache.lines("c").count(), 0);
    // A file the cache did not write is cleared too.
    write_entry(&dir, "stray", b"x");
    cache.remove_all();
    assert!(!exists(&dir));
    assert!(cache.value("b").is_none());
    // The cache can be written again afterwards.
    assert!(cache.store(&v, "b"));
    assert!(cache.value("b").is_some());
    cache.remove_all();
    remove_tree(&dir);
}

#[test]
fn prune_drops_entries_older_than_the_age() {
    let dir = fresh_directory();
    let cache = DiskCache::new(&dir);
    // Pruning a directory that does not exist is a no-op.
    cache.prune(60.0, cache_now());
    let v = parse("{\"a\":1}");
    let log = parse("[{\"seq\":1}]");
    let now: i64 = 1790000000;
    let keys = ["ancient", "old", "edge", "inside", "fresh", "future", "log"];
    let ages: [i64; 7] = [365 * 86400, 3601, 3600, 3599, 0, -86400, 7200];
    for (key, age) in keys.iter().zip(ages) {
        if *key == "log" {
            assert!(cache.append(&log, key));
        } else {
            assert!(cache.store(&v, key));
        }
        set_modified(&dir, key, now - age);
    }
    cache.prune(3600.0, now);
    assert!(cache.value("ancient").is_none());
    assert!(cache.value("old").is_none());
    assert_eq!(cache.lines("log").count(), 0);
    // Exactly the age is kept; only older goes.
    for kept in ["edge", "inside", "fresh", "future"] {
        assert!(cache.value(kept).is_some(), "pruned {kept}");
    }
    assert_eq!(count_entries(&dir), 4);
    // An unchanged store does not touch the file, so it does not keep an entry alive.
    set_modified(&dir, "edge", now - 7200);
    assert!(cache.store(&v, "edge"));
    cache.prune(3600.0, now);
    assert!(cache.value("edge").is_none());
    // An append does.
    assert!(cache.append(&log, "log"));
    set_modified(&dir, "log", cache_now() - 7200);
    assert!(cache.append(&log, "log"));
    cache.prune(3600.0, cache_now());
    assert_eq!(cache.lines("log").count(), 2);
    // A touch does, without changing the entry; there is nothing to touch under a key never written.
    assert!(cache.store(&v, "read"));
    set_modified(&dir, "read", cache_now() - 7200);
    assert!(cache.touch("read"));
    cache.prune(3600.0, cache_now());
    assert!(cache.value("read").is_some_and(|got| got.equal(&v)));
    assert!(!cache.touch("never"));
    // Pruning leaves the directory in place, even when it empties it.
    cache.prune(0.0, now + 10 * 365 * 86400);
    assert_eq!(count_entries(&dir), 0);
    assert!(exists(&dir));
    cache.remove_all();
    remove_tree(&dir);
}

#[test]
fn two_caches_on_one_directory_see_each_others_writes() {
    let dir = fresh_directory();
    let a = DiskCache::new(&dir);
    let b = DiskCache::new(&dir);
    let v = parse("{\"from\":\"a\"}");
    assert!(a.store(&v, "k"));
    assert!(b.value("k").is_some_and(|got| got.equal(&v)));
    b.remove("k");
    assert!(a.value("k").is_none());
    a.remove_all();
    // cache_free(NULL) has no counterpart: dropping is ownership.
    remove_tree(&dir);
}

// MARK: - From core_tests.c

#[test]
fn cache_restores_transcript_so_only_new_events_are_requested() {
    let dir = fresh_directory();
    let cache = DiskCache::new(&dir);
    assert_eq!(cache.lines("transcript:s/1").count(), 0);
    let first = parse("[{\"seq\":1,\"kind\":\"user\",\"text\":\"Hi\\nthere\"},{\"seq\":2,\"kind\":\"tool\",\"name\":\"Bash\",\"summary\":\"ls\",\"options\":[{\"label\":\"a\"}]}]");
    let second = parse("[{\"seq\":2,\"kind\":\"tool\"},{\"seq\":3,\"kind\":\"result\",\"costUsd\":0.5,\"isError\":false}]");
    assert!(cache.append(&first, "transcript:s/1"));
    // A write cut short must cost only its own line.
    let mut f = OpenOptions::new().append(true).open(entry_path(&dir, "transcript:s/1")).unwrap();
    f.write_all(b"\n{\"seq\":9,\"kin").unwrap();
    drop(f);
    assert!(cache.append(&second, "transcript:s/1"));
    let mut t = Transcript::new();
    t.append(&cache.lines("transcript:s/1"));
    assert_eq!(t.events.len(), 3);
    assert_eq!(t.events.iter().map(|e| e.seq).collect::<Vec<_>>(), [1, 2, 3]);
    assert_eq!(t.cursor, 3);
    assert_eq!(t.events[0].text(), Some("Hi\nthere"));
    assert_eq!(t.events[1].detail(), Some("ls"));
    assert!(t.events[2].has_cost && t.events[2].cost_usd == 0.5);
    assert!(t.events[2].time().is_none());
    let timed = Event::parse(&parse("{\"seq\":4,\"kind\":\"text\",\"t\":\"2026-09-28T15:55:49.120Z\",\"text\":\"Hi\"}")).unwrap();
    assert_eq!(timed.time(), Some(1790610949));
    assert!(cache.replace(&second, "transcript:s/1"));
    let lines = cache.lines("transcript:s/1");
    assert!(lines.count() == 2 && lines.at(0).get("seq").num_or(0.0) == 2.0);
    cache.remove("transcript:s/1");
    assert_eq!(cache.lines("transcript:s/1").count(), 0);
    cache.remove_all();
    remove_tree(&dir);
}

#[test]
fn cache_keeps_values_per_key_inside_its_directory() {
    let dir = fresh_directory();
    let cache = DiskCache::new(&dir);
    let sessions = parse("[{\"id\":\"a\",\"status\":\"running\",\"title\":\"One\",\"prStatus\":{\"number\":4},\"local\":false,\"queued\":[{\"text\":\"next\"}]}]");
    assert!(cache.store(&sessions, "sessions:o/r"));
    let projects = parse("[{\"repo\":\"o/r\",\"label\":\"Repo\"}]");
    assert!(cache.store(&projects, "../../projects"));
    let names: Vec<String> = fs::read_dir(&dir).unwrap().filter_map(Result::ok).map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    assert_eq!(names.len(), 2);
    assert!(names.iter().all(|n| !n.starts_with('.') && !n.contains(['/', '\\'])));
    let found = cache.value("sessions:o/r").unwrap();
    let s = sessions_parse(&found).unwrap();
    assert_eq!(s.len(), 1);
    assert_eq!(s[0].raw.get("title").str(), Some("One"));
    assert_eq!(s[0].pull_number(), 4);
    assert_eq!(s[0].queued().at(0).get("text").str(), Some("next"));
    assert!(cache.value("sessions:o/other").is_none());
    // Unchanged content costs no write.
    assert!(cache.store(&sessions, "sessions:o/r"));
    cache.prune(60.0, cache_now());
    assert!(cache.value("../../projects").is_some());
    cache.prune(60.0, cache_now() + 3600);
    assert!(cache.value("../../projects").is_none());
    assert!(cache.store(&sessions, "sessions:o/r"));
    cache.remove_all();
    assert!(cache.value("sessions:o/r").is_none());
    remove_tree(&dir);
}
