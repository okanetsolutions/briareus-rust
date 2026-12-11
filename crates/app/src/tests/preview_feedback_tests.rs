use super::attach_tests::route;
use super::browser_tests::SCREENSHOT_PNG;
use crate::screens::preview_feedback::{self, ACT_MARK, ACT_SEND};
use crate::testing::{ScreenFixture, draw, find, modal_answer};
use briareus_core::api::TransportResponse;
use briareus_core::browser::base64_decode;
use briareus_core::json::Json;
use std::sync::{Arc, Mutex};
use windows::Win32::Foundation::POINT;
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::UI::Input::KeyboardAndMouse::GetActiveWindow;
use windows::Win32::UI::WindowsAndMessaging::{IDCANCEL, IDOK, SetDlgItemTextW};
use windows::core::w;

fn routes() -> Vec<briareus_core::models::Route> {
    vec![
        route("GET", "/sessions/{id}/preview", "read"),
        route("GET", "/sessions/{id}/browser/screenshot", "read"),
        route("POST", "/sessions/{id}/preview/feedback", "manage"),
        route("POST", "/uploads", "manage"),
    ]
}

#[test]
fn preview_feedback_uses_the_marked_png_and_does_not_send_on_cancel() {
    for (failure, error) in [
        ("", None),
        ("upload", Some("Upload refused")),
        ("post", Some("Feedback refused")),
    ] {
        let mut f = ScreenFixture::new(routes());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let wire = seen.clone();
        let png = base64_decode(SCREENSHOT_PNG.as_bytes()).unwrap();
        f.wrap_transport(move |_, req| {
            let path = req.url.strip_prefix("https://example.com/api/v1/").unwrap();
            wire.lock().unwrap().push((req.method.to_string(), path.to_string(), req.body.to_vec()));
            let (status, media, body) = match path {
                "sessions/s1/preview" => (200, "application/json", br#"{"links":[{"url":"https://preview.test/"}]}"#.to_vec()),
                "sessions/s1/browser/screenshot" => (200, "image/png", png.clone()),
                "uploads?name=preview-feedback.png" if failure == "upload" => {
                    (400, "application/json", br#"{"error":"Upload refused"}"#.to_vec())
                }
                "uploads?name=preview-feedback.png" => (201, "application/json", br#"{"file":{"id":"shot-id"}}"#.to_vec()),
                "sessions/s1/preview/feedback" if failure == "post" => (400, "application/json", br#"{"error":"Feedback refused"}"#.to_vec()),
                "sessions/s1/preview/feedback" => (200, "application/json", br#"{"session":{"id":"s1"}}"#.to_vec()),
                _ => panic!("Unexpected path {path}"),
            };
            Ok(TransportResponse { status, content_type: Some(media.into()), retry_after: None, body })
        });
        let s = preview_feedback::new("s1", "https://preview.test/settings");
        let pane = f.mount(&s);
        s.with(|s, cx| s.visible(cx, true));
        f.pump(2);
        let doc = draw(&s);
        let screenshot = doc.items.iter().find(|it| it.action == ACT_MARK).unwrap();
        let origin = pane.to_content(0, 0);
        let mut point = POINT { x: screenshot.rc.left + 2 - origin.x, y: screenshot.rc.top + 1 - origin.y };
        // SAFETY: converts client coordinates of the test pane to the screen point action receives.
        assert!(unsafe { ClientToScreen(pane.hwnd(), &mut point) }.as_bool());
        s.with(|s, cx| s.action(cx, ACT_MARK, 0, point));

        modal_answer(&s, ACT_SEND, 0, IDCANCEL.0, None);
        assert_eq!(seen.lock().unwrap().len(), 2);
        modal_answer(&s, ACT_SEND, 0, IDOK.0, Some(Box::new(|| {
            // SAFETY: the hook runs on the dialog thread before the answer is handled.
            unsafe {
                SetDlgItemTextW(GetActiveWindow(), crate::dialogs::ids::IDC_TITLE, w!("Align this field")).unwrap();
            }
        })));
        f.pump(if failure == "upload" { 1 } else { 2 });

        let seen = seen.lock().unwrap();
        assert_eq!((&*seen[0].0, &*seen[0].1), ("GET", "sessions/s1/preview"));
        assert_eq!((&*seen[1].0, &*seen[1].1), ("GET", "sessions/s1/browser/screenshot"));
        assert_eq!((&*seen[2].0, &*seen[2].1), ("POST", "uploads?name=preview-feedback.png"));
        assert_eq!(seen[2].2, base64_decode(SCREENSHOT_PNG.as_bytes()).unwrap());
        if failure == "upload" {
            assert_eq!(seen.len(), 3);
        } else {
            assert_eq!((&*seen[3].0, &*seen[3].1), ("POST", "sessions/s1/preview/feedback"));
            let expected = Json::parse_str(r#"{"url":"https://preview.test/settings","text":"Align this field","uploadId":"shot-id","width":4,"height":2,"x":2,"y":1}"#).unwrap();
            assert_eq!(Json::parse(&seen[3].2), Some(expected));
        }
        let doc = draw(&s);
        if let Some(error) = error {
            assert!(doc.items.iter().any(|it| it.text.as_deref().is_some_and(|text| text.contains(error))));
            assert!(find(&doc, "Preview feedback sent").is_none());
        } else {
            assert!(find(&doc, "Preview feedback sent").is_some());
        }
        s.destroy();
    }
}

#[test]
fn feedback_stops_before_upload_when_the_page_or_capture_is_unavailable() {
    for (preview, screenshot, expected) in [
        (404, 200, "Preview is gone"),
        (200, 409, "Browser is gone"),
        (200, 200, "could not be used"),
        (201, 200, "Open this session’s preview"),
    ] {
        let mut f = ScreenFixture::new(routes());
        f.wrap_transport(move |_, req| {
            let (status, body) = if req.url.ends_with("/preview") {
                (preview, match preview {
                    404 => br#"{"error":"Preview is gone"}"#.as_slice(),
                    201 => br#"{"links":[{"url":"https://another.test/"}]}"#,
                    _ => br#"{"links":[{"url":"https://preview.test/"}]}"#,
                })
            } else if req.url.ends_with("/browser/screenshot") && preview == 200 {
                (screenshot, if screenshot == 409 { br#"{"error":"Browser is gone"}"#.as_slice() } else { b"bad PNG" })
            } else {
                panic!("Unexpected request {}", req.url);
            };
            Ok(TransportResponse { status, content_type: Some("application/json".into()), retry_after: None, body: body.to_vec() })
        });
        let s = preview_feedback::new("s1", "https://preview.test/");
        f.mount(&s);
        s.with(|s, cx| s.visible(cx, true));
        f.pump(if preview == 200 { 2 } else { 1 });
        let doc = draw(&s);
        assert!(doc.items.iter().any(|it| it.text.as_deref().is_some_and(|text| text.contains(expected))));
        assert!(!doc.items.iter().any(|it| it.action == ACT_SEND));
        s.destroy();
    }
}
