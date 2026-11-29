//! Voice notes: the microphone through waveIn, AAC through Media Foundation, and the server's transcription
//! (port of app/voice.c). One voice note at a time: recorded from the microphone, transcribed by the server, its text
//! handed to a composer.
//!
//! A note's message-only window receives waveIn's buffers (`CALLBACK_WINDOW`). The window is mapped to the note in a
//! thread-local table rather than through `GWLP_USERDATA`, so its procedure reaches the note only weakly and only
//! while it exists. Encoding runs on a worker ([`store::async_run`]); a generation counter makes a stale encode, one
//! whose note was dropped or restarted since, do nothing.

use crate::store::{self, Request, Slot};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::{Rc, Weak};
use std::sync::Once;
use std::time::Instant;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Media::Audio::{
    CALLBACK_WINDOW, HWAVEIN, WAVE_FORMAT_PCM, WAVE_MAPPER, WAVEFORMATEX, WAVEHDR, WHDR_DONE, WHDR_PREPARED, waveInAddBuffer,
    waveInClose, waveInOpen, waveInPrepareHeader, waveInReset, waveInStart, waveInStop, waveInUnprepareHeader,
};
use windows::Win32::Media::MediaFoundation::{
    IMFAttributes, IMFByteStream, IMFSinkWriter, MF_MT_ALL_SAMPLES_INDEPENDENT, MF_MT_AUDIO_AVG_BYTES_PER_SECOND,
    MF_MT_AUDIO_BITS_PER_SAMPLE, MF_MT_AUDIO_BLOCK_ALIGNMENT, MF_MT_AUDIO_NUM_CHANNELS, MF_MT_AUDIO_SAMPLES_PER_SECOND,
    MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE, MF_TRANSCODE_CONTAINERTYPE, MF_VERSION, MFAudioFormat_AAC, MFAudioFormat_PCM,
    MFCreateAttributes, MFCreateMediaType, MFCreateMemoryBuffer, MFCreateSample, MFCreateSinkWriterFromURL,
    MFMediaType_Audio, MFSTARTUP_LITE, MFShutdown, MFStartup, MFTranscodeContainerType_MPEG4,
};
use windows::Win32::Media::{MM_WIM_DATA, MMSYSERR_ALLOCATED, MMSYSERR_BADDEVICEID, MMSYSERR_NODRIVER, MMSYSERR_NOERROR};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::SystemInformation::GetTickCount;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, HWND_MESSAGE, PostMessageW, RegisterClassW, WINDOW_EX_STYLE, WINDOW_STYLE,
    WNDCLASSW,
};
use windows_core::{HSTRING, PCWSTR, PSTR, w};

const SAMPLE_RATE: u32 = 44100;
const BUFFER_COUNT: usize = 4;
const BUFFER_SAMPLES: usize = (SAMPLE_RATE / 10) as usize;
const VOICE_CLASS: PCWSTR = w!("BriareusVoice");

/// Past this a note stops by itself and is transcribed: a forgotten microphone would record on.
pub const VOICE_LIMIT_SECONDS: i32 = 300;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VoiceState {
    Idle,
    Starting,
    Recording,
    Transcribing,
}

struct Inner {
    changed: Option<Rc<dyn Fn()>>,
    state: VoiceState,
    started: Instant,
    text: Option<String>,
    error: Option<String>,
    window: HWND,
    wave: Option<HWAVEIN>,
    /// Boxed so their addresses, which waveIn holds, stay put however the note moves.
    headers: Box<[WAVEHDR; BUFFER_COUNT]>,
    /// The memory the headers point into, while the microphone is open.
    buffers: Vec<Vec<i16>>,
    pcm: Vec<i16>,
    req: Slot,
    generation: u32,
}

type Shared = Rc<RefCell<Inner>>;

thread_local! {
    /// Each note's window, to the note (the window procedure's way back).
    static NOTES: RefCell<HashMap<isize, Weak<RefCell<Inner>>>> = RefCell::new(HashMap::new());
}

/// Runs the note's `changed` callback with no borrow held.
fn notify(shared: &Shared) {
    let changed = shared.borrow().changed.clone();
    if let Some(changed) = changed {
        changed();
    }
}

impl Inner {
    fn close_wave(&mut self) {
        let Some(wave) = self.wave.take() else { return };
        let size = size_of::<WAVEHDR>() as u32;
        // SAFETY: `wave` is the open device; the headers are ours and stay allocated until after waveInClose.
        unsafe {
            waveInStop(wave);
            waveInReset(wave);
            for h in self.headers.iter_mut() {
                if h.dwFlags & WHDR_PREPARED != 0 {
                    waveInUnprepareHeader(wave, h, size);
                }
            }
            waveInClose(wave);
        }
        // The device is closed: nothing points into the buffers any more.
        self.buffers.clear();
    }

    fn finish(&mut self) {
        self.close_wave();
        // Dropping the handle cancels the transcription.
        self.req = None;
        self.pcm = Vec::new();
        self.generation = self.generation.wrapping_add(1);
        self.state = VoiceState::Idle;
    }

    /// C `voice_proc`'s MM_WIM_DATA: keeps a filled buffer's samples and hands the buffer back while recording.
    fn wave_data(&mut self, header: *const WAVEHDR) {
        let Some(wave) = self.wave else { return };
        // Only a header of the open device, and only once per fill (a message left from an earlier recording finds
        // its header re-queued or the device closed).
        let Some(i) = self.headers.iter().position(|h| std::ptr::eq(h, header)) else { return };
        if self.buffers.len() != BUFFER_COUNT || self.headers[i].dwFlags & WHDR_DONE == 0 {
            return;
        }
        let samples = (self.headers[i].dwBytesRecorded as usize / size_of::<i16>()).min(BUFFER_SAMPLES);
        self.pcm.extend_from_slice(&self.buffers[i][..samples]);
        self.headers[i].dwBytesRecorded = 0;
        if self.state == VoiceState::Recording {
            // SAFETY: the header is prepared on the open device and points into its live buffer.
            unsafe {
                waveInAddBuffer(wave, &mut self.headers[i], size_of::<WAVEHDR>() as u32);
            }
        }
    }

    fn open_wave(&mut self) -> Result<(), String> {
        let fmt = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_PCM as u16,
            nChannels: 1,
            nSamplesPerSec: SAMPLE_RATE,
            nAvgBytesPerSec: SAMPLE_RATE * 2,
            nBlockAlign: 2,
            wBitsPerSample: 16,
            cbSize: 0,
        };
        let mut wave = HWAVEIN::default();
        // SAFETY: `fmt` and `wave` outlive the call; the callback is this note's window, which outlives the device.
        let r = unsafe { waveInOpen(Some(&mut wave), WAVE_MAPPER, &fmt, Some(self.window.0 as usize), None, CALLBACK_WINDOW) };
        if r != MMSYSERR_NOERROR {
            return Err(match r {
                MMSYSERR_NODRIVER | MMSYSERR_BADDEVICEID => "No microphone was found.".to_string(),
                MMSYSERR_ALLOCATED => "The microphone is in use by another application.".to_string(),
                _ => "Allow Briareus to use the microphone in Windows Settings \u{2192} Privacy \u{2192} Microphone to record voice notes."
                    .to_string(),
            });
        }
        self.wave = Some(wave);
        self.buffers = (0..BUFFER_COUNT).map(|_| vec![0i16; BUFFER_SAMPLES]).collect();
        let size = size_of::<WAVEHDR>() as u32;
        for (h, buffer) in self.headers.iter_mut().zip(self.buffers.iter_mut()) {
            *h = WAVEHDR {
                lpData: PSTR(buffer.as_mut_ptr().cast()),
                dwBufferLength: (BUFFER_SAMPLES * size_of::<i16>()) as u32,
                ..Default::default()
            };
            // SAFETY: the header and its buffer stay allocated until close_wave has closed the device.
            unsafe {
                waveInPrepareHeader(wave, h, size);
                waveInAddBuffer(wave, h, size);
            }
        }
        // SAFETY: the open device.
        if unsafe { waveInStart(wave) } != MMSYSERR_NOERROR {
            self.close_wave();
            return Err("The microphone could not be started.".to_string());
        }
        Ok(())
    }
}

unsafe extern "system" fn voice_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == MM_WIM_DATA {
        let note = NOTES.try_with(|n| n.borrow().get(&(hwnd.0 as isize)).and_then(Weak::upgrade)).ok().flatten();
        if let Some(note) = note {
            match note.try_borrow_mut() {
                Ok(mut inner) => inner.wave_data(lp.0 as *const WAVEHDR),
                // The note is busy further up this stack: the buffer is taken once it is done.
                // SAFETY: posting to our own window.
                Err(_) => unsafe {
                    let _ = PostMessageW(Some(hwnd), msg, wp, lp);
                },
            }
            return LRESULT(0);
        }
    }
    // SAFETY: the default handling of a message this procedure was given.
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

// MARK: - Encoding

/// C `encode_aac`'s writing half: the samples through an AAC sink writer into the MP4 at `path`.
fn write_aac(path: &HSTRING, pcm: &[i16]) -> Result<(), &'static str> {
    const FAILED: &str = "The recording could not be encoded.";
    // SAFETY: Media Foundation calls on live objects created here; buffer memory is written within its locked length.
    unsafe {
        let mut attributes: Option<IMFAttributes> = None;
        MFCreateAttributes(&mut attributes, 2).map_err(|_| FAILED)?;
        let attributes = attributes.ok_or(FAILED)?;
        let _ = attributes.SetGUID(&MF_TRANSCODE_CONTAINERTYPE, &MFTranscodeContainerType_MPEG4);
        let writer: IMFSinkWriter = MFCreateSinkWriterFromURL(path, None::<&IMFByteStream>, &attributes)
            .map_err(|_| "The MP4 writer could not be created.")?;
        let out_type = MFCreateMediaType().map_err(|_| FAILED)?;
        let _ = out_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio);
        let _ = out_type.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_AAC);
        let _ = out_type.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16);
        let _ = out_type.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, SAMPLE_RATE);
        let _ = out_type.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 1);
        // Speech needs no more than this: 96 kbit/s keeps five minutes near three megabytes.
        let _ = out_type.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, 12000);
        let stream = writer.AddStream(&out_type).map_err(|_| "The AAC encoder is unavailable.")?;
        let in_type = MFCreateMediaType().map_err(|_| FAILED)?;
        let _ = in_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio);
        let _ = in_type.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM);
        let _ = in_type.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16);
        let _ = in_type.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, SAMPLE_RATE);
        let _ = in_type.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 1);
        let _ = in_type.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 2);
        let _ = in_type.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, SAMPLE_RATE * 2);
        let _ = in_type.SetUINT32(&MF_MT_ALL_SAMPLES_INDEPENDENT, 1);
        writer.SetInputMediaType(stream, &in_type, None).map_err(|_| "The AAC encoder rejected the recording.")?;
        writer.BeginWriting().map_err(|_| "The MP4 writer could not start.")?;
        let mut position: i64 = 0;
        for chunk in pcm.chunks((SAMPLE_RATE / 5) as usize) {
            let len = std::mem::size_of_val(chunk) as u32;
            let buffer = MFCreateMemoryBuffer(len).map_err(|_| FAILED)?;
            let mut data: *mut u8 = std::ptr::null_mut();
            let mut max_len = 0u32;
            if buffer.Lock(&mut data, Some(&mut max_len), None).is_ok() {
                if !data.is_null() && max_len >= len {
                    std::ptr::copy_nonoverlapping(chunk.as_ptr().cast::<u8>(), data, len as usize);
                }
                let _ = buffer.Unlock();
            }
            let _ = buffer.SetCurrentLength(len);
            let sample = MFCreateSample().map_err(|_| FAILED)?;
            let _ = sample.AddBuffer(&buffer);
            let duration = chunk.len() as i64 * 10_000_000 / SAMPLE_RATE as i64;
            let _ = sample.SetSampleTime(position);
            let _ = sample.SetSampleDuration(duration);
            position += duration;
            writer.WriteSample(stream, &sample).map_err(|_| FAILED)?;
        }
        writer.Finalize().map_err(|_| "The recording could not be finished.")?;
    }
    Ok(())
}

/// The samples as AAC in an MP4, through a temporary file that is removed again.
fn encode_aac(pcm: &[i16]) -> Result<Vec<u8>, &'static str> {
    // SAFETY: balanced by MFShutdown below.
    if unsafe { MFStartup(MF_VERSION, MFSTARTUP_LITE) }.is_err() {
        return Err("Media Foundation is unavailable.");
    }
    // SAFETY: no preconditions.
    let tick = unsafe { GetTickCount() };
    let path = std::env::temp_dir().join(format!("briareus-voice-{}-{}.mp4", std::process::id(), tick));
    let written = write_aac(&HSTRING::from(path.as_os_str()), pcm);
    let result = written.and_then(|()| match std::fs::read(&path) {
        Ok(bytes) if !bytes.is_empty() => Ok(bytes),
        _ => Err("The recording could not be encoded."),
    });
    let _ = std::fs::remove_file(&path);
    // SAFETY: balances the MFStartup above; the writer is released.
    unsafe {
        let _ = MFShutdown();
    }
    result
}

/// The samples as a 44.1 kHz mono 16-bit WAV file.
pub(crate) fn encode_wav(pcm: &[i16]) -> Vec<u8> {
    let data_len = size_of_val(pcm) as u32;
    let mut bytes = Vec::with_capacity(44 + data_len as usize);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + data_len).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes()); // PCM
    bytes.extend_from_slice(&1u16.to_le_bytes()); // mono
    bytes.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    bytes.extend_from_slice(&(SAMPLE_RATE * 2).to_le_bytes());
    bytes.extend_from_slice(&2u16.to_le_bytes()); // block alignment
    bytes.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&data_len.to_le_bytes());
    for s in pcm {
        bytes.extend_from_slice(&s.to_le_bytes());
    }
    bytes
}

/// The worker's half: AAC when Media Foundation can, WAV otherwise; the bytes and their type.
fn encode_work(pcm: Vec<i16>) -> (Vec<u8>, &'static str) {
    // SAFETY: initializes COM for this worker, balanced below.
    let initialized = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
    let encoded = match encode_aac(&pcm) {
        Ok(bytes) => (bytes, "audio/mp4"),
        Err(_) => (encode_wav(&pcm), "audio/wav"),
    };
    if initialized {
        // SAFETY: balances the CoInitializeEx above.
        unsafe { CoUninitialize() };
    }
    encoded
}

fn transcribe_done(weak: &Weak<RefCell<Inner>>, req: Request) {
    let Some(shared) = weak.upgrade() else { return };
    {
        let mut v = shared.borrow_mut();
        if v.state != VoiceState::Transcribing {
            return;
        }
        if req.ok {
            v.text = Some(req.text.clone().unwrap_or_default());
        } else {
            v.error = Some(format!("The voice note could not be transcribed: {}", req.error_text()));
        }
        v.finish();
    }
    notify(&shared);
}

fn encode_done(weak: Weak<RefCell<Inner>>, generation: u32, (bytes, content_type): (Vec<u8>, &'static str)) {
    let Some(shared) = weak.upgrade() else { return };
    {
        let mut v = shared.borrow_mut();
        if v.generation != generation || v.state != VoiceState::Transcribing {
            return;
        }
        if bytes.is_empty() {
            v.error = Some("The voice note could not be recorded.".to_string());
            v.finish();
        }
    }
    if bytes.is_empty() {
        notify(&shared);
        return;
    }
    let done = weak.clone();
    let handle = store::transcribe(bytes, Some(content_type), move |req| transcribe_done(&done, req));
    shared.borrow_mut().req = Some(handle);
}

fn permitted(weak: &Weak<RefCell<Inner>>, reason: Option<String>) {
    let Some(shared) = weak.upgrade() else { return };
    {
        let mut v = shared.borrow_mut();
        // Dropped while the server was asked.
        if v.state != VoiceState::Starting {
            return;
        }
        if let Some(reason) = reason {
            v.state = VoiceState::Idle;
            v.error = Some(reason);
        } else if !store::can_transcribe() {
            v.state = VoiceState::Idle;
        } else if let Err(why) = v.open_wave() {
            v.state = VoiceState::Idle;
            v.error = Some(why);
        } else {
            v.pcm = Vec::new();
            v.started = Instant::now();
            v.state = VoiceState::Recording;
        }
    }
    notify(&shared);
}

// MARK: - API

/// One voice note at a time (C `VoiceNote`).
pub struct VoiceNote {
    inner: Shared,
    window: HWND,
}

impl VoiceNote {
    /// `changed` runs on the UI thread whenever the state, text or error changes (C `VoiceChanged`). It may be called
    /// synchronously from record/stop/drop, so callers make it re-entrancy-safe themselves.
    pub fn new(changed: impl Fn() + 'static) -> VoiceNote {
        static REGISTER: Once = Once::new();
        // SAFETY: no preconditions; a failure leaves a null instance, which the class and window accept.
        let instance = unsafe { GetModuleHandleW(None) }.unwrap_or_default();
        REGISTER.call_once(|| {
            let wc = WNDCLASSW { lpfnWndProc: Some(voice_proc), hInstance: instance.into(), lpszClassName: VOICE_CLASS, ..Default::default() };
            // SAFETY: wc and its static class name outlive the call.
            unsafe {
                RegisterClassW(&wc);
            }
        });
        // SAFETY: a message-only window of the class registered above, destroyed in Drop.
        let window = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                VOICE_CLASS,
                w!(""),
                WINDOW_STYLE(0),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                Some(instance.into()),
                None,
            )
        }
        .unwrap_or_default();
        let inner = Rc::new(RefCell::new(Inner {
            changed: Some(Rc::new(changed)),
            state: VoiceState::Idle,
            started: Instant::now(),
            text: None,
            error: None,
            window,
            wave: None,
            headers: Box::new(std::array::from_fn(|_| WAVEHDR::default())),
            buffers: Vec::new(),
            pcm: Vec::new(),
            req: None,
            generation: 0,
        }));
        if !window.is_invalid() {
            NOTES.with(|n| n.borrow_mut().insert(window.0 as isize, Rc::downgrade(&inner)));
        }
        VoiceNote { inner, window }
    }

    pub fn state(&self) -> VoiceState {
        self.inner.borrow().state
    }

    /// Seconds recorded so far.
    pub fn elapsed(&self) -> i32 {
        let v = self.inner.borrow();
        if v.state == VoiceState::Recording { v.started.elapsed().as_secs() as i32 } else { 0 }
    }

    /// Asks the server whether it transcribes, then records. Errors are reported through the callback.
    pub fn record(&self) {
        {
            let mut v = self.inner.borrow_mut();
            if v.state != VoiceState::Idle {
                return;
            }
            v.state = VoiceState::Starting;
            v.error = None;
        }
        notify(&self.inner);
        let weak = Rc::downgrade(&self.inner);
        store::voice_notes_off(move |reason| permitted(&weak, reason));
    }

    /// Ends the recording; its text is on the way once encoded and transcribed.
    pub fn stop(&self) {
        let (pcm, generation) = {
            let mut v = self.inner.borrow_mut();
            if v.state != VoiceState::Recording {
                return;
            }
            v.state = VoiceState::Transcribing;
            v.close_wave();
            if v.pcm.is_empty() {
                v.error = Some("The voice note could not be recorded.".to_string());
                v.finish();
                (None, 0)
            } else {
                (Some(std::mem::take(&mut v.pcm)), v.generation)
            }
        };
        let Some(pcm) = pcm else {
            notify(&self.inner);
            return;
        };
        let weak = Rc::downgrade(&self.inner);
        store::async_run(move || encode_work(pcm), move |encoded| encode_done(weak, generation, encoded));
        notify(&self.inner);
    }

    /// Throws the note away, recorded or on its way to the server.
    pub fn drop_note(&self) {
        {
            let mut v = self.inner.borrow_mut();
            if v.state == VoiceState::Idle {
                return;
            }
            v.finish();
        }
        notify(&self.inner);
    }

    /// Stops a recording that has reached the limit; call once a second while recording.
    pub fn tick(&self) {
        if self.state() == VoiceState::Recording && self.elapsed() >= VOICE_LIMIT_SECONDS {
            self.stop();
        }
    }

    /// The transcribed text, once; `None` until it arrives.
    pub fn take_text(&self) -> Option<String> {
        self.inner.borrow_mut().text.take()
    }

    pub fn take_error(&self) -> Option<String> {
        self.inner.borrow_mut().error.take()
    }
}

impl Drop for VoiceNote {
    /// C `voice_free`: no further callbacks, the microphone closed, the transcription cancelled, the window gone.
    fn drop(&mut self) {
        {
            let mut v = self.inner.borrow_mut();
            v.changed = None;
            v.finish();
        }
        if !self.window.is_invalid() {
            let _ = NOTES.try_with(|n| n.borrow_mut().remove(&(self.window.0 as isize)));
            // SAFETY: the window this note created, destroyed once.
            unsafe {
                let _ = DestroyWindow(self.window);
            }
        }
    }
}

impl std::fmt::Debug for VoiceNote {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VoiceNote").field("state", &self.state()).finish_non_exhaustive()
    }
}
