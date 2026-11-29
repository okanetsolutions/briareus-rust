//! An opt-in timing trace for diagnosing slow screens: with `BRIAREUS_TRACE=1` in the environment, lines go to
//! `%TEMP%\briareus-trace.log` with the milliseconds since the first one. Only operation and screen names are written,
//! never arguments, answers or tokens. Off (and free) otherwise.

use std::io::Write;
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

struct Log {
    start: Instant,
    file: Mutex<std::fs::File>,
}

static LOG: OnceLock<Option<Log>> = OnceLock::new();

fn log() -> Option<&'static Log> {
    LOG.get_or_init(|| {
        let on = std::env::var_os("BRIAREUS_TRACE").is_some_and(|v| !v.is_empty() && v != "0");
        if !on || cfg!(test) {
            return None;
        }
        let path = std::env::temp_dir().join("briareus-trace.log");
        std::fs::File::create(path).ok().map(|file| Log { start: Instant::now(), file: Mutex::new(file) })
    })
    .as_ref()
}

/// Whether tracing is on.
pub fn enabled() -> bool {
    log().is_some()
}

/// Writes one line; use the [`trace!`](crate::trace!) macro.
pub fn write(args: std::fmt::Arguments<'_>) {
    let Some(log) = log() else { return };
    let ms = log.start.elapsed().as_secs_f64() * 1000.0;
    let thread = std::thread::current().id();
    if let Ok(mut file) = log.file.lock() {
        let _ = writeln!(file, "{ms:10.1} ms  {thread:?}  {args}");
    }
}

/// `trace!("…", …)`: a line in the trace when `BRIAREUS_TRACE` is set.
#[macro_export]
macro_rules! trace {
    ($($t:tt)*) => {
        if $crate::trace::enabled() {
            $crate::trace::write(format_args!($($t)*));
        }
    };
}
