//! Follow pinned conversations using the same session states as the Status view.

use briareus_core::models::Session;
use briareus_core::session_overview::{SessionState, session_state};

const APP_ID: &str = "Okanet.Briareus";

fn identity_registration() -> (String, &'static str, &'static str) {
    (format!(r"Software\Classes\AppUserModelId\{APP_ID}"), "DisplayName", "Briareus")
}

fn transition(previous: Option<&Session>, next: &Session) -> Option<&'static str> {
    let previous = previous?;
    let before = session_state(previous);
    let after = session_state(next);
    let ended = next.raw.get("endedAt").str_nonempty().is_some_and(|ended| {
        previous.raw.get("endedAt").str() != Some(ended)
    });
    match after {
        SessionState::Waiting if before != after || ended => Some("Needs your answer"),
        SessionState::Ready if before == SessionState::Working || ended => Some("Turn finished"),
        SessionState::Failed if before != after => Some("Session failed"),
        _ => None,
    }
}

fn payload(session: &Session, status: &str) -> String {
    fn escape(text: &str) -> String {
        text.chars()
            .filter(|c| matches!(c, '\t' | '\n' | '\r' | '\u{20}'..='\u{D7FF}' | '\u{E000}'..='\u{FFFD}' | '\u{10000}'..='\u{10FFFF}'))
            .collect::<String>().replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
    }
    let title = escape(session.display_title());
    let status = escape(status);
    let repo = escape(session.repo().unwrap_or(""));
    format!("<toast><visual><binding template=\"ToastGeneric\"><text>{title}</text><text>{status}</text><text>{repo}</text></binding></visual></toast>")
}

#[cfg(not(test))]
pub(crate) use platform::*;

#[cfg(not(test))]
mod platform {
    use super::{APP_ID, identity_registration, payload, transition};
    use crate::{app, store};
    use briareus_core::api::ApiClient;
    use briareus_core::credentials::settings_read_session_pins;
    use briareus_core::json::Json;
    use briareus_core::models::{Session, sessions_parse};
    use briareus_core::strutil::utf8_to_wide;
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::sync::Arc;
    use windows::Data::Xml::Dom::XmlDocument;
    use windows::Foundation::TypedEventHandler;
    use windows::UI::Notifications::{ToastNotification, ToastNotificationManager};
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::System::Diagnostics::Debug::OutputDebugStringW;
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, REG_SZ, RegSetKeyValueW};
    use windows::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID;
    use windows::Win32::UI::WindowsAndMessaging::{
        IsIconic, KillTimer, PostMessageW, SW_RESTORE, SetTimer, ShowWindow, WM_APP,
    };
    use windows::core::{HSTRING, PCWSTR};

    const POLL_MS: u32 = 7000;
    pub const TIMER: usize = 0x544F;
    pub const WM_OPEN: u32 = WM_APP + 6;

    #[derive(Default)]
    struct Monitor {
        client: Option<Arc<ApiClient>>,
        followed: HashMap<String, Option<Session>>,
        toasts: HashMap<String, (usize, ToastNotification)>,
        // Keep increasing across pairing changes so a queued click cannot open a different server's session.
        next_click: usize,
        request: store::Slot,
    }

    thread_local! {
        static MONITOR: RefCell<Monitor> = RefCell::new(Monitor::default());
    }

    fn register_identity() {
        let (path, name, value) = identity_registration();
        let path = utf8_to_wide(&path);
        let name = utf8_to_wide(name);
        let value = utf8_to_wide(value);
        // SAFETY: terminated UTF-16 strings and a byte count that includes the value's terminator.
        unsafe {
            let _ = RegSetKeyValueW(
                HKEY_CURRENT_USER, PCWSTR(path.as_ptr()), PCWSTR(name.as_ptr()), REG_SZ.0,
                Some(value.as_ptr().cast()), size_of_val(value.as_slice()) as u32,
            );
        }
    }

    pub fn identify() {
        register_identity();
        let id = utf8_to_wide(APP_ID);
        // SAFETY: a terminated AppUserModelID, set before creating the main window.
        let _ = unsafe { SetCurrentProcessExplicitAppUserModelID(PCWSTR(id.as_ptr())) };
    }

    pub fn scope_changed(hwnd: HWND) {
        let (client, origin) = store::with_store(|s| (s.client.clone(), s.server.clone()));
        let pins = origin.filter(|_| store::supports("sessions")).map(|origin| settings_read_session_pins(&origin)).unwrap_or_default();
        let watch = !pins.is_empty();
        MONITOR.with_borrow_mut(|m| {
            if !m.client.as_ref().zip(client.as_ref()).is_some_and(|(a, b)| Arc::ptr_eq(a, b)) {
                m.client = client;
                m.followed.clear();
                m.toasts.clear();
                m.request = None;
            }
            m.followed.retain(|id, _| pins.contains(id));
            m.toasts.retain(|id, _| pins.contains(id));
            for id in pins {
                m.followed.entry(id).or_default();
            }
            if !watch {
                m.request = None;
            }
        });
        // SAFETY: the app's main window owns this timer.
        unsafe {
            if watch {
                SetTimer(Some(hwnd), TIMER, POLL_MS, None);
            } else {
                let _ = KillTimer(Some(hwnd), TIMER);
            }
        }
    }

    pub fn pins_changed(hwnd: HWND, session: &Session) {
        scope_changed(hwnd);
        MONITOR.with_borrow_mut(|m| {
            if let Some(slot) = m.followed.get_mut(session.id())
                && slot.is_none()
            {
                *slot = Some(session.clone());
            }
        });
    }

    pub fn poll(hwnd: HWND) {
        MONITOR.with_borrow_mut(|m| {
            if m.followed.is_empty() || !store::supports("sessions") || store::is_pending(&m.request) {
                return;
            }
            let Some(client) = m.client.clone() else { return };
            m.request = Some(store::call_background("sessions", Json::object(), 0, move |req| {
                MONITOR.with_borrow_mut(|m| m.request = None);
                if !store::with_store(|s| s.client.as_ref().is_some_and(|c| Arc::ptr_eq(c, &client))) {
                    return;
                }
                let delay = store::poll_delay_ms(POLL_MS as i32, i32::from(!req.ok), req.error.as_ref().map_or(-1.0, |e| e.retry_after));
                // SAFETY: a timer on the app's main window.
                unsafe { SetTimer(Some(hwnd), TIMER, delay as u32, None) };
                if let Some(sessions) = req.result.as_ref().filter(|_| req.ok).and_then(sessions_parse) {
                    observe(hwnd, sessions);
                }
            }));
        });
    }

    fn observe(hwnd: HWND, sessions: Vec<Session>) {
        let notices = MONITOR.with_borrow_mut(|m| {
            let mut current = Vec::new();
            for (id, previous) in &mut m.followed {
                let session = sessions.iter().find(|session| session.id() == id);
                if let Some(session) = session {
                    if let Some(status) = transition(previous.as_ref(), session) {
                        m.next_click += 1;
                        current.push((session.clone(), status, m.next_click));
                    }
                } else {
                    m.toasts.remove(id);
                }
                *previous = session.cloned();
            }
            current
        });
        for (session, status, click) in notices {
            match show(hwnd, &session, status, click) {
                Ok(toast) => MONITOR.with_borrow_mut(|m| {
                    m.toasts.insert(session.id().to_owned(), (click, toast));
                }),
                Err(error) => {
                    let message = utf8_to_wide(&format!("Briareus warning: Could not show Windows notification: {error}\n"));
                    // SAFETY: sends a terminated string to the Windows debug output.
                    unsafe { OutputDebugStringW(PCWSTR(message.as_ptr())) };
                }
            }
        }
    }

    fn show(hwnd: HWND, session: &Session, status: &str, click: usize) -> windows::core::Result<ToastNotification> {
        let toast_xml = XmlDocument::new()?;
        toast_xml.LoadXml(&HSTRING::from(payload(session, status)))?;
        let toast = ToastNotification::CreateToastNotification(&toast_xml)?;
        toast.SetTag(&HSTRING::from(session.id()))?;
        let address = hwnd.0 as usize;
        toast.Activated(&TypedEventHandler::new(move |_, _| {
            // SAFETY: only the numeric click id crosses from the notification thread to the app's UI thread.
            unsafe { PostMessageW(Some(HWND(address as _)), WM_OPEN, WPARAM(click), LPARAM(0)) }
        }))?;
        ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(APP_ID))?.Show(&toast)?;
        Ok(toast)
    }

    pub fn open(hwnd: HWND, click: usize) {
        let client = store::with_store(|s| s.client.clone());
        let session = MONITOR.with_borrow(|m| {
            let (old, current) = m.client.as_ref().zip(client.as_ref())?;
            if !Arc::ptr_eq(old, current) {
                return None;
            }
            let (id, _) = m.toasts.iter().find(|(_, (token, _))| *token == click)?;
            m.followed.get(id)?.clone()
        });
        if let Some(session) = session {
            // SAFETY: restores our own main window.
            unsafe {
                if IsIconic(hwnd).as_bool() {
                    let _ = ShowWindow(hwnd, SW_RESTORE);
                }
            }
            app::show_detail(crate::screens::conversation::new(&session));
            app::bring_forward(hwnd);
        }
    }

    pub fn stop(hwnd: HWND) {
        // SAFETY: only cancels the timer on the main window.
        unsafe { let _ = KillTimer(Some(hwnd), TIMER); }
        MONITOR.with_borrow_mut(|m| *m = Monitor::default());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use briareus_core::json::Json;

    fn session(status: &str, awaiting: bool, ended: Option<&str>) -> Session {
        let mut value = Json::object();
        value.set_str("id", Some("s1"));
        value.set_str("repo", Some("owner/project"));
        value.set_str("title", Some("Review <parser> & tests"));
        value.set_str("status", Some(status));
        value.set_str("endedAt", ended);
        value.set_bool("awaitingAnswer", awaiting);
        Session::parse(&value).unwrap()
    }

    #[test]
    fn notification_identity_registers_the_branded_display_name() {
        let (path, name, value) = identity_registration();
        assert_eq!(path, r"Software\Classes\AppUserModelId\Okanet.Briareus");
        assert_eq!((name, value), ("DisplayName", "Briareus"));
    }

    #[test]
    fn only_new_outcomes_after_the_baseline_notify() {
        let running = session("running", false, None);
        let waiting = session("idle", true, Some("first"));
        let ready = session("idle", false, Some("second"));
        let fast_turn = session("idle", false, Some("third"));
        let failed = session("failed", false, None);
        let closed = session("closed", false, None);

        assert_eq!(transition(None, &waiting), None);
        assert_eq!(transition(None, &ready), None);
        assert_eq!(transition(Some(&running), &running), None);
        assert_eq!(transition(Some(&running), &waiting), Some("Needs your answer"));
        assert_eq!(transition(Some(&waiting), &waiting), None);
        assert_eq!(transition(Some(&running), &session("idle", false, None)), Some("Turn finished"));
        assert_eq!(transition(Some(&ready), &ready), None);
        assert_eq!(transition(Some(&ready), &fast_turn), Some("Turn finished"));
        assert_eq!(transition(Some(&running), &failed), Some("Session failed"));
        assert_eq!(transition(Some(&failed), &failed), None);
        assert_eq!(transition(Some(&running), &closed), None);
    }

    #[test]
    fn payload_includes_escaped_title_status_and_repository() {
        let xml = payload(&session("idle", true, None), "Needs your answer");
        assert!(xml.contains("template=\"ToastGeneric\""));
        assert!(xml.contains("<text>Review &lt;parser&gt; &amp; tests</text>"));
        assert!(xml.contains("<text>Needs your answer</text>"));
        assert!(xml.contains("<text>owner/project</text>"));
    }
}
