//! Voice notes and media sessions without a microphone or a player: the WAV fallback's bytes, the note's state
//! machine up to the server's answer, and the media state before the watcher starts. (No C suite covers these.)

use crate::media::{MediaState, media_state};
use crate::store::with_store;
use crate::testing::ScreenFixture;
use crate::voice::{VOICE_LIMIT_SECONDS, VoiceNote, VoiceState, encode_wav};
use std::cell::Cell;
use std::rc::Rc;

fn u16_at(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}
fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

#[test]
fn encode_wav_writes_a_44_1_khz_mono_16_bit_header() {
    let bytes = encode_wav(&[1, -2, 0x1234]);
    assert_eq!(bytes.len(), 44 + 6);
    assert_eq!(&bytes[0..4], b"RIFF");
    assert_eq!(u32_at(&bytes, 4), 36 + 6);
    assert_eq!(&bytes[8..16], b"WAVEfmt ");
    assert_eq!(u32_at(&bytes, 16), 16);
    assert_eq!(u16_at(&bytes, 20), 1, "PCM");
    assert_eq!(u16_at(&bytes, 22), 1, "mono");
    assert_eq!(u32_at(&bytes, 24), 44100);
    assert_eq!(u32_at(&bytes, 28), 88200);
    assert_eq!(u16_at(&bytes, 32), 2);
    assert_eq!(u16_at(&bytes, 34), 16);
    assert_eq!(&bytes[36..40], b"data");
    assert_eq!(u32_at(&bytes, 40), 6);
    assert_eq!(&bytes[44..], &[1, 0, 0xFE, 0xFF, 0x34, 0x12]);
}

#[test]
fn encode_wav_of_nothing_is_a_bare_header() {
    let bytes = encode_wav(&[]);
    assert_eq!(bytes.len(), 44);
    assert_eq!(u32_at(&bytes, 4), 36);
    assert_eq!(u32_at(&bytes, 40), 0);
}

fn counted_note() -> (VoiceNote, Rc<Cell<usize>>) {
    let calls = Rc::new(Cell::new(0));
    let seen = calls.clone();
    (VoiceNote::new(move || seen.set(seen.get() + 1)), calls)
}

#[test]
fn a_new_note_is_idle_with_nothing_to_take() {
    let (note, calls) = counted_note();
    assert_eq!(note.state(), VoiceState::Idle);
    assert_eq!(note.elapsed(), 0);
    assert_eq!(note.take_text(), None);
    assert_eq!(note.take_error(), None);
    // Stopping, dropping and ticking an idle note do nothing.
    note.stop();
    note.drop_note();
    note.tick();
    assert_eq!(note.state(), VoiceState::Idle);
    assert_eq!(calls.get(), 0);
    assert_eq!(VOICE_LIMIT_SECONDS, 300);
}

#[test]
fn record_starts_at_once_and_drop_note_returns_to_idle() {
    let _f = ScreenFixture::new(vec![]);
    assert!(crate::store::can_transcribe());
    // Not yet known to transcribe: the server is asked on a worker, so the note waits in Starting.
    with_store(|s| s.transcribes = -1);
    let (note, calls) = counted_note();
    note.record();
    assert_eq!(note.state(), VoiceState::Starting);
    assert_eq!(calls.get(), 1, "record() reports Starting synchronously");
    // A second record() while starting does nothing.
    note.record();
    assert_eq!(calls.get(), 1);
    assert_eq!(note.elapsed(), 0, "only a recording counts seconds");
    note.drop_note();
    assert_eq!(note.state(), VoiceState::Idle);
    assert_eq!(calls.get(), 2);
}

#[test]
fn a_server_without_transcription_leaves_its_reason_once() {
    let _f = ScreenFixture::new(vec![]);
    // Known not to transcribe and no client to ask again: the reason arrives synchronously.
    with_store(|s| {
        s.transcribes = 0;
        s.client = None;
    });
    let (note, calls) = counted_note();
    note.record();
    assert_eq!(note.state(), VoiceState::Idle);
    assert_eq!(calls.get(), 2, "Starting, then the refusal");
    let error = note.take_error().expect("the reason is kept");
    assert!(error.starts_with("Voice notes are off"), "{error}");
    assert_eq!(note.take_error(), None, "taken once");
    assert_eq!(note.take_text(), None);
}

#[test]
fn record_clears_an_earlier_error() {
    let _f = ScreenFixture::new(vec![]);
    with_store(|s| {
        s.transcribes = 0;
        s.client = None;
    });
    let (note, _) = counted_note();
    note.record();
    // The error is left untaken; the next attempt starts clean and, still refused, reports afresh.
    note.record();
    assert!(note.take_error().is_some());
    assert_eq!(note.take_error(), None);
}

#[test]
fn dropping_a_starting_note_stops_its_callbacks() {
    let _f = ScreenFixture::new(vec![]);
    with_store(|s| s.transcribes = -1);
    let (note, calls) = counted_note();
    note.record();
    assert_eq!(calls.get(), 1);
    drop(note);
    // The server's answer, were it pumped, would find no note.
    assert_eq!(calls.get(), 1);
}

#[test]
fn media_state_is_the_default_before_the_watcher_starts() {
    let st = MediaState::default();
    assert!(!st.available && !st.spotify && !st.playing && !st.has_volume && !st.muted);
    assert!(!st.can_previous && !st.can_toggle && !st.can_next);
    assert_eq!(st.volume, 0.0);
    assert!(st.title.is_empty() && st.artist.is_empty());
    assert_eq!(media_state(), MediaState::default());
    // Commands before media_start are ignored and change nothing.
    crate::media::media_command(crate::media::MediaCommand::Toggle);
    crate::media::media_set_volume(0.5);
    assert_eq!(media_state(), MediaState::default());
}
