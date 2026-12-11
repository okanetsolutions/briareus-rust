use super::attach_tests::route;
use super::conversation_tests::session;
use crate::doc::Doc;
use crate::screens::conversation::{self, ConversationScreen};
use crate::screens::projects::{self, ProjectsScreen, SessionsScreen};
use crate::screens::{Cx, Screen, ScreenRef};
use crate::store;
use crate::testing::{Event, FixtureTransport, ScreenFixture};
use briareus_core::api::{ApiError, ApiStreamCancel, Transport, TransportRequest, TransportResponse};
use briareus_core::browser::SseParser;
use briareus_core::json::Json;
use briareus_core::models::{Project, Route};
use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};
use windows::Win32::UI::WindowsAndMessaging::KillTimer;

const TIMEOUT: Duration = Duration::from_secs(10);
const TRANSCRIPT: &str = r#"{"session":{"id":"a/b","status":"running"},"events":[{"seq":4,"kind":"text","text":"Initial"}]}"#;

struct Stream {
    url: String,
    send: Sender<Step>,
    cancelled: Arc<Event>,
}

enum Step {
    Data(&'static [u8], Arc<Event>),
    End,
    Fail,
}

impl Stream {
    fn data(&self, body: &'static [u8]) {
        let processed = Arc::new(Event::default());
        self.send.send(Step::Data(body, processed.clone())).unwrap();
        assert!(processed.wait(10000));
    }
}

struct StreamTransport {
    requests: Arc<FixtureTransport>,
    streams: Sender<Stream>,
    report_open: AtomicBool,
}

impl Transport for StreamTransport {
    fn round_trip(&self, request: &TransportRequest<'_>) -> Result<TransportResponse, Option<String>> {
        self.requests.round_trip(request)
    }

    fn stream(
        &self,
        url: &str,
        _token: &str,
        cancel: &ApiStreamCancel,
        opened: &mut dyn FnMut(),
        emit: &mut dyn FnMut(&str, &[u8]),
    ) -> Result<(), ApiError> {
        let (send, receive) = mpsc::channel();
        let cancelled = Arc::new(Event::default());
        if self.report_open.load(Ordering::SeqCst) {
            opened();
        }
        self.streams.send(Stream { url: url.to_string(), send, cancelled: cancelled.clone() }).unwrap();
        let mut parser = SseParser::new();
        while !cancel.is_cancelled() {
            match receive.recv_timeout(Duration::from_millis(10)) {
                Ok(Step::Data(bytes, processed)) => {
                    parser.feed(bytes, emit);
                    processed.set();
                }
                Ok(Step::End) | Err(RecvTimeoutError::Disconnected) => return Ok(()),
                Ok(Step::Fail) => return Err(ApiError::network("Connection reset")),
                Err(RecvTimeoutError::Timeout) => {}
            }
        }
        cancelled.set();
        Err(ApiError::cancelled())
    }
}

fn with_streams(routes: Vec<Route>) -> (ScreenFixture, Receiver<Stream>) {
    let f = ScreenFixture::new(routes);
    let (streams, receive) = mpsc::channel();
    f.client.set_transport(Arc::new(StreamTransport {
        requests: f.transport.clone(), streams, report_open: AtomicBool::new(true),
    }));
    (f, receive)
}

fn eventually(mut check: impl FnMut() -> bool) {
    let until = Instant::now() + TIMEOUT;
    while !check() {
        assert!(Instant::now() < until, "the stream did not reach the expected state");
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn conversation_routes(stream: bool) -> Vec<Route> {
    let mut routes = vec![route("GET", "/sessions/{id}", "read")];
    if stream {
        routes.push(route("GET", "/sessions/{id}/events", "read"));
    }
    routes
}

fn open_conversation(f: &mut ScreenFixture) -> ScreenRef {
    let screen = conversation::new(&session(r#"{"id":"a/b","status":"running"}"#));
    let pane = f.mount(&screen);
    pane.set_root(Some(screen.clone()));
    f.state().read_response = Some(TRANSCRIPT.to_string());
    screen.with(|s, cx| s.timer(cx, conversation::TIMER_POLL));
    f.pump(1);
    screen
}

fn feed_tick(screen: &ScreenRef) {
    screen.with_as(|s: &mut ConversationScreen, cx| {
        if let Some(feed) = &s.feed {
            s.timer(cx, feed.timer);
        }
    });
}

#[test]
fn conversation_appends_and_resumes_from_its_last_sequence_without_polling() {
    let mut f = ScreenFixture::new(conversation_routes(true));
    let (send, streams) = mpsc::channel();
    let transport = Arc::new(StreamTransport {
        requests: f.transport.clone(), streams: send, report_open: AtomicBool::new(true),
    });
    f.client.set_transport(transport.clone());
    let screen = open_conversation(&mut f);
    let first = streams.recv_timeout(TIMEOUT).expect("conversation follows its advertised route");
    assert_eq!(first.url, "https://example.com/api/v1/sessions/a%2Fb/events?since=4");
    first.data(b"id: 4\ndata: {\"seq\":4,\"kind\":\"text\",\"text\":\"Duplicate\"}\n\nid: 5\ndata: {\"seq\":5,\"kind\":\"text\",\"text\":\"Live\"}\n\n");
    first.data(b"event: session\ndata: {\"id\":\"a/b\",\"status\":\"idle\"}\n\n");
    feed_tick(&screen);
    screen.with_as(|s: &mut ConversationScreen, cx| {
        assert_eq!(s.transcript.events.iter().filter_map(|e| e.text()).collect::<Vec<_>>(), ["Initial", "Live"]);
        assert_eq!(s.session().status(), "idle");
        s.timer(cx, conversation::TIMER_POLL);
        assert!(!store::is_pending(&s.req_refresh));
    }).unwrap();
    assert_eq!(f.reads(), 1);

    let first_timer = screen.with_as(|s: &mut ConversationScreen, _| s.feed.as_ref().unwrap().timer).unwrap();
    first.send.send(Step::End).unwrap();
    eventually(|| {
        feed_tick(&screen);
        screen.with_as(|s: &mut ConversationScreen, _| s.feed.as_ref().is_some_and(|feed| feed.timer != first_timer)).unwrap()
    });
    let resumed = streams.recv_timeout(TIMEOUT).expect("the stream reconnects once");
    assert_eq!(resumed.url, "https://example.com/api/v1/sessions/a%2Fb/events?since=5");
    resumed.data(b": ping\n\n");
    feed_tick(&screen);
    let resumed_timer = screen.with_as(|s: &mut ConversationScreen, _| s.feed.as_ref().unwrap().timer).unwrap();
    transport.report_open.store(false, Ordering::SeqCst);
    resumed.send.send(Step::End).unwrap();
    eventually(|| {
        feed_tick(&screen);
        screen.with_as(|s: &mut ConversationScreen, _| s.feed.as_ref().is_some_and(|feed| feed.timer != resumed_timer)).unwrap()
    });
    let next = streams.recv_timeout(TIMEOUT).expect("an opened idle stream can reconnect again");
    assert_eq!(next.url, "https://example.com/api/v1/sessions/a%2Fb/events?since=5");
    // When this reconnect ends before opening, the conversation switches back to polling.
    next.send.send(Step::End).unwrap();
    eventually(|| {
        feed_tick(&screen);
        screen.with_as(|s: &mut ConversationScreen, _| s.feed.is_none()).unwrap()
    });
    screen.with(|s, cx| s.timer(cx, conversation::TIMER_POLL));
    f.pump(1);
    assert_eq!(f.reads(), 2);
    screen.with_as(|s: &mut ConversationScreen, _| assert!(s.feed.is_none())).unwrap();
}

#[test]
fn conversation_polls_without_the_route_or_when_the_server_refuses_it() {
    for advertised in [false, true] {
        let mut f = ScreenFixture::new(conversation_routes(advertised));
        let (refusals, seen) = mpsc::channel();
        // A stream refusal is a different HTTP request from the successful transcript snapshot.
        f.wrap_transport(move |t, r| {
            if r.url.contains("/events?") {
                refusals.send(()).unwrap();
                Ok(TransportResponse { status: 404, ..Default::default() })
            } else {
                t.round_trip(r)
            }
        });
        let screen = open_conversation(&mut f);
        assert_eq!(screen.with_as(|s: &mut ConversationScreen, _| s.feed.is_some()), Some(advertised));
        eventually(|| {
            feed_tick(&screen);
            screen.with_as(|s: &mut ConversationScreen, _| s.feed.is_none()).unwrap()
        });
        screen.with(|s, cx| s.timer(cx, conversation::TIMER_POLL));
        f.pump(1);
        assert_eq!(f.reads(), 2);
        assert_eq!(seen.try_iter().count(), usize::from(advertised));
        screen.with_as(|s: &mut ConversationScreen, _| assert!(s.feed.is_none())).unwrap();
    }
}

#[test]
fn conversation_stream_network_failure_uses_offline_polling_until_a_read_succeeds() {
    let (mut f, streams) = with_streams(conversation_routes(true));
    let screen = open_conversation(&mut f);
    let stream = streams.recv_timeout(TIMEOUT).unwrap();
    stream.send.send(Step::Fail).unwrap();
    eventually(|| {
        feed_tick(&screen);
        store::offline()
    });
    crate::app::update_connection_notice();
    assert!(store::offline_notice().is_some());
    screen.with_as(|s: &mut ConversationScreen, cx| {
        assert!(s.feed.is_none());
        assert!(s.poller.running);
        s.timer(cx, conversation::TIMER_POLL);
    }).unwrap();
    f.pump(1);
    crate::app::update_connection_notice();
    f.pump(1);
    let resumed = streams.recv_timeout(TIMEOUT).expect("recovery refresh starts the follow again");
    assert!(resumed.url.ends_with("?since=4"));
    assert!(store::offline_notice().is_none());
}

#[test]
fn conversation_cancels_the_stream_on_hide_and_destroy() {
    let (mut f, streams) = with_streams(conversation_routes(true));
    let screen = open_conversation(&mut f);
    let pane = f.pane.clone().unwrap();
    let stream = streams.recv_timeout(TIMEOUT).unwrap();
    pane.show(false);
    assert!(stream.cancelled.wait(10000));
    pane.show(true);

    // A transcript read that finishes behind a temporarily hidden pane still advances the cursor.
    {
        let mut state = f.state();
        state.block_read = true;
        state.read_response = Some(r#"{"events":[{"seq":5,"kind":"text","text":"While hidden"}]}"#.into());
    }
    screen.with(|s, cx| s.timer(cx, conversation::TIMER_POLL));
    assert!(f.entered().wait(10000));
    pane.show(false);
    f.state().block_read = false;
    f.resume().set();
    f.pump(1);
    screen.with_as(|s: &mut ConversationScreen, _| {
        assert_eq!(s.transcript.cursor, 5);
        assert!(s.feed.is_none());
    }).unwrap();

    pane.show(true);
    screen.with(|s, cx| s.timer(cx, conversation::TIMER_POLL));
    f.pump(1);
    let stream = streams.recv_timeout(TIMEOUT).expect("showing the pane starts a fresh follow");
    assert!(stream.url.ends_with("?since=5"));
    screen.destroy();
    assert!(stream.cancelled.wait(10000));
}

#[test]
fn sessions_refresh_on_global_session_events_and_fall_back_when_the_feed_ends() {
    let (mut f, streams) = with_streams(vec![route("GET", "/events", "read"), route("GET", "/sessions", "read")]);
    let project = Project { repo: "o/r".into(), ..Default::default() };
    let screen = projects::sessions::new(&project);
    f.mount(&screen).set_root(Some(screen.clone()));
    f.state().read_response = Some(r#"{"sessions":[]}"#.into());
    let stream = streams.recv_timeout(TIMEOUT).expect("the session list follows /events");
    assert_eq!(stream.url, "https://example.com/api/v1/events");
    let tick = || {
        screen.with_as(|s: &mut SessionsScreen, cx| {
            if let Some(feed) = &s.feed {
                s.timer(cx, feed.timer);
            }
        });
    };
    tick();
    f.pump(1);
    stream.data(b"event: session\ndata: {\"id\":\"a\",\"repo\":\"other/repo\"}\n\n");
    tick();
    screen.with_as(|s: &mut SessionsScreen, cx| {
        s.timer(cx, projects::TIMER_POLL);
        assert!(!store::is_pending(&s.req));
    }).unwrap();

    f.state().read_response = Some(r#"{"sessions":[{"id":"a","repo":"o/r","status":"idle"}]}"#.into());
    stream.data(b"event: session\ndata: {\"id\":\"a\",\"repo\":\"o/r\",\"status\":\"idle\"}\n\n");
    tick();
    f.pump(1);
    screen.with_as(|s: &mut SessionsScreen, _| assert_eq!(s.sessions[0].id(), "a")).unwrap();

    f.state().read_response = Some(r#"{"sessions":[]}"#.into());
    stream.data(b"event: session.deleted\ndata: {\"id\":\"a\"}\n\n");
    tick();
    f.pump(1);
    screen.with_as(|s: &mut SessionsScreen, _| assert!(s.sessions.is_empty())).unwrap();
    stream.send.send(Step::End).unwrap();
    eventually(|| {
        tick();
        screen.with_as(|s: &mut SessionsScreen, _| s.feed.is_none()).unwrap()
    });
    screen.with(|s, cx| s.timer(cx, projects::TIMER_POLL));
    f.pump(1);
    assert_eq!(f.reads(), 4);
}

#[test]
fn sessions_retry_a_failed_load_while_the_feed_stays_open() {
    let (mut f, streams) = with_streams(vec![route("GET", "/events", "read"), route("GET", "/sessions", "read")]);
    let project = Project { repo: "o/r".into(), ..Default::default() };
    let screen = projects::sessions::new(&project);
    let pane = f.mount(&screen);
    f.state().read_status = 503;
    pane.set_root(Some(screen.clone()));
    let stream = streams.recv_timeout(TIMEOUT).expect("the session list follows /events");
    let feed_timer = screen.with_as(|s: &mut SessionsScreen, cx| {
        let timer = s.feed.as_ref().unwrap().timer;
        s.timer(cx, timer);
        timer
    }).unwrap();
    f.pump(1);
    let retry_timer = screen.with_as(|s: &mut SessionsScreen, _| {
        assert!(s.error.is_some());
        assert!(s.poller.running);
        assert_eq!(s.poller.failures, 1);
        s.poller.window_timer
    }).unwrap();
    stream.data(b"event: session\ndata: {\"id\":\"a\",\"repo\":\"o/r\",\"status\":\"idle\"}\n\n");
    screen.with_as(|s: &mut SessionsScreen, cx| {
        s.timer(cx, feed_timer);
        assert!(!store::is_pending(&s.req));
    }).unwrap();
    // SAFETY: the scheduled retry belongs to this pane. Deliver it below without waiting for the backoff.
    unsafe { KillTimer(Some(pane.hwnd()), retry_timer) }.expect("the failed load armed a retry timer");
    {
        let mut state = f.state();
        state.read_status = 200;
        state.read_response = Some(r#"{"sessions":[{"id":"a","repo":"o/r","status":"idle"}]}"#.into());
    }
    screen.with(|s, cx| s.timer(cx, retry_timer));
    f.pump(1);
    screen.with_as(|s: &mut SessionsScreen, cx| {
        assert!(s.error.is_none());
        assert_eq!(s.sessions[0].id(), "a");
        assert_eq!(s.feed.as_ref().unwrap().timer, feed_timer);
        s.timer(cx, retry_timer);
        assert!(!store::is_pending(&s.req));
    }).unwrap();
    assert_eq!(f.reads(), 2);
}

#[test]
fn projects_retry_failed_counts_on_the_next_poll_with_a_live_feed() {
    let (mut f, streams) = with_streams(vec![
        route("GET", "/events", "read"), route("GET", "/projects", "read"), route("GET", "/sessions", "read"),
    ]);
    let screen = projects::new();
    f.mount(&screen).set_root(Some(screen.clone()));
    let _stream = streams.recv_timeout(TIMEOUT).expect("the project list follows /events");
    let count_reads = Arc::new(AtomicUsize::new(0));
    let reads = count_reads.clone();
    // The open stream keeps its transport while the fixture supplies per-route responses to later reads.
    f.wrap_transport(move |t, request| {
        let mut response = t.round_trip(request)?;
        if request.url.ends_with("/projects") {
            response.body = br#"{"projects":[{"repo":"o/r"}]}"#.to_vec();
        } else {
            assert!(request.url.ends_with("/sessions"));
            response.status = if reads.fetch_add(1, Ordering::SeqCst) == 0 { 503 } else { 200 };
            response.body = br#"{"sessions":[]}"#.to_vec();
        }
        Ok(response)
    });

    screen.with(|s, cx| s.refresh(cx));
    f.pump(2);
    assert_eq!(count_reads.load(Ordering::SeqCst), 1);
    assert_eq!(screen.with_as(|s: &mut ProjectsScreen, _| s.counts_need_reload()), Some(true));

    f.state().read_status = 503;
    screen.with(|s, cx| s.timer(cx, projects::TIMER_POLL));
    f.pump(1);
    assert_eq!(count_reads.load(Ordering::SeqCst), 1);
    assert_eq!(screen.with_as(|s: &mut ProjectsScreen, _| (s.error.is_some(), s.counts_need_reload())), Some((true, true)));

    f.state().read_status = 200;
    screen.with(|s, cx| s.timer(cx, projects::TIMER_POLL));
    f.pump(2);
    assert_eq!(count_reads.load(Ordering::SeqCst), 2);
    assert_eq!(screen.with_as(|s: &mut ProjectsScreen, _| s.counts_need_reload()), Some(false));
}

#[test]
fn network_failure_sets_the_offline_banner_and_success_refreshes_visible_screens() {
    struct RefreshProbe(Rc<Cell<usize>>);
    impl Screen for RefreshProbe {
        fn layout(&mut self, _cx: &Cx, _doc: &mut Doc) {}
        fn refresh(&mut self, _cx: &Cx) {
            self.0.set(self.0.get() + 1);
        }
    }

    let mut f = ScreenFixture::new(vec![route("GET", "/sessions", "read")]);
    let refreshes = Rc::new(Cell::new(0));
    let screen = ScreenRef::new(None, RefreshProbe(refreshes.clone()));
    f.mount(&screen).set_root(Some(screen));
    f.wrap_transport(|_, _| Err(Some("Connection reset".into())));
    store::call("sessions", Json::object(), 0, |req| assert!(!req.ok)).detach();
    f.pump(1);
    crate::app::update_connection_notice();
    let notice = store::offline_notice().expect("the banner has a saved-since time");
    assert!(notice.contains("Offline") && notice.contains("saved since"));
    assert!(store::poll_delay_ms(2000, 1, -1.0) > 2000);
    assert_eq!(refreshes.get(), 0);

    f.client.set_transport(f.transport.clone());
    store::call("sessions", Json::object(), 0, |req| assert!(req.ok)).detach();
    f.pump(1);
    crate::app::update_connection_notice();
    assert!(store::offline_notice().is_none());
    assert_eq!(store::poll_delay_ms(2000, 1, -1.0), 2000);
    assert_eq!(refreshes.get(), 1);
}
