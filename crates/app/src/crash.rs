//! Port of app/crash.c: unhandled-exception reports and a minidump under %LOCALAPPDATA%\Okanet\Briareus\Crashes,
//! written with dbghelp from a fresh thread. `crash_init` installs the filter first thing in `app::run`.
//!
//! A crash leaves `crash-YYYYMMDD-HHMMSS-mmm-<pid>.txt` (the version, process, thread, exception code and address, then
//! whether the minidump was saved) beside `crash-…-<pid>.dmp`. The thread that writes them is started at
//! `crash_init` and waits: a crashed thread's stack and heap cannot be trusted to do the work, so it only wakes the
//! writer and waits for it, a bounded time.

use std::io::Write as _;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, Ordering};
use windows::Win32::Foundation::{CloseHandle, GENERIC_WRITE, HANDLE};
use windows::Win32::Storage::FileSystem::{
    CREATE_NEW, CreateFileW, DeleteFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_MODE, FILE_SHARE_READ, FlushFileBuffers,
    GetFileAttributesW, INVALID_FILE_ATTRIBUTES, WriteFile,
};
use windows::Win32::System::Diagnostics::Debug::{
    EXCEPTION_CONTINUE_SEARCH, EXCEPTION_POINTERS, MINIDUMP_EXCEPTION_INFORMATION, MiniDumpNormal, MiniDumpWriteDump,
    SetUnhandledExceptionFilter,
};
use windows::Win32::System::Threading::{
    CreateEventW, GetCurrentProcess, GetCurrentProcessId, GetCurrentThreadId, INFINITE, SetEvent, WaitForSingleObject,
};
use windows::core::PCWSTR;

const MAX_PATH: usize = 260;

/// What `crash_init` prepared: the two files' NUL-terminated paths and the events between the filter and the writer.
struct Crash {
    report_path: Vec<u16>,
    dump_path: Vec<u16>,
    /// HANDLEs, kept as integers so the statics are Sync; they live as long as the process.
    requested: isize,
    finished: isize,
}

static CRASH: OnceLock<Crash> = OnceLock::new();
static HANDLING: AtomicBool = AtomicBool::new(false);
static THREAD_ID: AtomicU32 = AtomicU32::new(0);
static POINTERS: AtomicPtr<EXCEPTION_POINTERS> = AtomicPtr::new(std::ptr::null_mut());

fn handle(raw: isize) -> HANDLE {
    HANDLE(raw as *mut core::ffi::c_void)
}

/// Formats into a stack buffer, as the C's snprintf: the writer allocates nothing once it is woken.
fn format_into(buf: &mut [u8], args: std::fmt::Arguments<'_>) -> Option<usize> {
    let total = buf.len();
    let mut rest = &mut buf[..];
    rest.write_fmt(args).ok()?;
    Some(total - rest.len())
}

/// The writer thread: waits for a crash, then writes the report and the minidump.
fn write_report(crash: &'static Crash) {
    // SAFETY: the events and paths were made by crash_init and are never closed; the exception pointers are the
    // crashed thread's, which waits in `unhandled` while they are read.
    unsafe {
        WaitForSingleObject(handle(crash.requested), INFINITE);
        let pointers = POINTERS.load(Ordering::Acquire);
        let thread_id = THREAD_ID.load(Ordering::Acquire);
        let (code, address) = if pointers.is_null() || (*pointers).ExceptionRecord.is_null() {
            (0u32, 0usize)
        } else {
            let record = &*(*pointers).ExceptionRecord;
            (record.ExceptionCode.0 as u32, record.ExceptionAddress as usize)
        };
        let mut text = [0u8; 1024];
        let length = format_into(
            &mut text,
            format_args!(
                "Briareus {}\r\nProcess: {}\r\nThread: {}\r\nException: 0x{:08X}\r\nAddress: {:016X}\r\n",
                env!("CARGO_PKG_VERSION"),
                GetCurrentProcessId(),
                thread_id,
                code,
                address
            ),
        );
        let report = CreateFileW(
            PCWSTR(crash.report_path.as_ptr()),
            GENERIC_WRITE.0,
            FILE_SHARE_READ,
            None,
            CREATE_NEW,
            FILE_ATTRIBUTE_NORMAL,
            None,
        )
        .ok();
        if let (Some(report), Some(length)) = (report, length) {
            let _ = WriteFile(report, Some(&text[..length]), None, None);
            let _ = FlushFileBuffers(report);
        }
        let file = CreateFileW(PCWSTR(crash.dump_path.as_ptr()), GENERIC_WRITE.0, FILE_SHARE_MODE(0), None, CREATE_NEW, FILE_ATTRIBUTE_NORMAL, None);
        let (dumped, error) = match file {
            Ok(file) => {
                let info = MINIDUMP_EXCEPTION_INFORMATION { ThreadId: thread_id, ExceptionPointers: pointers, ClientPointers: false.into() };
                let result = MiniDumpWriteDump(GetCurrentProcess(), GetCurrentProcessId(), file, MiniDumpNormal, Some(&info), None, None);
                let _ = CloseHandle(file);
                if result.is_err() {
                    let _ = DeleteFileW(PCWSTR(crash.dump_path.as_ptr()));
                }
                (result.is_ok(), result.err().map_or(0, |e| (e.code().0 as u32) & 0xFFFF))
            }
            Err(e) => (false, (e.code().0 as u32) & 0xFFFF),
        };
        if let Some(report) = report {
            let state = if dumped { "saved" } else { "failed" };
            if let Some(length) = format_into(&mut text, format_args!("Minidump: {state} (error {error})\r\n")) {
                let _ = WriteFile(report, Some(&text[..length]), None, None);
            }
            let _ = CloseHandle(report);
        }
        let _ = SetEvent(handle(crash.finished));
    }
}

unsafe extern "system" fn unhandled(pointers: *const EXCEPTION_POINTERS) -> i32 {
    if HANDLING.swap(true, Ordering::AcqRel) {
        return EXCEPTION_CONTINUE_SEARCH;
    }
    let Some(crash) = CRASH.get() else { return EXCEPTION_CONTINUE_SEARCH };
    // SAFETY: the events live as long as the process; the pointers stay valid while this thread waits below.
    unsafe {
        THREAD_ID.store(GetCurrentThreadId(), Ordering::Release);
        POINTERS.store(pointers as *mut EXCEPTION_POINTERS, Ordering::Release);
        let _ = SetEvent(handle(crash.requested));
        // A damaged process can deadlock DbgHelp; let Windows terminate it after a bounded wait.
        WaitForSingleObject(handle(crash.finished), 15000);
    }
    EXCEPTION_CONTINUE_SEARCH
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Installs the unhandled-exception filter, with the crash files named for this run. Does nothing when the folder
/// cannot be made, and the second time.
pub fn crash_init() {
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::System::SystemInformation::GetSystemTime;
    use windows::Win32::UI::Shell::{FOLDERID_LocalAppData, KF_FLAG_DEFAULT, SHCreateDirectoryExW, SHGetKnownFolderPath};
    if CRASH.get().is_some() {
        return;
    }
    // SAFETY: the known folder's string is read and freed here; the others are plain Win32 calls with NUL-terminated
    // strings that outlive them.
    unsafe {
        let Ok(base) = SHGetKnownFolderPath(&FOLDERID_LocalAppData, KF_FLAG_DEFAULT, None) else { return };
        let base_text = base.to_string();
        CoTaskMemFree(Some(base.0 as *const core::ffi::c_void));
        let Ok(base_text) = base_text else { return };
        let directory = format!("{base_text}\\Okanet\\Briareus\\Crashes");
        let wdir = wide(&directory);
        if wdir.len() > MAX_PATH {
            return;
        }
        if SHCreateDirectoryExW(None, PCWSTR(wdir.as_ptr()), None) != 0 && GetFileAttributesW(PCWSTR(wdir.as_ptr())) == INVALID_FILE_ATTRIBUTES {
            return;
        }
        let now = GetSystemTime();
        let stem = format!(
            "{directory}\\crash-{:04}{:02}{:02}-{:02}{:02}{:02}-{:03}-{}",
            now.wYear,
            now.wMonth,
            now.wDay,
            now.wHour,
            now.wMinute,
            now.wSecond,
            now.wMilliseconds,
            GetCurrentProcessId()
        );
        let dump_path = wide(&format!("{stem}.dmp"));
        if dump_path.len() > MAX_PATH {
            return;
        }
        let report_path = wide(&format!("{stem}.txt"));
        let requested = CreateEventW(None, false, false, PCWSTR::null());
        let finished = CreateEventW(None, false, false, PCWSTR::null());
        let (Ok(requested), Ok(finished)) = (&requested, &finished) else {
            for h in [requested, finished].into_iter().flatten() {
                let _ = CloseHandle(h);
            }
            return;
        };
        let (requested, finished) = (*requested, *finished);
        let crash = Crash { report_path, dump_path, requested: requested.0 as isize, finished: finished.0 as isize };
        if CRASH.set(crash).is_err() {
            let _ = CloseHandle(requested);
            let _ = CloseHandle(finished);
            return;
        }
        let crash = CRASH.get().expect("set above");
        if std::thread::Builder::new().name("crash-report".into()).spawn(move || write_report(crash)).is_err() {
            return;
        }
        SetUnhandledExceptionFilter(Some(unhandled));
    }
}
