//! A served page that does not answer yet, for both Run tabs. The app or its Cloudflare tunnel is often not up when the
//! tab opens: the tab then says so in place of the browser's error page, and opens the address again by itself until it
//! answers or [`RETRY_FOR`] runs out.

use crate::doc::{ButtonStyle, Doc};
use crate::screens::Cx;
use crate::theme::{DT_WORDBREAK, FontId, px, theme};
use crate::webview::{
    Navigation, Outcome, WEB_ERROR_CANNOT_CONNECT, WEB_ERROR_CONNECTION_RESET, WEB_ERROR_DISCONNECTED,
    WEB_ERROR_HOST_NAME_NOT_RESOLVED, WEB_ERROR_INVALID_SERVER_RESPONSE, WEB_ERROR_SERVER_UNREACHABLE, WEB_ERROR_TIMEOUT, WebView,
};
use briareus_core::preview::same_origin;
use std::time::{Duration, Instant};
use windows::Win32::UI::WindowsAndMessaging::{KillTimer, SetTimer};

pub(crate) const RETRY_EVERY_MS: u32 = 3000;
pub(crate) const RETRY_FOR: Duration = Duration::from_secs(120);

/// What a navigation that ended calls for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    /// The page is shown, whatever it says.
    Show,
    /// Nothing answers yet: it is asked again in a while.
    Retry,
    /// Nothing answered in all the time given.
    GiveUp,
}

/// Why nothing answered, or `None` when something did: a status only a gateway gives, or a connection that failed. The
/// app's own errors are its answers. Of the 503s, only Cloudflare's counts.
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

/// What to do about `navigation`, which ended with `outcome` after nothing answered for `waited`. Only a page of the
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
    outcome: Outcome,
    since: Instant,
    gave_up: bool,
}

/// What the timer calls for.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Due {
    /// Nothing is waited for: the timer stops.
    Stop,
    /// The last try is still loading.
    Loading,
    Open(String),
    GaveUp,
}

/// The wait of one Run tab, on a timer of its pane's window. Idle while there is no wait.
#[derive(Default)]
pub struct PreviewRetry {
    pub(crate) timer: usize,
    shown: bool,
    armed: bool,
    wait: Option<Wait>,
}

impl PreviewRetry {
    /// `timer` is an id free on the pane's window.
    pub fn new(timer: usize) -> PreviewRetry {
        PreviewRetry { timer, ..Default::default() }
    }

    /// The tab's status takes the page's place.
    pub fn covers(&self) -> bool {
        self.wait.is_some()
    }

    fn trying(&self) -> bool {
        self.shown && self.wait.as_ref().is_some_and(|w| !w.gave_up)
    }

    /// Takes in the browser's latest navigation. One to another address ends the wait.
    pub(crate) fn note(&mut self, served: Option<&str>, navigation: Option<&Navigation>, now: Instant) {
        let (Some(served), Some(navigation)) = (served, navigation) else {
            self.wait = None;
            return;
        };
        let Some(outcome) = navigation.outcome else {
            if self.wait.as_ref().is_some_and(|w| w.url != navigation.asked) {
                self.wait = None;
            }
            return;
        };
        let since = self.wait.as_ref().map_or(now, |w| w.since);
        let step = preview_step(served, navigation, outcome, now.duration_since(since));
        self.wait = (step != Step::Show)
            .then(|| Wait { url: navigation.url.clone(), outcome, since, gave_up: step == Step::GiveUp });
    }

    pub(crate) fn due(&mut self, loading: bool, now: Instant) -> Due {
        if !self.trying() {
            return Due::Stop;
        }
        let Some(wait) = &mut self.wait else { return Due::Stop };
        if now.duration_since(wait.since) >= RETRY_FOR {
            wait.gave_up = true;
            Due::GaveUp
        } else if loading {
            Due::Loading
        } else {
            Due::Open(wait.url.clone())
        }
    }

    /// Gives the wait all its time again.
    pub(crate) fn restart(&mut self, now: Instant) {
        if let Some(wait) = &mut self.wait {
            wait.since = now;
            wait.gave_up = false;
        }
    }

    /// Stops only a timer of its own: the screen now over this one may run another with the same id.
    fn arm(&mut self, cx: &Cx) {
        let Some(hwnd) = cx.hwnd() else { return };
        let armed = self.armed;
        self.armed = self.trying();
        // SAFETY: the tab's own timer on its pane's window.
        unsafe {
            if self.armed {
                SetTimer(Some(hwnd), self.timer, RETRY_EVERY_MS, None);
            } else if armed {
                let _ = KillTimer(Some(hwnd), self.timer);
            }
        }
    }

    /// The browser reported a change, or the tab has another browser.
    pub fn follow(&mut self, cx: &Cx, served: Option<&str>, web: Option<&WebView>) {
        self.note(served, web.and_then(WebView::navigation).as_ref(), Instant::now());
        self.arm(cx);
    }

    /// The timer fired; true when the tab has something else to show.
    pub fn tick(&mut self, cx: &Cx, web: Option<&WebView>) -> bool {
        let loading = web.and_then(WebView::navigation).is_some_and(|n| n.outcome.is_none());
        let due = self.due(loading, Instant::now());
        if let Due::Open(url) = &due
            && let Some(web) = web
        {
            // Opened, not reloaded: that is always a GET.
            web.navigate(url);
        }
        self.arm(cx);
        due == Due::GaveUp
    }

    /// Tries again from the start: the button, or a reload while the status is up.
    pub fn again(&mut self, cx: &Cx, web: Option<&WebView>) {
        self.restart(Instant::now());
        self.tick(cx, web);
    }

    /// The tab was shown or hidden. Nothing is tried while it is hidden; shown again, it has all its time again, unless
    /// it had given up.
    pub fn visible(&mut self, cx: &Cx, web: Option<&WebView>, shown: bool) {
        if self.shown == shown {
            return;
        }
        self.shown = shown;
        if self.trying() {
            self.again(cx, web);
        } else {
            self.arm(cx);
        }
    }

    /// The run is served again, or gone.
    pub fn stop(&mut self, cx: &Cx) {
        self.wait = None;
        self.arm(cx);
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
        Navigation { asked: url.into(), url: url.into(), outcome, ..Default::default() }
    }

    fn step(outcome: Outcome) -> Step {
        preview_step(SERVED, &page(SERVED, Some(outcome)), outcome, Duration::ZERO)
    }

    /// A shown tab whose page has just ended with a 502.
    fn waiting(now: Instant) -> PreviewRetry {
        let mut retry = PreviewRetry { shown: true, ..PreviewRetry::new(1) };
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
    fn the_wait_opens_the_page_until_it_answers() {
        let start = Instant::now();
        let mut retry = waiting(start);
        let later = start + Duration::from_secs(3);
        assert_eq!(retry.due(false, later), Due::Open(SERVED.into()));
        // The try under way keeps the status up and is not cut short.
        retry.note(Some(SERVED), Some(&page(SERVED, None)), later);
        assert!(retry.covers());
        assert_eq!(retry.due(true, later), Due::Loading);
        retry.note(Some(SERVED), Some(&page(SERVED, Some(failed(WEB_ERROR_CANNOT_CONNECT)))), later);
        assert_eq!(retry.wait.as_ref().unwrap().since, start);
        // The app answers, if only with an error of its own.
        retry.note(Some(SERVED), Some(&page(SERVED, Some(status(500)))), later);
        assert!(!retry.covers());
        assert_eq!(retry.due(false, later), Due::Stop);
    }

    #[test]
    fn a_page_that_answered_is_never_opened_again() {
        let mut retry = PreviewRetry { shown: true, ..PreviewRetry::new(1) };
        let now = Instant::now();
        for navigation in [page(SERVED, None), page(SERVED, Some(status(200))), page(SERVED, Some(failed(9)))] {
            retry.note(Some(SERVED), Some(&navigation), now);
            assert!(!retry.covers());
            assert_eq!(retry.due(false, now), Due::Stop);
        }
    }

    #[test]
    fn it_gives_up_once_and_starts_over_when_asked() {
        let start = Instant::now();
        let mut retry = waiting(start);
        let end = start + RETRY_FOR;
        // Even with a try still loading.
        assert_eq!(retry.due(true, end), Due::GaveUp);
        assert_eq!(retry.due(false, end), Due::Stop);
        // That try failing changes nothing; its answer would show the page.
        retry.note(Some(SERVED), Some(&page(SERVED, Some(status(504)))), end);
        assert!(retry.covers());
        assert_eq!(retry.due(false, end), Due::Stop);
        retry.restart(end);
        assert_eq!(retry.due(false, end), Due::Open(SERVED.into()));
    }

    #[test]
    fn going_elsewhere_hiding_the_tab_or_losing_the_run_ends_the_tries() {
        let now = Instant::now();
        let mut retry = waiting(now);
        retry.note(Some(SERVED), Some(&page("https://example.com/", None)), now);
        assert!(!retry.covers());

        let mut retry = waiting(now);
        retry.shown = false;
        assert_eq!(retry.due(false, now), Due::Stop);
        assert!(retry.covers());

        let mut retry = waiting(now);
        retry.note(None, None, now);
        assert!(!retry.covers());
    }
}
