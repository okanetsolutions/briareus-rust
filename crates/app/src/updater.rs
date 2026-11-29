//! Port of app/updater.c: keeps Briareus up to date from its GitHub releases (`briareus_core::update`): a check shortly
//! after launch and every six hours, and, unless turned off, the new executable downloaded and swapped in to run from
//! the next start. The sidebar's version shows when one is waiting and opens the menu to check now, install, restart or
//! turn the automatic updates off.
//!
//! The state and its transitions are plain methods on [`Updater`], so tests drive them with an injected fetch and
//! install ([`job_work_with`]) and never reach the network, the registry, a timer or a dialog.

use crate::app;
use crate::pane::Pane;
use crate::store;
use crate::theme::open_web_url;
use briareus_core::credentials::{settings_read_auto_update, settings_write_auto_update};
use briareus_core::strutil::utf8_to_wide;
use briareus_core::update::{
    UpdateFetch, UpdateRelease, update_check_with, update_cleanup, update_download_with, update_install, update_newer,
    update_winhttp_fetch,
};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, KillTimer, MENU_ITEM_FLAGS, MF_CHECKED, MF_GRAYED, MF_SEPARATOR,
    MF_STRING, PostMessageW, SetTimer, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_RETURNCMD, TrackPopupMenu, WM_CLOSE,
};
use windows::core::PCWSTR;

/// This build's version (C `APP_VERSION_STRING`).
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

const FIRST_CHECK_MS: u32 = 15 * 1000;
const CHECK_EVERY_MS: u32 = 6 * 60 * 60 * 1000;

pub(crate) const ITEM_RESTART: usize = 1;
pub(crate) const ITEM_INSTALL: usize = 2;
pub(crate) const ITEM_CHECK: usize = 3;
pub(crate) const ITEM_AUTO: usize = 4;
pub(crate) const ITEM_NOTES: usize = 5;

/// The updater's state (C's static `U`).
#[derive(Default)]
pub(crate) struct Updater {
    /// As launched, which names the new build once an update moved the running file aside; empty when unknown.
    pub exe: PathBuf,
    pub busy: bool,
    pub installing: bool,
    pub latest: Option<UpdateRelease>,
    pub newer: bool,
    /// The latest release is in place and runs from the next start.
    pub ready: bool,
    /// What the last check or install ran into.
    pub error: Option<String>,
    /// A release that could not be installed is not downloaded again on its own.
    pub failed_version: Option<String>,
    pub checked: bool,
    timer: usize,
    pub restart: bool,
}

/// One check, and maybe an install, on a worker (C `Job`). `release` is set when the check succeeded (C `ok`).
#[derive(Debug, Default)]
pub(crate) struct Job {
    pub install: bool,
    pub manual: bool,
    pub exe: PathBuf,
    pub release: Option<UpdateRelease>,
    pub newer: bool,
    pub installed: bool,
    pub error: Option<String>,
}

/// What a check asked for from the menu ended in, said in a dialog (C `report`).
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Report {
    /// Restart now? (the version installed)
    Installed(String),
    /// An alert: title and the error.
    Failed(&'static str, String),
    UpToDate,
    /// Install it now? (the version available)
    Available(String),
}

/// A menu line: its id (0 for the status and the separator), text, and state.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct MenuItem {
    pub id: usize,
    pub text: String,
    pub grayed: bool,
    pub checked: bool,
    pub separator: bool,
}

impl MenuItem {
    fn new(id: usize, text: impl Into<String>, grayed: bool) -> MenuItem {
        MenuItem { id, text: text.into(), grayed, checked: false, separator: false }
    }
}

/// Puts the downloaded executable in place of the one at the path (`update_install` outside tests).
pub(crate) type UpdateInstall<'a> = &'a dyn Fn(&Path, &[u8]) -> Result<(), String>;

/// The check and, when asked and newer, the download and install, through `get` and `install` (C `job_work`).
pub(crate) fn job_work_with(job: &mut Job, get: UpdateFetch<'_>, install: UpdateInstall<'_>) {
    let release = match update_check_with(get) {
        Ok(r) => r,
        Err(e) => {
            job.error = Some(e);
            return;
        }
    };
    job.newer = update_newer(&release.version, APP_VERSION);
    let want = job.newer && job.install;
    if want {
        match update_download_with(get, &release) {
            Ok(bytes) => match install(&job.exe, &bytes) {
                Ok(()) => job.installed = true,
                Err(e) => job.error = Some(e),
            },
            Err(e) => job.error = Some(e),
        }
    }
    job.release = Some(release);
}

impl Updater {
    fn latest_version(&self) -> &str {
        self.latest.as_ref().map_or("", |r| r.version.as_str())
    }

    /// Starts a job unless one runs or an update is in place; `auto_setting` is "Install updates automatically"
    /// (the first half of C `start_job`).
    pub fn begin_job(&mut self, install: bool, manual: bool, auto_setting: bool) -> Option<Job> {
        if self.busy || self.ready {
            return None;
        }
        // An automatic install that failed waits for the next release, or for Install in the menu.
        let failed_this = self.failed_version.is_some() && self.latest.is_some() && self.failed_version.as_deref() == Some(self.latest_version());
        let automatic = auto_setting && !failed_this;
        self.busy = true;
        self.installing = install;
        Some(Job { install: install || automatic, manual, exe: self.exe.clone(), ..Job::default() })
    }

    /// Takes in what a job found (C `job_done`, without the repaint, the next check and the dialog). The report is
    /// for a job asked for from the menu.
    pub fn finish_job(&mut self, mut job: Job) -> Option<Report> {
        self.busy = false;
        self.installing = false;
        self.checked = true;
        self.error = job.error.take();
        if let Some(release) = job.release.take() {
            self.latest = Some(release);
            self.newer = job.newer;
        }
        if job.installed {
            self.ready = true;
        } else if job.install && job.newer && self.error.is_some() {
            self.failed_version = Some(self.latest_version().to_string());
        }
        job.manual.then(|| self.report(&job))
    }

    fn report(&self, job: &Job) -> Report {
        if job.installed {
            Report::Installed(self.latest_version().to_string())
        } else if let Some(error) = &self.error {
            let title = if job.install && job.newer { "Briareus could not be updated" } else { "Could not check for updates" };
            Report::Failed(title, error.clone())
        } else if !job.newer {
            Report::UpToDate
        } else {
            Report::Available(self.latest_version().to_string())
        }
    }

    /// The sidebar's version label: this build's, or the waiting release's with the highlight (C `updater_label`).
    pub fn label(&self) -> (String, bool) {
        let highlight = self.latest.is_some() && (self.ready || self.newer);
        if highlight {
            (format!("\u{2191} v{}", self.latest_version()), true)
        } else {
            (format!("v{APP_VERSION}"), false)
        }
    }

    /// The menu's first, grayed line (C `status_line`).
    pub fn status_line(&self) -> String {
        if self.busy {
            return if self.installing { "Updating Briareus\u{2026}" } else { "Checking for updates\u{2026}" }.to_string();
        }
        if self.ready {
            return format!("Briareus {} is installed: restart to use it", self.latest_version());
        }
        if let Some(error) = &self.error {
            // A long reason is cut on a character boundary, the menu being one line.
            if error.len() <= 90 {
                return error.clone();
            }
            let mut cut = 87;
            while cut > 0 && !error.is_char_boundary(cut) {
                cut -= 1;
            }
            return format!("{}\u{2026}", &error[..cut]);
        }
        if self.newer {
            return format!("Briareus {} is available", self.latest_version());
        }
        if self.checked {
            return format!("Briareus {APP_VERSION} is up to date");
        }
        format!("Briareus {APP_VERSION}")
    }

    /// The menu's lines (the items of C `updater_menu`).
    pub fn menu_items(&self, automatic: bool) -> Vec<MenuItem> {
        let mut items = vec![MenuItem::new(0, self.status_line(), true), MenuItem { separator: true, ..MenuItem::new(0, "", false) }];
        if self.ready {
            items.push(MenuItem::new(ITEM_RESTART, "Restart to update", false));
        } else if self.newer {
            items.push(MenuItem::new(ITEM_INSTALL, format!("Install {}", self.latest_version()), self.busy));
        }
        items.push(MenuItem::new(ITEM_CHECK, "Check for updates now", self.busy || self.ready || self.exe.as_os_str().is_empty()));
        items.push(MenuItem { checked: automatic, ..MenuItem::new(ITEM_AUTO, "Install updates automatically", false) });
        if self.latest.as_ref().is_some_and(|r| r.page.is_some()) {
            items.push(MenuItem::new(ITEM_NOTES, "Release notes\u{2026}", false));
        }
        items
    }
}

thread_local! {
    static U: RefCell<Updater> = RefCell::new(Updater::default());
}

fn with<R>(f: impl FnOnce(&mut Updater) -> R) -> R {
    U.with(|u| f(&mut u.borrow_mut()))
}

fn repaint() {
    if let Some(sidebar) = app::sidebar_pane() {
        sidebar.footer_changed();
    }
}

fn restart() {
    with(|u| u.restart = true);
    // SAFETY: a message to our own main window.
    unsafe {
        let _ = PostMessageW(Some(app::window()), WM_CLOSE, WPARAM(0), LPARAM(0));
    }
}

/// The close the restart asked for was turned down (C `updater_restart_cancelled`).
pub fn restart_cancelled() {
    with(|u| u.restart = false);
}

/// After the main window closed: starts the updated executable when a restart was asked for
/// (C `updater_relaunch_if_asked`).
pub fn relaunch_if_asked() {
    let Some(exe) = with(|u| (u.restart && !u.exe.as_os_str().is_empty()).then(|| u.exe.clone())) else { return };
    let _ = std::process::Command::new(exe).spawn();
}

// MARK: - Checking

fn job_work(job: &mut Job) {
    job_work_with(job, &update_winhttp_fetch, &update_install);
}

fn job_done(job: Job) {
    let report = with(|u| u.finish_job(job));
    repaint();
    // Once an update is in place the running file is the backup, which another one could not replace: no more checks.
    if !with(|u| u.ready) {
        schedule(CHECK_EVERY_MS);
    }
    match report {
        Some(Report::Installed(version)) => {
            let title = format!("Briareus {version} is installed");
            let message = "Restart Briareus now to use it? Otherwise it starts the next time you open Briareus.";
            if app::confirm(&title, message, Some("Restart now"), false) {
                restart();
            }
        }
        Some(Report::Failed(title, error)) => app::alert(title, &error),
        Some(Report::UpToDate) => app::alert("Briareus is up to date", &format!("Version {APP_VERSION} is the latest release.")),
        Some(Report::Available(version)) => {
            let title = format!("Briareus {version} is available");
            if app::confirm(&title, "Download and install it now? It runs once Briareus restarts.", Some("Install"), false) {
                start_job(true, true);
            }
        }
        None => {}
    }
}

/// Checks, and installs a newer release when asked to or when automatic updates are on (C `start_job`).
fn start_job(install: bool, manual: bool) {
    if with(|u| u.busy || u.ready) {
        return;
    }
    let automatic = settings_read_auto_update();
    let Some(mut job) = with(|u| u.begin_job(install, manual, automatic)) else { return };
    repaint();
    store::async_run(
        move || {
            job_work(&mut job);
            job
        },
        job_done,
    );
}

unsafe extern "system" fn timer_fired(_hwnd: HWND, _msg: u32, id: usize, _tick: u32) {
    // SAFETY: a thread timer this module set.
    let _ = unsafe { KillTimer(None, id) };
    with(|u| {
        if id == u.timer {
            u.timer = 0;
        }
    });
    start_job(false, false);
}

fn schedule(ms: u32) {
    let old = with(|u| std::mem::take(&mut u.timer));
    // SAFETY: thread timers this module owns.
    let timer = unsafe {
        if old != 0 {
            let _ = KillTimer(None, old);
        }
        SetTimer(None, 0, ms, Some(timer_fired))
    };
    with(|u| u.timer = timer);
}

/// Called once the main window exists: removes what the last update left behind and schedules the first check
/// (C `updater_start`).
pub fn start() {
    let Ok(exe) = std::env::current_exe() else {
        with(|u| u.exe = PathBuf::new());
        return;
    };
    with(|u| u.exe = exe.clone());
    // The backup the last update left: the process that ran from it may still be closing, so it is tried for a while.
    store::async_run(
        move || {
            for _ in 0..20 {
                if update_cleanup(&exe) {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(500));
            }
        },
        |()| {},
    );
    schedule(FIRST_CHECK_MS);
}

// MARK: - Sidebar

/// The sidebar's version label: this build's, or the waiting release's with the highlight set (C `updater_label`).
pub fn label() -> (String, bool) {
    with(|u| u.label())
}

/// The updates menu, at a point in `pane`'s client coordinates (C `updater_menu`).
pub fn menu(pane: &Pane, pt: POINT) {
    let automatic = settings_read_auto_update();
    let items = with(|u| u.menu_items(automatic));
    let owner = pane.hwnd();
    let mut at = pt;
    // SAFETY: a popup menu made, tracked and destroyed here, owned by our own pane; no borrow is held across the
    // menu's modal loop.
    let chosen = unsafe {
        let Ok(menu) = CreatePopupMenu() else { return };
        for item in &items {
            if item.separator {
                let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
                continue;
            }
            let mut flags: MENU_ITEM_FLAGS = MF_STRING;
            if item.grayed {
                flags |= MF_GRAYED;
            }
            if item.checked {
                flags |= MF_CHECKED;
            }
            let text = utf8_to_wide(&item.text);
            let _ = AppendMenuW(menu, flags, item.id, PCWSTR(text.as_ptr()));
        }
        let _ = ClientToScreen(owner, &mut at);
        let chosen = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_LEFTALIGN | TPM_BOTTOMALIGN, at.x, at.y, None, owner, None);
        let _ = DestroyMenu(menu);
        chosen.0 as usize
    };
    match chosen {
        ITEM_RESTART => restart(),
        ITEM_INSTALL => start_job(true, true),
        ITEM_CHECK => start_job(false, true),
        ITEM_AUTO => {
            settings_write_auto_update(!automatic);
            // Turned on with a release already waiting: it is fetched now rather than at the next check.
            if !automatic && with(|u| u.newer) {
                start_job(true, false);
            }
        }
        ITEM_NOTES => {
            if let Some(page) = with(|u| u.latest.as_ref().and_then(|r| r.page.clone())) {
                open_web_url(&page);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    //! No C suite covers app/updater.c; these drive its state with an injected fetch and install.
    use super::*;
    use briareus_core::update::{FetchReply, UPDATE_LATEST_URL, update_sha256};
    use std::cell::Cell;

    const DOWNLOAD: &str = "https://github.com/okanetsolutions/briareus-windows-rs/releases/download/v99.0.0/Briareus.exe";

    fn exe_bytes() -> Vec<u8> {
        b"MZ fake executable".to_vec()
    }

    fn release_json(version: &str) -> String {
        let bytes = exe_bytes();
        format!(
            r#"{{"tag_name":"v{version}","html_url":"https://github.com/okanetsolutions/briareus-windows-rs/releases/tag/v{version}","assets":[{{"name":"Briareus.exe","browser_download_url":"{DOWNLOAD}","size":{},"digest":"sha256:{}"}}]}}"#,
            bytes.len(),
            update_sha256(&bytes).unwrap()
        )
    }

    fn ok(body: &[u8]) -> Result<FetchReply, Option<String>> {
        Ok(FetchReply { status: 200, location: None, body: body.to_vec() })
    }

    /// A fetch answering the latest release with `version` and the download with the matching bytes.
    fn stub(version: &'static str) -> impl Fn(&str, &str) -> Result<FetchReply, Option<String>> {
        move |url: &str, _accept: &str| {
            if url == UPDATE_LATEST_URL {
                ok(release_json(version).as_bytes())
            } else if url == DOWNLOAD {
                ok(&exe_bytes())
            } else {
                Err(None)
            }
        }
    }

    fn updater() -> Updater {
        Updater { exe: PathBuf::from(r"C:\Briareus\Briareus.exe"), ..Updater::default() }
    }

    fn never_install(_: &Path, _: &[u8]) -> Result<(), String> {
        panic!("nothing should be installed")
    }

    fn run(u: &mut Updater, install: bool, manual: bool, auto: bool, version: &'static str, installer: UpdateInstall<'_>) -> Option<Report> {
        let mut job = u.begin_job(install, manual, auto).expect("a job starts");
        assert!(u.busy);
        assert_eq!(u.status_line(), if install { "Updating Briareus\u{2026}" } else { "Checking for updates\u{2026}" });
        let get = stub(version);
        job_work_with(&mut job, &get, installer);
        u.finish_job(job)
    }

    #[test]
    fn label_before_any_check_is_this_build() {
        let u = updater();
        assert_eq!(u.label(), (format!("v{APP_VERSION}"), false));
        assert_eq!(u.status_line(), format!("Briareus {APP_VERSION}"));
    }

    #[test]
    fn manual_check_up_to_date() {
        let mut u = updater();
        let report = run(&mut u, false, true, false, "0.0.1", &never_install);
        assert_eq!(report, Some(Report::UpToDate));
        assert!(!u.busy && u.checked && !u.newer);
        assert_eq!(u.label(), (format!("v{APP_VERSION}"), false));
        assert_eq!(u.status_line(), format!("Briareus {APP_VERSION} is up to date"));
    }

    #[test]
    fn newer_release_without_auto_install_is_offered() {
        let mut u = updater();
        let report = run(&mut u, false, true, false, "99.0.0", &never_install);
        assert_eq!(report, Some(Report::Available("99.0.0".into())));
        assert_eq!(u.label(), ("\u{2191} v99.0.0".into(), true));
        assert_eq!(u.status_line(), "Briareus 99.0.0 is available");
        let items = u.menu_items(false);
        let ids: Vec<usize> = items.iter().map(|i| i.id).collect();
        assert_eq!(ids, [0, 0, ITEM_INSTALL, ITEM_CHECK, ITEM_AUTO, ITEM_NOTES]);
        assert_eq!(items[2].text, "Install 99.0.0");
        assert!(!items[4].checked);
    }

    #[test]
    fn automatic_check_installs_and_stops_checking() {
        let mut u = updater();
        let installed = Cell::new(false);
        let install = |exe: &Path, bytes: &[u8]| {
            assert_eq!(exe, Path::new(r"C:\Briareus\Briareus.exe"));
            assert_eq!(bytes, exe_bytes());
            installed.set(true);
            Ok(())
        };
        let report = run(&mut u, false, false, true, "99.0.0", &install);
        assert_eq!(report, None, "a scheduled check says nothing");
        assert!(installed.get() && u.ready);
        assert_eq!(u.status_line(), "Briareus 99.0.0 is installed: restart to use it");
        assert!(u.begin_job(false, true, true).is_none(), "no more checks once an update is in place");
        let items = u.menu_items(true);
        assert_eq!(items[2].id, ITEM_RESTART);
        assert!(items[3].grayed, "Check for updates now is off");
        assert!(items[4].checked);
    }

    #[test]
    fn failed_install_is_not_retried_automatically() {
        let mut u = updater();
        let fail = |_: &Path, _: &[u8]| Err("Briareus.exe could not be moved aside.".to_string());
        let report = run(&mut u, true, true, true, "99.0.0", &fail);
        assert_eq!(report, Some(Report::Failed("Briareus could not be updated", "Briareus.exe could not be moved aside.".into())));
        assert_eq!(u.failed_version.as_deref(), Some("99.0.0"));
        // The next scheduled check only checks, the same release having failed.
        let job = u.begin_job(false, false, true).unwrap();
        assert!(!job.install);
        u.busy = false;
        // Install in the menu still tries it.
        assert!(u.begin_job(true, true, true).unwrap().install);
    }

    #[test]
    fn check_error_is_reported_and_cut_for_the_menu() {
        let mut u = updater();
        let mut job = u.begin_job(false, true, false).unwrap();
        let fail = |_: &str, _: &str| Ok(FetchReply { status: 429, location: None, body: Vec::new() });
        job_work_with(&mut job, &fail, &never_install);
        let report = u.finish_job(job);
        let limited = "GitHub is limiting update checks from this network. Try again later.";
        assert_eq!(report, Some(Report::Failed("Could not check for updates", limited.into())));
        assert_eq!(u.status_line(), limited);
        assert!(u.latest.is_none() && u.failed_version.is_none());
        u.error = Some(format!("{}\u{00e9}{}", "a".repeat(86), "b".repeat(10)));
        let line = u.status_line();
        assert_eq!(line, format!("{}\u{2026}", "a".repeat(86)), "cut before the split character");
    }

    #[test]
    fn busy_menu_grays_install_and_check() {
        let mut u = updater();
        run(&mut u, false, false, false, "99.0.0", &never_install);
        assert!(u.begin_job(true, true, false).is_some());
        let items = u.menu_items(false);
        assert!(items[2].grayed && items[3].grayed);
        assert!(u.begin_job(false, true, false).is_none(), "one job at a time");
    }

    #[test]
    fn unknown_exe_grays_check() {
        let u = Updater::default();
        let check = u.menu_items(false).into_iter().find(|i| i.id == ITEM_CHECK).unwrap();
        assert!(check.grayed);
    }

    #[test]
    fn restart_cancelled_forgets_the_restart() {
        with(|u| u.restart = true);
        restart_cancelled();
        assert!(!with(|u| u.restart));
    }
}
