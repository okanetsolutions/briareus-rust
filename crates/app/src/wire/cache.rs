//! TODO(wire): core::cache. The saved-response cache (`DiskCache`) from core/cache.h: server responses kept on disk so
//! a screen opens on what it last showed while the server is asked for changes.
//!
//! Every failure is silent: a missing or unreadable entry only means the screen waits for the network.
//!
//! A [`DiskCache`] is a cheap handle (clones share the directory and its lock), so work on a worker thread takes a
//! clone of `Store::cache`. Each entry is one file in the directory, named by [`cache_file_name`].

use briareus_core::json::Json;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Larger files are not read back (C's 256 MiB guard).
const MAX_ENTRY_BYTES: u64 = 256 * 1024 * 1024;

#[derive(Debug, Default)]
struct Inner {
    directory: PathBuf,
    /// Serialises every read and write of the directory, across threads (C's critical section).
    lock: Mutex<()>,
}

/// A connection's saved responses (C `DiskCache`). Clones are the same cache.
#[derive(Clone, Debug, Default)]
pub struct DiskCache {
    inner: Arc<Inner>,
}

/// The file name a key maps to: letters and digits as they are, every other byte as `%XX`, so keys carrying repository
/// names and server ids leave no path separators or dots. An empty key is `_`.
pub fn cache_file_name(key: &str) -> String {
    let mut s = String::with_capacity(key.len());
    for b in key.bytes() {
        if b.is_ascii_alphanumeric() {
            s.push(b as char);
        } else {
            s.push_str(&format!("%{b:02X}"));
        }
    }
    if s.is_empty() {
        s.push('_');
    }
    s
}

fn read_file(path: &Path) -> Option<Vec<u8>> {
    let mut file = File::open(path).ok()?;
    let size = file.metadata().ok()?.len();
    if size > MAX_ENTRY_BYTES {
        return None;
    }
    let mut data = Vec::with_capacity(size as usize);
    // A short read keeps what arrived, as the C did.
    let _ = file.read_to_end(&mut data);
    Some(data)
}

fn unix_seconds(t: SystemTime) -> i64 {
    match t.duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_secs() as i64,
        Err(e) => -(e.duration().as_secs() as i64),
    }
}

/// One JSON document per line, each after a newline, so a line cut short by an interrupted write cannot swallow the next.
fn log_bytes(values: &Json) -> Vec<u8> {
    let mut out = Vec::new();
    for value in values.items() {
        out.push(b'\n');
        out.extend_from_slice(value.serialize(false).as_bytes());
    }
    out
}

impl DiskCache {
    /// A cache in `directory`, created on the first write.
    pub fn new(directory: impl Into<PathBuf>) -> DiskCache {
        DiskCache { inner: Arc::new(Inner { directory: directory.into(), lock: Mutex::new(()) }) }
    }
    /// Where the entries are.
    pub fn directory(&self) -> &Path {
        &self.inner.directory
    }

    fn lock(&self) -> MutexGuard<'_, ()> {
        self.inner.lock.lock().unwrap_or_else(|e| e.into_inner())
    }
    fn path_for(&self, key: &str) -> PathBuf {
        self.inner.directory.join(cache_file_name(key))
    }

    /// Creates every missing component, then keeps a new directory's files encrypted for this user where the volume
    /// allows it.
    fn ensure_directory(&self) -> bool {
        let dir = &self.inner.directory;
        if dir.as_os_str().is_empty() {
            return false;
        }
        if dir.is_dir() {
            return true;
        }
        if fs::create_dir_all(dir).is_err() {
            return false;
        }
        let wide = briareus_core::strutil::utf8_to_wide(&dir.to_string_lossy());
        // SAFETY: `wide` is a NUL-terminated path that outlives the call. A volume without EFS just refuses.
        unsafe {
            let _ = windows::Win32::Storage::FileSystem::EncryptFileW(windows::core::PCWSTR(wide.as_ptr()));
        }
        true
    }

    /// Writes beside the entry, flushes, then renames over it, so a reader never sees half a file.
    fn write_atomic(&self, path: &Path, data: &[u8]) -> bool {
        if !self.ensure_directory() {
            return false;
        }
        let mut temp = path.as_os_str().to_owned();
        temp.push(".tmp");
        let temp = PathBuf::from(temp);
        let written = (|| {
            let mut file = File::create(&temp).ok()?;
            file.write_all(data).ok()?;
            file.sync_all().ok()?;
            drop(file);
            fs::rename(&temp, path).ok()
        })();
        if written.is_none() {
            let _ = fs::remove_file(&temp);
        }
        written.is_some()
    }

    /// The saved document, or `None` (C `cache_value`).
    pub fn value(&self, key: &str) -> Option<Json> {
        let _guard = self.lock();
        Json::parse(&read_file(&self.path_for(key))?)
    }
    /// Saves `value` with sorted keys, which make equal values equal bytes, so an unchanged poll result costs no write
    /// (C `cache_store`).
    pub fn store(&self, key: &str, value: &Json) -> bool {
        let bytes = value.serialize(true);
        let _guard = self.lock();
        let path = self.path_for(key);
        if read_file(&path).is_some_and(|existing| existing == bytes.as_bytes()) {
            return true;
        }
        self.write_atomic(&path, bytes.as_bytes())
    }

    /// Bytes kept as they are, such as a repository's index (C `cache_bytes`).
    pub fn bytes(&self, key: &str) -> Option<Vec<u8>> {
        let _guard = self.lock();
        read_file(&self.path_for(key))
    }
    /// C `cache_store_bytes`.
    pub fn store_bytes(&self, key: &str, data: &[u8]) -> bool {
        let _guard = self.lock();
        let path = self.path_for(key);
        self.write_atomic(&path, data)
    }
    /// Marks the entry written now, so pruning keeps one still read but left unchanged; false when there is none.
    pub fn touch(&self, key: &str) -> bool {
        let _guard = self.lock();
        let Ok(file) = OpenOptions::new().write(true).open(self.path_for(key)) else { return false };
        file.set_modified(SystemTime::now()).is_ok()
    }

    /// A log of values, one JSON document per line, that grows without being rewritten. Always an array; lines that
    /// do not parse are skipped (C `cache_lines`).
    pub fn lines(&self, key: &str) -> Json {
        let mut result = Json::array();
        let _guard = self.lock();
        if let Some(data) = read_file(&self.path_for(key)) {
            for line in data.split(|&b| b == b'\n') {
                if !line.is_empty()
                    && let Some(value) = Json::parse(line)
                {
                    result.push(value);
                }
            }
        }
        result
    }
    /// Adds `values` (an array) to the log (C `cache_append`).
    pub fn append(&self, key: &str, values: &Json) -> bool {
        let bytes = log_bytes(values);
        let _guard = self.lock();
        let path = self.path_for(key);
        if !path.exists() {
            return self.write_atomic(&path, &bytes);
        }
        let Ok(mut file) = OpenOptions::new().append(true).open(&path) else { return false };
        bytes.is_empty() || file.write_all(&bytes).is_ok()
    }
    /// Rewrites the log as `values` (C `cache_replace`).
    pub fn replace(&self, key: &str, values: &Json) -> bool {
        let bytes = log_bytes(values);
        let _guard = self.lock();
        let path = self.path_for(key);
        self.write_atomic(&path, &bytes)
    }

    /// C `cache_remove`.
    pub fn remove(&self, key: &str) {
        let _guard = self.lock();
        let _ = fs::remove_file(self.path_for(key));
    }
    /// Deletes every entry and the directory (C `cache_remove_all`).
    pub fn remove_all(&self) {
        let _guard = self.lock();
        self.for_each_entry(|path, _| {
            let _ = fs::remove_file(path);
        });
        let _ = fs::remove_dir(&self.inner.directory);
    }
    /// Drops entries nothing has written for more than `age_seconds` before `now` (seconds since 1970), such as
    /// transcripts of conversations never reopened (C `cache_prune`).
    pub fn prune(&self, age_seconds: f64, now: i64) {
        let _guard = self.lock();
        self.for_each_entry(|path, modified| {
            if (now - unix_seconds(modified)) as f64 > age_seconds {
                let _ = fs::remove_file(path);
            }
        });
    }

    fn for_each_entry(&self, mut f: impl FnMut(&Path, SystemTime)) {
        let Ok(entries) = fs::read_dir(&self.inner.directory) else { return };
        for entry in entries.flatten() {
            let Ok(meta) = entry.metadata() else { continue };
            if meta.is_dir() {
                continue;
            }
            f(&entry.path(), meta.modified().unwrap_or(UNIX_EPOCH + Duration::ZERO));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_cache(name: &str) -> DiskCache {
        let dir = std::env::temp_dir().join(format!("briareus-cache-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        DiskCache::new(dir)
    }

    #[test]
    fn file_names_have_no_separators_or_dots() {
        assert_eq!(cache_file_name("sessions:o/r"), "sessions%3Ao%2Fr");
        assert_eq!(cache_file_name("a.b"), "a%2Eb");
        assert_eq!(cache_file_name(""), "_");
        assert_eq!(cache_file_name("\u{e9}"), "%C3%A9");
    }

    #[test]
    fn values_round_trip_and_remove_all_empties_the_directory() {
        let cache = temp_cache("values");
        assert!(cache.value("connection").is_none());
        let value = Json::parse_str("{\"b\":1,\"a\":[true,null]}").unwrap();
        assert!(cache.store("connection", &value));
        assert!(cache.store("connection", &value));
        assert_eq!(cache.value("connection"), Some(value));
        assert!(cache.store_bytes("index:o/r", b"raw\0bytes"));
        assert_eq!(cache.bytes("index:o/r").as_deref(), Some(&b"raw\0bytes"[..]));
        assert!(cache.touch("index:o/r"));
        assert!(!cache.touch("missing"));
        cache.remove("index:o/r");
        assert!(cache.bytes("index:o/r").is_none());
        cache.remove_all();
        assert!(cache.value("connection").is_none());
        assert!(!cache.directory().exists());
    }

    #[test]
    fn logs_append_and_skip_broken_lines() {
        let cache = temp_cache("lines");
        assert_eq!(cache.lines("log").count(), 0);
        assert!(cache.append("log", &Json::parse_str("[1,{\"a\":2}]").unwrap()));
        assert!(cache.append("log", &Json::parse_str("[3]").unwrap()));
        assert_eq!(cache.lines("log"), Json::parse_str("[1,{\"a\":2},3]").unwrap());
        assert!(cache.store_bytes("log", b"\n1\n{broken\n2"));
        assert_eq!(cache.lines("log"), Json::parse_str("[1,2]").unwrap());
        assert!(cache.replace("log", &Json::parse_str("[4]").unwrap()));
        assert_eq!(cache.lines("log"), Json::parse_str("[4]").unwrap());
        cache.remove_all();
    }

    #[test]
    fn prune_drops_only_old_entries() {
        let cache = temp_cache("prune");
        assert!(cache.store("kept", &Json::from(1.0)));
        let now = unix_seconds(SystemTime::now());
        cache.prune(3600.0, now);
        assert!(cache.value("kept").is_some());
        cache.prune(3600.0, now + 7200);
        assert!(cache.value("kept").is_none());
        cache.remove_all();
    }
}
