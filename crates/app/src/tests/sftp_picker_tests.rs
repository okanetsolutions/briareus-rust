//! Port of tests/app_sftp_picker_tests.c: a cancelled file picker balances the app's modal scope and uploads nothing.
//! The C test swaps app_modal_begin/end, GetOpenFileNameW, CommDlgExtendedError and sftp_upload with `#define`s; here
//! they are the upload module's [`Hooks`].

use crate::app;
use crate::project::sftp::upload::{Hooks, set_hooks, upload_files};
use crate::sftp_session::SessionId;
use std::cell::Cell;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Controls::Dialogs::OPENFILENAMEW;

thread_local! {
    static DEPTH: Cell<i32> = const { Cell::new(0) };
    static BEGINS: Cell<i32> = const { Cell::new(0) };
    static ENDS: Cell<i32> = const { Cell::new(0) };
    static UPLOADS: Cell<i32> = const { Cell::new(0) };
}

fn bump(c: &'static std::thread::LocalKey<Cell<i32>>, by: i32) {
    c.with(|c| c.set(c.get() + by));
}
fn get(c: &'static std::thread::LocalKey<Cell<i32>>) -> i32 {
    c.with(Cell::get)
}

fn begin(owner: HWND) {
    bump(&DEPTH, 1);
    bump(&BEGINS, 1);
    app::modal_begin(owner);
}
fn end() {
    assert_eq!(get(&DEPTH), 1);
    bump(&DEPTH, -1);
    bump(&ENDS, 1);
    app::modal_end();
}
fn cancel_picker(_args: &mut OPENFILENAMEW) -> bool {
    assert_eq!(get(&DEPTH), 1);
    false
}
fn no_error() -> u32 {
    0
}
fn no_upload(_s: SessionId, _path: &str, _folder: &str, _dir: bool) {
    bump(&UPLOADS, 1);
}

#[test]
fn sftp_file_picker_cancellation_balances_modal_scope_without_uploads() {
    let before = set_hooks(Some(Hooks { modal_begin: begin, modal_end: end, open_files: cancel_picker, extended_error: no_error, upload: no_upload }));
    upload_files(HWND::default(), None, "/not-contacted");
    set_hooks(before);
    assert_eq!(get(&BEGINS), 1);
    assert_eq!(get(&ENDS), 1);
    assert_eq!(get(&DEPTH), 0);
    assert_eq!(get(&UPLOADS), 0);
}
