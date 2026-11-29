//! Port of core/cache.c: server responses kept on disk so a screen opens on what it last showed while the server is
//! asked for changes. The app keeps them under `%LOCALAPPDATA%\Okanet\Briareus\Responses`, prunes entries untouched
//! for 30 days, and the directory's files are encrypted for this user with EFS where the volume allows it.
//!
//! Every failure is silent: a missing or unreadable entry only means the screen waits for the network.

use crate::json::Json;
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};
use windows::Win32::Storage::FileSystem::{
    EncryptFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_WRITE_ATTRIBUTES, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
    MoveFileExW,
};
use windows::core::PCWSTR;

/// The largest entry read back.
const MAX_ENTRY_BYTES: u64 = 256 * 1024 * 1024;

/// A directory of saved responses. Calls on one cache are serialized; two caches on one directory see each other's
/// writes.
#[derive(Debug)]
pub struct DiskCache {
    directory: PathBuf,
    lock: Mutex<()>,
}

fn literal_byte(c: u8) -> bool {
    c.is_ascii_alphanumeric()
}

/// The file name a key maps to: letters and digits as they are, every other byte as `%XX`, and `_` for an empty key,
/// so there are no path separators or dots (`cache_file_name`).
pub fn cache_file_name(key: impl AsRef<[u8]>) -> String {
    // Keys carry repository names and server ids; encoding leaves no path separators or dots.
    let key = key.as_ref();
    let mut s = String::with_capacity(key.len() * 3);
    for &c in key {
        if literal_byte(c) {
            s.push(c as char);
        } else {
            s.push_str(&format!("%{c:02X}"));
        }
    }
    if s.is_empty() {
        s.push('_');
    }
    s
}

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain(std::iter::once(0)).collect()
}

fn read_file(path: &Path) -> Option<Vec<u8>> {
    let file = OpenOptions::new().read(true).share_mode(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0).open(path).ok()?;
    let size = file.metadata().ok()?.len();
    if size > MAX_ENTRY_BYTES {
        return None;
    }
    let mut data = Vec::with_capacity(size as usize);
    // A read cut short keeps what came, as the C did.
    let _ = file.take(size).read_to_end(&mut data);
    Some(data)
}

fn unix_seconds(t: SystemTime) -> i64 {
    match t.duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_secs() as i64,
        Err(e) => -(e.duration().as_secs() as i64),
    }
}

/// The JSON values of a log as its bytes: each after a line break.
fn log_bytes(values: &Json) -> Vec<u8> {
    let mut s = Vec::new();
    for v in values.items() {
        // The leading newline keeps a line cut short by an interrupted write from swallowing the next one.
        s.push(b'\n');
        s.extend_from_slice(v.serialize(false).as_bytes());
    }
    s
}

impl DiskCache {
    /// A cache in `directory`, which is made on the first write (`cache_new`).
    pub fn new(directory: impl Into<PathBuf>) -> DiskCache {
        DiskCache { directory: directory.into(), lock: Mutex::new(()) }
    }

    pub fn directory(&self) -> &Path {
        &self.directory
    }

    fn guard(&self) -> std::sync::MutexGuard<'_, ()> {
        self.lock.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn path_for(&self, key: &str) -> PathBuf {
        self.directory.join(cache_file_name(key))
    }

    /// Creates every missing component, then keeps the directory's files encrypted for this user, where the volume
    /// allows it.
    fn ensure_directory(&self) -> bool {
        if let Some(parent) = self.directory.parent() {
            let _ = fs::create_dir_all(parent);
        }
        match fs::create_dir(&self.directory) {
            Ok(()) => {
                let w = wide(&self.directory);
                // SAFETY: a NUL-terminated path. Failure (a volume without EFS) leaves the directory unencrypted.
                let _ = unsafe { EncryptFileW(PCWSTR(w.as_ptr())) };
                true
            }
            Err(e) => e.kind() == std::io::ErrorKind::AlreadyExists,
        }
    }

    fn write_atomic(&self, path: &Path, data: &[u8]) -> bool {
        if !self.ensure_directory() {
            return false;
        }
        let mut temp = path.as_os_str().to_owned();
        temp.push(".tmp");
        let temp = PathBuf::from(temp);
        let Ok(mut file) = OpenOptions::new().write(true).create(true).truncate(true).share_mode(0).open(&temp) else {
            return false;
        };
        let mut ok = file.write_all(data).is_ok() && file.sync_all().is_ok();
        drop(file);
        if ok {
            let (from, to) = (wide(&temp), wide(path));
            // SAFETY: NUL-terminated paths.
            ok = unsafe { MoveFileExW(PCWSTR(from.as_ptr()), PCWSTR(to.as_ptr()), MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH) }.is_ok();
        }
        if !ok {
            let _ = fs::remove_file(&temp);
        }
        ok
    }

    /// The saved document (`cache_value`).
    pub fn value(&self, key: &str) -> Option<Json> {
        let _g = self.guard();
        Json::parse(&read_file(&self.path_for(key))?)
    }

    /// Sorted keys make equal values equal bytes, so an unchanged poll result costs no write (`cache_store`).
    pub fn store(&self, value: &Json, key: &str) -> bool {
        let bytes = value.serialize(true);
        let _g = self.guard();
        let path = self.path_for(key);
        if read_file(&path).is_some_and(|existing| existing == bytes.as_bytes()) {
            return true;
        }
        self.write_atomic(&path, bytes.as_bytes())
    }

    /// Bytes kept as they are, such as a repository's index (`cache_bytes`).
    pub fn bytes(&self, key: &str) -> Option<Vec<u8>> {
        let _g = self.guard();
        read_file(&self.path_for(key))
    }

    pub fn store_bytes(&self, data: &[u8], key: &str) -> bool {
        let _g = self.guard();
        self.write_atomic(&self.path_for(key), data)
    }

    /// Marks the entry written now, so pruning keeps one still read but left unchanged; false when there is none
    /// (`cache_touch`).
    pub fn touch(&self, key: &str) -> bool {
        let _g = self.guard();
        let file = OpenOptions::new()
            .access_mode(FILE_WRITE_ATTRIBUTES.0)
            .share_mode(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0)
            .open(self.path_for(key));
        file.is_ok_and(|f| f.set_modified(SystemTime::now()).is_ok())
    }

    /// A log of values, one JSON document per line, that grows without being rewritten. Always an array; damaged
    /// lines are skipped (`cache_lines`).
    pub fn lines(&self, key: &str) -> Json {
        let mut result = Json::array();
        let _g = self.guard();
        if let Some(data) = read_file(&self.path_for(key)) {
            for line in data.split(|&c| c == b'\n') {
                if !line.is_empty()
                    && let Some(value) = Json::parse(line)
                {
                    result.push(value);
                }
            }
        }
        result
    }

    /// Adds the values of an array to the log (`cache_append`).
    pub fn append(&self, values: &Json, key: &str) -> bool {
        let bytes = log_bytes(values);
        let _g = self.guard();
        let path = self.path_for(key);
        if fs::symlink_metadata(&path).is_err() {
            return self.write_atomic(&path, &bytes);
        }
        let Ok(mut file) = OpenOptions::new().append(true).share_mode(FILE_SHARE_READ.0).open(&path) else { return false };
        bytes.is_empty() || file.write_all(&bytes).is_ok()
    }

    /// Starts the log over with the values of an array (`cache_replace`).
    pub fn replace(&self, values: &Json, key: &str) -> bool {
        let bytes = log_bytes(values);
        let _g = self.guard();
        self.write_atomic(&self.path_for(key), &bytes)
    }

    pub fn remove(&self, key: &str) {
        let _g = self.guard();
        let _ = fs::remove_file(self.path_for(key));
    }

    /// The files of the directory, with when each was last written.
    fn entries(&self) -> Vec<(PathBuf, SystemTime)> {
        let Ok(dir) = fs::read_dir(&self.directory) else { return Vec::new() };
        dir.filter_map(Result::ok)
            .filter_map(|e| {
                let meta = e.metadata().ok()?;
                (!meta.is_dir()).then(|| (e.path(), meta.modified().unwrap_or(UNIX_EPOCH)))
            })
            .collect()
    }

    /// Deletes every file of the directory, and the directory (`cache_remove_all`).
    pub fn remove_all(&self) {
        let _g = self.guard();
        for (path, _) in self.entries() {
            let _ = fs::remove_file(path);
        }
        let _ = fs::remove_dir(&self.directory);
    }

    /// Drops entries nothing has written for more than `age_seconds` before `now` (seconds since 1970), such as
    /// transcripts of conversations never reopened. The directory stays (`cache_prune`).
    pub fn prune(&self, age_seconds: f64, now: i64) {
        let _g = self.guard();
        for (path, modified) in self.entries() {
            if (now - unix_seconds(modified)) as f64 > age_seconds {
                let _ = fs::remove_file(path);
            }
        }
    }
}

/// Seconds since 1970 now, for [`DiskCache::prune`].
pub fn cache_now() -> i64 {
    unix_seconds(SystemTime::now())
}
