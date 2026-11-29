//! What Spotify (or, without it, whichever app Windows lists as playing) is playing, and its ⏮ ⏯ ⏭, through the
//! system's media sessions (Windows.Media.Control), and the Windows volume through Core Audio (port of app/media.c).
//! No Spotify account or Web API: the desktop app publishes its session to Windows.
//!
//! The sessions are read and driven on a thread of their own. Asynchronous calls are waited on by polling their
//! `Status()`, every wait bounded as the C bounds it. Volume is Core Audio's: the Windows volume of the default
//! speakers, as the taskbar's speaker sets it.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::Duration;
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession as Session, GlobalSystemMediaTransportControlsSessionManager as Manager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as PlaybackStatus,
};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{IMMDeviceEnumerator, MMDeviceEnumerator, eMultimedia, eRender};
use windows::Win32::System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};
use windows_core::HSTRING;

/// Posted to the window given to [`media_start`] when what is playing, or whether it plays, changes.
pub const WM_APP_MEDIA_CHANGED: u32 = WM_APP + 4;

/// The latest state, as copied by the watcher (C `MediaState`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MediaState {
    /// A media session is open.
    pub available: bool,
    /// And it is Spotify's.
    pub spotify: bool,
    pub playing: bool,
    pub can_previous: bool,
    pub can_toggle: bool,
    pub can_next: bool,
    /// The Windows volume below can be read and set.
    pub has_volume: bool,
    pub muted: bool,
    /// 0...1.
    pub volume: f32,
    pub title: String,
    pub artist: String,
}

/// `Mute` flips the mute; `Volume` is [`media_set_volume`]'s.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaCommand {
    Previous,
    Toggle,
    Next,
    Mute,
    Volume,
}

/// C's `char title[256]`: a string is cut below 256 bytes, at a character boundary.
const STRING_CAP: usize = 256;
/// C `g_pending[8]`.
const PENDING_CAP: usize = 8;
/// `AsyncStatus::Started` and `AsyncStatus::Completed`.
const ASYNC_STARTED: i32 = 0;
const ASYNC_COMPLETED: i32 = 1;

/// What the UI thread and the watcher share (C's globals under `g_lock`).
struct Shared {
    state: MediaState,
    /// The window told about changes, as an address (0 for none), since a window handle is not `Send`.
    notify: usize,
    pending: Vec<MediaCommand>,
    /// The latest volume asked for and not yet set, or -1.
    pending_volume: f32,
}

static SHARED: Mutex<Shared> = Mutex::new(Shared {
    state: MediaState {
        available: false,
        spotify: false,
        playing: false,
        can_previous: false,
        can_toggle: false,
        can_next: false,
        has_volume: false,
        muted: false,
        volume: 0.0,
        title: String::new(),
        artist: String::new(),
    },
    notify: 0,
    pending: Vec::new(),
    pending_volume: -1.0,
});

/// The running watcher (C `g_thread`): its quit flag and a channel that closes when it is out.
struct Watcher {
    quit: Arc<AtomicBool>,
    exited: Receiver<()>,
    thread: JoinHandle<()>,
}

static WATCHER: Mutex<Option<Watcher>> = Mutex::new(None);
static ACTIVE: AtomicBool = AtomicBool::new(true);
/// C `g_wake`, an auto-reset event.
static WAKE: (Mutex<bool>, Condvar) = (Mutex::new(false), Condvar::new());

fn shared() -> MutexGuard<'static, Shared> {
    SHARED.lock().unwrap_or_else(|e| e.into_inner())
}
fn watcher() -> MutexGuard<'static, Option<Watcher>> {
    WATCHER.lock().unwrap_or_else(|e| e.into_inner())
}
fn running() -> bool {
    watcher().is_some()
}

fn wake() {
    *WAKE.0.lock().unwrap_or_else(|e| e.into_inner()) = true;
    WAKE.1.notify_all();
}
/// Waits up to `timeout_ms` for [`wake`], then resets it.
fn wait_wake(timeout_ms: u64) {
    let guard = WAKE.0.lock().unwrap_or_else(|e| e.into_inner());
    let (mut guard, _) = WAKE
        .1
        .wait_timeout_while(guard, Duration::from_millis(timeout_ms), |set| !*set)
        .unwrap_or_else(|e| e.into_inner());
    *guard = false;
}

/// A string cut below [`STRING_CAP`] bytes at a character boundary.
fn capped(s: &HSTRING) -> String {
    let mut s = s.to_string_lossy();
    if s.len() >= STRING_CAP {
        let mut n = STRING_CAP - 1;
        while !s.is_char_boundary(n) {
            n -= 1;
        }
        s.truncate(n);
    }
    s
}

/// Waits for an asynchronous operation whose `Status()` `status` reads (`None` when that fails); whether it completed.
fn completed(quit: &AtomicBool, timeout_ms: u32, status: impl Fn() -> Option<i32>) -> bool {
    let mut current = ASYNC_STARTED;
    let mut waited = 0;
    while waited < timeout_ms && !quit.load(Ordering::SeqCst) {
        match status() {
            Some(ASYNC_STARTED) => {}
            Some(other) => {
                current = other;
                break;
            }
            None => break,
        }
        std::thread::sleep(Duration::from_millis(10));
        waited += 10;
    }
    current == ASYNC_COMPLETED
}

/// Spotify's session when it has one open, otherwise the one Windows calls current; and whether it is Spotify's.
fn pick_session(manager: &Manager) -> Option<(Session, bool)> {
    if let Ok(list) = manager.GetSessions() {
        let count = list.Size().unwrap_or(0);
        for i in 0..count {
            let Ok(session) = list.GetAt(i) else { continue };
            let app = session.SourceAppUserModelId().map(|s| capped(&s)).unwrap_or_default();
            if app.to_lowercase().contains("spotify") {
                return Some((session, true));
            }
        }
    }
    manager.GetCurrentSession().ok().map(|s| (s, false))
}

// MARK: - Volume

/// The Windows volume of the default speakers, creating the device enumerator on first use.
fn speaker_volume(devices: &mut Option<IMMDeviceEnumerator>) -> Option<IAudioEndpointVolume> {
    if devices.is_none() {
        // SAFETY: COM is initialized on this thread (the watcher's CoInitializeEx).
        *devices = unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }.ok();
    }
    let enumerator = devices.as_ref()?;
    // SAFETY: plain COM calls on live interfaces; Activate's activation parameters are optional.
    unsafe {
        let device = enumerator.GetDefaultAudioEndpoint(eRender, eMultimedia).ok()?;
        device.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None).ok()
    }
}

fn read_volume(devices: &mut Option<IMMDeviceEnumerator>, st: &mut MediaState) {
    let Some(v) = speaker_volume(devices) else { return };
    // SAFETY: plain COM calls on a live interface.
    let read = unsafe { v.GetMasterVolumeLevelScalar().and_then(|level| v.GetMute().map(|m| (level, m.as_bool()))) };
    if let Ok((level, muted)) = read {
        st.volume = level;
        st.has_volume = true;
        st.muted = muted;
    }
}

/// Sets the volume (0...1), which also unmutes, or with a negative level flips the mute.
fn apply_volume(devices: &mut Option<IMMDeviceEnumerator>, level: f32) {
    let Some(v) = speaker_volume(devices) else { return };
    // SAFETY: plain COM calls on a live interface; no event context.
    unsafe {
        if level >= 0.0 {
            let _ = v.SetMasterVolumeLevelScalar(level, std::ptr::null());
            let _ = v.SetMute(false, std::ptr::null());
        } else if let Ok(muted) = v.GetMute() {
            let _ = v.SetMute(!muted.as_bool(), std::ptr::null());
        }
    }
}

// MARK: - The watcher

fn read_state(manager: &Manager, devices: &mut Option<IMMDeviceEnumerator>, quit: &AtomicBool) -> MediaState {
    let mut st = MediaState::default();
    let Some((session, spotify)) = pick_session(manager) else { return st };
    st.spotify = spotify;
    st.available = true;
    read_volume(devices, &mut st);
    if let Ok(op) = session.TryGetMediaPropertiesAsync() {
        if completed(quit, 2000, || op.Status().ok().map(|s| s.0)) {
            if let Ok(props) = op.GetResults() {
                st.title = props.Title().map(|s| capped(&s)).unwrap_or_default();
                st.artist = props.Artist().map(|s| capped(&s)).unwrap_or_default();
                if st.artist.is_empty() {
                    st.artist = props.AlbumArtist().map(|s| capped(&s)).unwrap_or_default();
                }
            }
        }
    }
    if let Ok(playback) = session.GetPlaybackInfo() {
        if let Ok(status) = playback.PlaybackStatus() {
            st.playing = status == PlaybackStatus::Playing;
        }
        if let Ok(controls) = playback.Controls() {
            let get = |r: windows_core::Result<bool>| r.unwrap_or(false);
            st.can_previous = get(controls.IsPreviousEnabled());
            st.can_next = get(controls.IsNextEnabled());
            st.can_toggle = get(controls.IsPlayPauseToggleEnabled())
                || get(if st.playing { controls.IsPauseEnabled() } else { controls.IsPlayEnabled() });
        }
    }
    st
}

fn run_command(manager: &Manager, devices: &mut Option<IMMDeviceEnumerator>, command: MediaCommand, level: f32, quit: &AtomicBool) {
    if command == MediaCommand::Mute || command == MediaCommand::Volume {
        apply_volume(devices, if command == MediaCommand::Mute { -1.0 } else { level });
        return;
    }
    let Some((session, _)) = pick_session(manager) else { return };
    let playing = command == MediaCommand::Toggle
        && session.GetPlaybackInfo().and_then(|p| p.PlaybackStatus()).is_ok_and(|s| s == PlaybackStatus::Playing);
    let op = match command {
        MediaCommand::Previous => session.TrySkipPreviousAsync(),
        MediaCommand::Next => session.TrySkipNextAsync(),
        _ if playing => session.TryPauseAsync(),
        _ => session.TryPlayAsync(),
    };
    if let Ok(op) = op {
        completed(quit, 2000, || op.Status().ok().map(|s| s.0));
    }
}

fn open_manager(quit: &AtomicBool) -> Option<Manager> {
    let op = Manager::RequestAsync().ok()?;
    if !completed(quit, 5000, || op.Status().ok().map(|s| s.0)) {
        return None;
    }
    op.GetResults().ok()
}

/// The watcher's loop, owning every WinRT and COM object so they are released before COM is.
fn watch_sessions(quit: &AtomicBool) {
    let mut devices: Option<IMMDeviceEnumerator> = None;
    let Some(manager) = open_manager(quit) else { return };
    while !quit.load(Ordering::SeqCst) {
        let (pending, level) = {
            let mut s = shared();
            let pending = std::mem::take(&mut s.pending);
            let level = std::mem::replace(&mut s.pending_volume, -1.0);
            (pending, level)
        };
        if level >= 0.0 && !quit.load(Ordering::SeqCst) {
            run_command(&manager, &mut devices, MediaCommand::Volume, level, quit);
        }
        let mut transport = false;
        for &command in &pending {
            if quit.load(Ordering::SeqCst) {
                break;
            }
            run_command(&manager, &mut devices, command, 0.0, quit);
            transport |= command != MediaCommand::Mute;
        }
        // A player takes a moment to report what ⏮ ⏯ ⏭ did; a volume reads back at once.
        if transport {
            std::thread::sleep(Duration::from_millis(250));
        }
        let mut st = read_state(&manager, &mut devices, quit);
        let (changed, notify) = {
            let mut s = shared();
            // A drag that moved on since keeps showing where it is, not a level it passed through.
            if s.pending_volume >= 0.0 {
                st.volume = s.pending_volume;
                st.muted = false;
            }
            let changed = st != s.state;
            if changed {
                s.state = st;
            }
            (changed, s.notify)
        };
        if changed && notify != 0 {
            // SAFETY: posting to a window handle is safe even if it has gone; the result is only a failure.
            unsafe {
                let _ = PostMessageW(Some(HWND(notify as *mut _)), WM_APP_MEDIA_CHANGED, WPARAM(0), LPARAM(0));
            }
        }
        wait_wake(if ACTIVE.load(Ordering::SeqCst) { 1000 } else { 5000 });
    }
}

fn watch(quit: Arc<AtomicBool>) {
    // SAFETY: initializes COM for this thread, balanced below once every COM object is released.
    let initialized = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
    watch_sessions(&quit);
    if initialized {
        // SAFETY: balances the CoInitializeEx above; nothing COM is alive any more.
        unsafe { CoUninitialize() };
    }
}

// MARK: - API

/// Starts watching the media sessions on a thread of their own; nothing happens on a Windows without them.
pub fn media_start(notify: HWND) {
    let mut w = watcher();
    if w.is_some() {
        return;
    }
    shared().notify = notify.0 as usize;
    // A wake left from an earlier watcher would only cut its first wait short.
    *WAKE.0.lock().unwrap_or_else(|e| e.into_inner()) = false;
    let quit = Arc::new(AtomicBool::new(false));
    let theirs = quit.clone();
    let (tx, exited) = channel::<()>();
    let started = std::thread::Builder::new().name("media".to_string()).spawn(move || {
        // The channel closes when the thread is out, whatever ends it.
        let _exited = tx;
        watch(theirs);
    });
    if let Ok(thread) = started {
        *w = Some(Watcher { quit, exited, thread });
    }
}

pub fn media_stop() {
    let Some(w) = watcher().take() else { return };
    w.quit.store(true, Ordering::SeqCst);
    wake();
    // Every wait on the player is bounded, so the watcher is out within a few seconds; past that it is left to the exit.
    let _ = w.exited.recv_timeout(Duration::from_millis(3000));
    if w.thread.is_finished() {
        let _ = w.thread.join();
    }
    shared().notify = 0;
}

/// Reads every second while the app is in the foreground, every five otherwise.
pub fn media_set_active(active: bool) {
    let was = ACTIVE.swap(active, Ordering::SeqCst);
    if active && !was && running() {
        wake();
    }
}

/// The latest state, as copied by the watcher (the default before [`media_start`]).
pub fn media_state() -> MediaState {
    if !running() {
        return MediaState::default();
    }
    shared().state.clone()
}

/// Sends ⏮, ⏯ or ⏭ (or a mute) to the session shown; the state follows once the player has acted.
pub fn media_command(command: MediaCommand) {
    if !running() {
        return;
    }
    {
        let mut s = shared();
        if s.pending.len() < PENDING_CAP {
            s.pending.push(command);
        }
        // Shown at once; the watcher corrects it if the player did otherwise.
        if command == MediaCommand::Toggle {
            s.state.playing = !s.state.playing;
        }
        if command == MediaCommand::Mute {
            s.state.muted = !s.state.muted;
        }
    }
    wake();
}

/// Sets the Windows volume (0...1) of the default speakers and unmutes them.
pub fn media_set_volume(level: f32) {
    if !running() {
        return;
    }
    // Not `clamp`: as in the C, a NaN passes through and the watcher ignores it.
    #[allow(clippy::manual_clamp)]
    let level = if level < 0.0 {
        0.0
    } else if level > 1.0 {
        1.0
    } else {
        level
    };
    {
        let mut s = shared();
        // Only the latest level of a drag is set.
        s.pending_volume = level;
        s.state.volume = level;
        s.state.muted = false;
    }
    wake();
}
