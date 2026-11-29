//! Port of tests/app_sleep_stream_tests.c: the real stream adapter (`sleep_mode::events`) over a fake stream.

use crate::sleep_mode::events::{EventStream, follow_new_with};
use crate::sleep_mode::internal::Follow;
use crate::store;
use crate::testing::{Event, ScreenFixture};
use briareus_core::api::{ApiError, ApiErrorKind};
use briareus_core::sleep::SLEEP_BACKLOG;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

#[derive(Default)]
struct Transport {
    burst: Event,
    resume: Event,
    live: Event,
    finish: Event,
    opens: AtomicUsize,
    cancels: AtomicUsize,
    frees: AtomicUsize,
}

struct FakeStream(Arc<Transport>);

impl Drop for FakeStream {
    fn drop(&mut self) {
        self.0.frees.fetch_add(1, Ordering::SeqCst);
    }
}

impl EventStream for FakeStream {
    fn read(&self, emit: &mut dyn FnMut(&str, &[u8])) -> Result<(), ApiError> {
        let t = &self.0;
        for k in 0..220 {
            let data = format!(
                "{{\"id\":\"connect{k}\",\"repo\":\"o/r\",\"status\":\"{}\",\"createdAt\":\"2026-10-29T10:{:02}:{:02}Z\"}}",
                if k < 5 { "running" } else { "closed" },
                (219 - k) / 60,
                (219 - k) % 60
            );
            emit("session", data.as_bytes());
        }
        t.burst.set();
        t.resume.wait(10000);
        emit("session", br#"{"id":"live","repo":"o/r","status":"running"}"#);
        for k in 1..=2 {
            let line = format!("{{\"sessionId\":\"live\",\"event\":{{\"seq\":{k},\"kind\":\"cmd\",\"text\":\"live\"}}}}");
            emit("transcript", line.as_bytes());
        }
        emit("session.deleted", br#"{"id":"connect200"}"#);
        t.live.set();
        t.finish.wait(10000);
        Err(ApiError::new(ApiErrorKind::Cancelled, 0, None, 0.0))
    }
    fn cancel(&self) {
        self.0.cancels.fetch_add(1, Ordering::SeqCst);
        self.0.resume.set();
        self.0.finish.set();
    }
}

/// sleep real stream adapter survives 220 distinct connect records and delivers live FIFO
#[test]
fn connect_archive_does_not_cancel_stream() {
    let _f = ScreenFixture::new(vec![]);
    let transport = Arc::new(Transport::default());
    let opener = transport.clone();
    let followed = follow_new_with(move |operation, args| {
        assert_eq!(operation, "events");
        assert_eq!(args.get("transcripts").int_or(0), 1);
        opener.opens.fetch_add(1, Ordering::SeqCst);
        Ok(Arc::new(FakeStream(opener)) as Arc<dyn EventStream>)
    })
    .expect("the follower starts");
    assert!(transport.burst.wait(10000));
    let (batch, info) = followed.drain();
    assert_eq!(batch.count(), SLEEP_BACKLOG);
    assert!(info.reconcile);
    assert!(!info.ended);
    assert_eq!(transport.cancels.load(Ordering::SeqCst), 0);
    assert_eq!(transport.opens.load(Ordering::SeqCst), 1);
    for k in 0..5 {
        let id = format!("connect{k}");
        assert!(batch.items().iter().any(|p| p.get("data").get("id").str() == Some(id.as_str())), "{id} kept");
    }
    transport.resume.set();
    assert!(transport.live.wait(10000));
    let (batch, info) = followed.drain();
    assert!(!info.ended);
    assert!(!info.reconcile);
    assert_eq!(batch.count(), 4);
    assert_eq!(batch.at(0).get("type").str(), Some("session"));
    for k in 1..=2 {
        let packet = batch.at(k);
        assert_eq!(packet.get("type").str(), Some("transcript"));
        assert_eq!(packet.get("data").get("event").get("seq").int_or(0), k as i32);
    }
    assert_eq!(batch.at(3).get("type").str(), Some("session.deleted"));
    assert_eq!(transport.cancels.load(Ordering::SeqCst), 0);
    followed.cancel();
    drop(followed);
    // The worker's completion arrives on this thread; the stream is freed once, with the last reference.
    let until = Instant::now() + Duration::from_secs(10);
    while transport.frees.load(Ordering::SeqCst) == 0 && Instant::now() < until {
        store::dispatch();
        std::thread::sleep(Duration::from_millis(1));
    }
    store::dispatch();
    assert_eq!(transport.frees.load(Ordering::SeqCst), 1);
}
