//! A served page that does not answer yet, for both Run tabs. The app or its Cloudflare tunnel is often not up when the
//! tab opens: the tab then says so in place of the browser's error page, and opens the address again by itself until it
//! answers or [`RETRY_FOR`] runs out.

use crate::doc::{ButtonStyle, Doc};
use crate::theme::{DT_WORDBREAK, FontId, px, theme};
use crate::webview::{
    Navigation, Outcome, WEB_ERROR_CANNOT_CONNECT, WEB_ERROR_CONNECTION_RESET, WEB_ERROR_DISCONNECTED,
    WEB_ERROR_HOST_NAME_NOT_RESOLVED, WEB_ERROR_INVALID_SERVER_RESPONSE, WEB_ERROR_SERVER_UNREACHABLE, WEB_ERROR_TIMEOUT, WebView,
    same_page,
};
use briareus_core::preview::same_origin;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{KillTimer, SetTimer};

pub(crate) const RETRY_EVERY_MS: u32 = 3000;
pub(crate) const RETRY_FOR: Duration = Duration::from_secs(120);
/// How long a try may go without an answer before the next one takes its place. An app's first page can take a while to
/// build, and one cut short starts over, so the last try is left to load after the wait gives up.
pub(crate) const TRY_FOR: Duration = Duration::from_secs(45);

/// What a navigation's answer calls for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    /// The page is shown, whatever it says.
    Show,
    /// Nothing answers yet: it is asked again in a while.
    Retry,
    /// Nothing answered in all the time given.
    GiveUp,
}

/// Why nothing answered, or `None` when something did: a gateway's status, or a connection that failed. The app's own
/// errors are its answers, but for a 502 or a 504: Cloudflare puts its page in the place of the app's, so they cannot be
/// told apart. Of the 503s, only Cloudflare's counts.
fn unanswered(outcome: Outcome) -> Option<String> {
    let why = match (outcome.status, outcome.error) {
        (502 | 504 | 520..=530, _) => return Some(outcome.status.to_string()),
        (503, _) if outcome.cloudflare => "503",
        (0, WEB_ERROR_SERVER_UNREACHABLE) => "server unreachable",
        (0, WEB_ERROR_TIMEOUT) => "timed out",
        (0, WEB_ERROR_INVALID_SERVER_RESPONSE) => "invalid response",
        (0, WEB_ERROR_CONNECTION_RESET) => "connection reset",
        (0, WEB_ERROR_DISCONNECTED) => "no network connection",
        (0, WEB_ERROR_CANNOT_CONNECT) => "could not connect",
        (0, WEB_ERROR_HOST_NAME_NOT_RESOLVED) => "host name not found",
        _ => return None,
    };
    Some(why.to_string())
}

/// What to do about `navigation`, answered with `outcome` after nothing answered for `waited`. Only a page of the
/// `served` address is asked again, and never one that sends a form.
pub(crate) fn preview_step(served: &str, navigation: &Navigation, outcome: Outcome, waited: Duration) -> Step {
    if navigation.posted || !same_origin(served, &navigation.url) || unanswered(outcome).is_none() {
        Step::Show
    } else if waited < RETRY_FOR {
        Step::Retry
    } else {
        Step::GiveUp
    }
}

struct Wait {
    url: String,
    /// The browser holds that page's error document, so it is the one to reload.
    committed: bool,
    outcome: Outcome,
    since: Instant,
    gave_up: bool,
}

/// What the timer calls for.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Due {
    /// Nothing is waited for: the timer stops.
    Stop,
    /// The last try may still be answered.
    Loading,
    Try,
    GaveUp,
}

/// The wait of one Run tab, on a timer of the pane that shows it. Idle while there is no wait.
///
/// A wait starts with an answer that is none, and ends when a page answers, when the browser goes to another address or
/// when the run is served again. In between, each try replaces the one before it: by itself when that one was answered or
/// took longer than [`TRY_FOR`], and at once when it is asked for.
#[derive(Default)]
pub struct PreviewRetry {
    pub(crate) timer: usize,
    /// The pane showing the tab.
    host: Option<HWND>,
    /// The pane the timer runs on.
    armed: Option<HWND>,
    wait: Option<Wait>,
}

impl PreviewRetry {
    /// `timer` is an id free on the panes' windows.
    pub fn new(timer: usize) -> PreviewRetry {
        PreviewRetry { timer, ..Default::default() }
    }

    /// The tab's status takes the page's place.
    pub fn covers(&self) -> bool {
        self.wait.is_some()
    }

    fn trying(&self) -> bool {
        self.host.is_some() && self.wait.as_ref().is_some_and(|w| !w.gave_up)
    }

    /// Takes in the browser's latest navigation. One to another address ends the wait.
    pub(crate) fn note(&mut self, served: Option<&str>, navigation: Option<&Navigation>, now: Instant) {
        let (Some(served), Some(navigation)) = (served, navigation) else {
            self.wait = None;
            return;
        };
        let Some(outcome) = navigation.outcome else {
            if self.wait.as_ref().is_some_and(|w| !same_page(&w.url, &navigation.asked)) {
                self.wait = None;
            } else if let Some(wait) = self.wait.as_mut().filter(|_| navigation.arrived) {
                wait.url = navigation.url.clone();
                wait.committed = true;
            }
            return;
        };
        let since = self.wait.as_ref().map_or(now, |w| w.since);
        let step = preview_step(served, navigation, outcome, now.duration_since(since));
        let committed = navigation.arrived || self.wait.as_ref().is_some_and(|w| w.committed && same_page(&w.url, &navigation.url));
        self.wait = (step != Step::Show)
            .then(|| Wait { url: navigation.url.clone(), committed, outcome, since, gave_up: step == Step::GiveUp });
    }

    /// `loading` is how long the last try has gone without an answer, or `None` when it has one.
    pub(crate) fn due(&mut self, loading: Option<Duration>, now: Instant) -> Due {
        if !self.trying() {
            return Due::Stop;
        }
        let Some(wait) = &mut self.wait else { return Due::Stop };
        if now.duration_since(wait.since) >= RETRY_FOR {
            wait.gave_up = true;
            Due::GaveUp
        } else if loading.is_some_and(|time| time < TRY_FOR) {
            Due::Loading
        } else {
            Due::Try
        }
    }

    fn open(&self, web: Option<&WebView>) {
        if let (Some(wait), Some(web)) = (&self.wait, web) {
            web.reopen(&wait.url, wait.committed);
        }
    }

    /// Stops only a timer of its own: the screen now over this one may run another with the same id.
    fn arm(&mut self) {
        let on = self.host.filter(|_| self.trying());
        // SAFETY: the tab's own timer, on the window of the pane that shows it or showed it.
        unsafe {
            if let Some(old) = self.armed.filter(|_| self.armed != on) {
                let _ = KillTimer(Some(old), self.timer);
            }
            if on.is_some() {
                SetTimer(on, self.timer, RETRY_EVERY_MS, None);
            }
        }
        self.armed = on;
    }

    /// The browser reported a change, or the tab has another browser.
    pub fn follow(&mut self, served: Option<&str>, web: Option<&WebView>) {
        self.note(served, web.and_then(WebView::navigation).as_ref(), Instant::now());
        self.arm();
    }

    /// The timer fired; true when the tab has something else to show.
    pub fn tick(&mut self, web: Option<&WebView>) -> bool {
        let now = Instant::now();
        let loading = web.and_then(WebView::navigation).and_then(|n| n.loading(now));
        let due = self.due(loading, now);
        match due {
            Due::Try => self.open(web),
            Due::Loading => {
                if let Some(web) = web {
                    web.ask_status();
                }
            }
            Due::Stop | Due::GaveUp => {}
        }
        self.arm();
        due == Due::GaveUp
    }

    /// Tries again from the start, now and with all the time again, whatever the last try is doing: the button, a reload
    /// while the status is up, or the tab shown again.
    pub fn again(&mut self, web: Option<&WebView>) {
        if let Some(wait) = &mut self.wait {
            wait.since = Instant::now();
            wait.gave_up = false;
        }
        self.open(web);
        self.arm();
    }

    /// The pane that shows the tab, or `None` while it is hidden: nothing is tried then. Shown again, it tries again,
    /// unless it had given up.
    pub fn show(&mut self, web: Option<&WebView>, host: Option<HWND>) {
        if self.host == host {
            return;
        }
        let hidden = self.host.is_none();
        self.host = host;
        if hidden && self.trying() {
            self.again(web);
        } else {
            self.arm();
        }
    }

    /// The pane at `hwnd` shows something else, or nothing.
    pub fn hide(&mut self, hwnd: HWND) {
        if self.host == Some(hwnd) {
            self.show(None, None);
        }
    }

    /// The run is served again, or gone.
    pub fn stop(&mut self) {
        self.wait = None;
        self.arm();
    }

    /// The status, with `action` for its "Try again".
    pub fn layout(&self, doc: &mut Doc, x: i32, w: i32, action: i32) {
        let Some(wait) = &self.wait else { return };
        let t = theme();
        let why = unanswered(wait.outcome).unwrap_or_default();
        if wait.gave_up {
            let text = format!("The preview did not answer in {} minutes ({why}).", RETRY_FOR.as_secs() / 60);
            doc.text(x, w, &text, FontId::Body, t.danger, DT_WORDBREAK);
            doc.space(px(10));
            doc.button(x, 0, "\u{25B6} Try again", ButtonStyle::Bordered, action, 0, true);
        } else {
            let text = format!("The preview is not answering yet ({why}). Trying again\u{2026}");
            doc.text(x, w, &text, FontId::Body, t.muted, DT_WORDBREAK);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SERVED: &str = "https://8080.preview.example.com/";

    fn status(status: i32) -> Outcome {
        Outcome { status, ..Default::default() }
    }

    fn failed(error: i32) -> Outcome {
        Outcome { error, ..Default::default() }
    }

    fn page(url: &str, outcome: Option<Outcome>) -> Navigation {
        Navigation { id: Some(1), asked: url.into(), url: url.into(), outcome, ..Default::default() }
    }

    fn after(seconds: u64) -> Duration {
        Duration::from_secs(seconds)
    }

    fn shown() -> PreviewRetry {
        PreviewRetry { host: Some(HWND::default()), ..PreviewRetry::new(1) }
    }

    fn step(outcome: Outcome) -> Step {
        preview_step(SERVED, &page(SERVED, Some(outcome)), outcome, Duration::ZERO)
    }

    /// A shown tab whose page has just ended with a 502.
    fn waiting(now: Instant) -> PreviewRetry {
        let mut retry = shown();
        retry.note(Some(SERVED), Some(&page(SERVED, Some(status(502)))), now);
        assert!(retry.covers());
        retry
    }

    #[test]
    fn only_a_gateway_or_a_failed_connection_is_tried_again() {
        for code in [502, 504, 520, 521, 522, 523, 524, 525, 526, 527, 530] {
            assert_eq!(step(status(code)), Step::Retry, "{code}");
        }
        for code in [200, 204, 302, 401, 403, 404, 419, 429, 500, 501, 505, 519, 531] {
            assert_eq!(step(status(code)), Step::Show, "{code}");
        }
        for error in [6, 7, 8, 10, 11, 12, 13] {
            assert_eq!(step(failed(error)), Step::Retry, "{error}");
            // With an answer, the status decides.
            assert_eq!(step(Outcome { status: 500, ..failed(error) }), Step::Show, "{error}");
        }
        // Unknown, certificates, a download (9), a navigation given up for another (14), redirects, credentials.
        for error in [0, 1, 2, 3, 4, 5, 9, 14, 15, 16, 17, 18] {
            assert_eq!(step(failed(error)), Step::Show, "{error}");
        }
    }

    #[test]
    fn a_503_is_tried_again_only_when_it_is_cloudflares() {
        assert_eq!(step(status(503)), Step::Show);
        assert_eq!(step(Outcome { cloudflare: true, ..status(503) }), Step::Retry);
    }

    #[test]
    fn only_pages_of_the_served_address_that_send_no_form_are_tried_again() {
        let bad = status(502);
        let decide = |navigation: Navigation| preview_step(SERVED, &navigation, bad, Duration::ZERO);
        assert_eq!(decide(page("https://8080.preview.example.com/orders?page=2#top", None)), Step::Retry);
        for url in ["https://3000.preview.example.com/", "http://8080.preview.example.com/", "https://example.com/", "about:blank"] {
            assert_eq!(decide(page(url, None)), Step::Show, "{url}");
        }
        assert_eq!(decide(Navigation { posted: true, ..page(SERVED, None) }), Step::Show);
        // Where its redirects led counts, not where it started.
        assert_eq!(decide(Navigation { asked: SERVED.into(), ..page("https://login.example.com/", None) }), Step::Show);
        assert_eq!(decide(Navigation { asked: "https://login.example.com/".into(), ..page(SERVED, None) }), Step::Retry);
    }

    #[test]
    fn it_gives_up_when_its_time_runs_out() {
        let decide = |waited| preview_step(SERVED, &page(SERVED, None), status(502), waited);
        assert_eq!(decide(RETRY_FOR - Duration::from_millis(1)), Step::Retry);
        assert_eq!(decide(RETRY_FOR), Step::GiveUp);
    }

    #[test]
    fn the_wait_tries_again_until_the_page_answers() {
        let start = Instant::now();
        let mut retry = waiting(start);
        assert_eq!(retry.due(None, start + after(3)), Due::Try);
        // The try under way keeps the status up and is given its time.
        retry.note(Some(SERVED), Some(&page(SERVED, None)), start + after(4));
        assert!(retry.covers());
        assert_eq!(retry.due(Some(after(2)), start + after(6)), Due::Loading);
        retry.note(Some(SERVED), Some(&page(SERVED, Some(failed(WEB_ERROR_CANNOT_CONNECT)))), start + after(7));
        assert_eq!(retry.wait.as_ref().unwrap().since, start);
        // The app answers, if only with an error of its own.
        retry.note(Some(SERVED), Some(&page(SERVED, Some(status(500)))), start + after(10));
        assert!(!retry.covers());
        assert_eq!(retry.due(None, start + after(13)), Due::Stop);
    }

    #[test]
    fn a_page_that_answered_is_never_opened_again() {
        let mut retry = shown();
        let now = Instant::now();
        for navigation in [page(SERVED, None), page(SERVED, Some(status(200))), page(SERVED, Some(failed(9)))] {
            retry.note(Some(SERVED), Some(&navigation), now);
            assert!(!retry.covers());
            assert_eq!(retry.due(None, now), Due::Stop);
        }
    }

    #[test]
    fn a_page_that_arrived_is_shown_while_the_rest_of_it_loads() {
        let start = Instant::now();
        let mut retry = waiting(start);
        // Arrived, but it has not said its status.
        let loading = Navigation { arrived: true, ..page(SERVED, None) };
        retry.note(Some(SERVED), Some(&loading), start + after(3));
        assert!(retry.covers());
        retry.note(Some(SERVED), Some(&Navigation { outcome: Some(status(200)), ..loading }), start + after(3));
        assert!(!retry.covers());
        assert_eq!(retry.due(None, start + RETRY_FOR), Due::Stop);
    }

    #[test]
    fn a_try_that_hangs_does_not_hold_up_the_next_ones() {
        let start = Instant::now();
        let mut retry = waiting(start);
        assert_eq!(retry.due(Some(TRY_FOR - after(1)), start + TRY_FOR), Due::Loading);
        assert_eq!(retry.due(Some(TRY_FOR), start + TRY_FOR), Due::Try);
        // There is time for another after two that hang.
        assert!(TRY_FOR * 2 < RETRY_FOR);
    }

    #[test]
    fn the_fragment_does_not_make_it_another_page() {
        let now = Instant::now();
        let orders = format!("{SERVED}#/orders");
        let mut retry = shown();
        retry.note(Some(SERVED), Some(&Navigation { arrived: true, ..page(&orders, Some(status(502))) }), now);
        // The document is there: it is reloaded, fragment and all.
        let wait = retry.wait.as_ref().unwrap();
        assert!(wait.committed && wait.url == orders);
        retry.note(Some(SERVED), Some(&page(&format!("{SERVED}#/other"), None)), now);
        assert!(retry.covers());
        // A try with no answer at all leaves the same document there.
        retry.note(Some(SERVED), Some(&page(&orders, Some(failed(WEB_ERROR_TIMEOUT)))), now);
        assert!(retry.wait.as_ref().unwrap().committed);
        retry.note(Some(SERVED), Some(&page(&format!("{SERVED}orders"), Some(failed(WEB_ERROR_TIMEOUT)))), now);
        assert!(!retry.wait.as_ref().unwrap().committed);
    }

    #[test]
    fn it_gives_up_once_and_leaves_the_last_try_to_answer() {
        let start = Instant::now();
        let mut retry = waiting(start);
        let end = start + RETRY_FOR;
        assert_eq!(retry.due(Some(after(5)), end), Due::GaveUp);
        assert_eq!(retry.due(None, end), Due::Stop);
        // That try failing changes nothing, and its answer shows the page.
        retry.note(Some(SERVED), Some(&page(SERVED, Some(status(504)))), end);
        assert!(retry.covers());
        assert_eq!(retry.due(None, end), Due::Stop);
        retry.note(Some(SERVED), Some(&page(SERVED, Some(status(200)))), end);
        assert!(!retry.covers());
    }

    #[test]
    fn it_follows_the_pane_that_shows_the_tab() {
        // Not real windows: setting their timers fails, which changes nothing here.
        let (docked, detached) = (HWND(1 as _), HWND(2 as _));
        let mut retry = waiting(Instant::now());
        retry.show(None, Some(docked));
        retry.show(None, Some(detached));
        assert_eq!((retry.host, retry.armed), (Some(detached), Some(detached)));
        // The pane it left says that it hides its content.
        retry.hide(docked);
        assert!(retry.trying());
        retry.hide(detached);
        assert_eq!((retry.host, retry.armed), (None, None));
        assert!(retry.covers());
    }

    #[test]
    fn going_elsewhere_hiding_the_tab_or_losing_the_run_ends_the_tries() {
        let now = Instant::now();
        let mut retry = waiting(now);
        retry.note(Some(SERVED), Some(&page("https://example.com/", None)), now);
        assert!(!retry.covers());

        let mut retry = waiting(now);
        retry.host = None;
        assert_eq!(retry.due(None, now), Due::Stop);
        assert!(retry.covers());

        let mut retry = waiting(now);
        retry.note(None, None, now);
        assert!(!retry.covers());
    }
}
