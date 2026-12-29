use briareus_core::api::{ApiClient, ServerAddress, StubTransport};
use briareus_core::json::Json;
use briareus_core::preview::{preview_page, preview_url, qa_video_file, same_origin};

const TOKEN: &str = "brm_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

fn client() -> (ApiClient, std::sync::Arc<StubTransport>) {
    let address = ServerAddress::parse("https://example.com").unwrap();
    let client = ApiClient::new(&address, TOKEN).unwrap();
    let stub = StubTransport::new();
    client.set_transport(stub.clone());
    (client, stub)
}

#[test]
fn preview_record_uses_a_read_and_only_displays_web_links() {
    let (client, stub) = client();
    stub.json(200, r#"{"title":"Session","links":[{"url":"javascript:alert(1)"},{"url":"https://preview.test/"},{"url":"http://localhost:3000/"}]}"#);
    let args = Json::parse_str(r#"{"id":"a/b #"}"#).unwrap();
    let response = client.call("sessionsPreview", &args, 0).unwrap();
    let request = stub.state();
    assert_eq!(request.last_method.as_deref(), Some("GET"));
    assert_eq!(request.last_url.as_deref(), Some("https://example.com/api/v1/sessions/a%2Fb%20%23/preview"));
    assert_eq!(request.last_body_len, 0);
    assert_eq!(preview_url(&response), Some("https://preview.test/"));
    assert_eq!(preview_url(&Json::parse_str(r#"{"links":[]}"#).unwrap()), None);
    assert!(preview_page(&response, "https://PREVIEW.test/path?field=1"));
    assert!(preview_page(&response, "http://localhost:3000/subpage"));
    assert!(!preview_page(&response, "https://preview.test.other/path"));
    assert!(!preview_page(&response, "https://secret@preview.test/path"));
}

#[test]
fn an_origin_is_the_scheme_the_host_and_the_port() {
    let served = "https://8080.preview.test/";
    assert!(same_origin(served, "https://8080.PREVIEW.test/orders?page=2#top"));
    assert!(same_origin(served, "https://8080.preview.test"));
    for other in [
        "http://8080.preview.test/",
        "https://8080.preview.test:8443/",
        "https://3000.preview.test/",
        "https://8080.preview.test.evil.test/",
        "https://8080.preview.test@evil.test/",
        "about:blank",
        "",
    ] {
        assert!(!same_origin(served, other), "{other}");
    }
    assert!(!same_origin("", ""));
}

#[test]
fn preview_feedback_sends_the_uploaded_png_id_and_marker_in_the_body() {
    let (client, stub) = client();
    stub.json(200, r#"{"session":{"id":"s/x","status":"running"}}"#);
    let args = Json::parse_str(r#"{"id":"s/x","url":"https://preview.test/page","text":"Align this field","uploadId":"file-id","width":800,"height":600,"x":240,"y":99}"#).unwrap();
    let response = client.call("sessionsPreviewFeedback", &args, 0).unwrap();
    let request = stub.state();
    assert_eq!(request.last_method.as_deref(), Some("POST"));
    assert_eq!(request.last_url.as_deref(), Some("https://example.com/api/v1/sessions/s%2Fx/preview/feedback"));
    let mut expected = args;
    expected.remove("id");
    assert_eq!(request.last_body_json(), Some(expected));
    assert_eq!(response.get("session").get("id").str(), Some("s/x"));
}

#[test]
fn browser_screenshot_returns_bytes_without_opening_a_stream() {
    let (client, stub) = client();
    let args = Json::parse_str(r#"{"id":"a/b"}"#).unwrap();
    stub.json(200, "screenshot bytes");
    stub.state().content_type = Some("image/png".into());
    assert_eq!(client.preview_file("sessionsBrowserScreenshot", args.clone()).unwrap(), b"screenshot bytes");
    {
        let request = stub.state();
        assert_eq!(request.last_method.as_deref(), Some("GET"));
        assert_eq!(request.last_url.as_deref(), Some("https://example.com/api/v1/sessions/a%2Fb/browser/screenshot"));
        assert_eq!(request.last_body_len, 0);
    }
    stub.json(409, r#"{"error":"Browser is not running"}"#);
    assert_eq!(client.preview_file("sessionsBrowserScreenshot", args).unwrap_err().status, 409);
}

#[test]
fn qa_video_preserves_wildcard_segments_and_authenticates_only_in_the_header() {
    let (client, stub) = client();
    let file = qa_video_file("https://EXAMPLE.com:443/api/v1/videos/o__r/pr-2/01%20%23.webm?ref=qa", client.address()).unwrap();
    assert_eq!(file, "o__r/pr-2/01 #.webm");
    let mut args = Json::object();
    args.set_str("file", Some(&file));
    stub.json(200, "recording bytes");
    stub.state().content_type = Some("video/webm".into());
    assert_eq!(client.preview_file("videosGet", args).unwrap(), b"recording bytes");
    let request = stub.state();
    assert_eq!(request.last_method.as_deref(), Some("GET"));
    assert_eq!(request.last_url.as_deref(), Some("https://example.com/api/v1/videos/o__r/pr-2/01%20%23.webm"));
    assert_eq!(request.last_body_len, 0);
    assert_eq!(request.last_authorization.as_deref(), Some(format!("Bearer {TOKEN}").as_str()));
}

#[test]
fn qa_video_only_resolves_paths_on_the_paired_server() {
    let (client, stub) = client();
    for url in [
        "https://other.test/api/v1/videos/o__r/pr-2/run.webm",
        "https://example.com@other.test/api/v1/videos/o__r/pr-2/run.webm",
        "https://example.com/api/v1/videos/%2E%2E/run.webm",
        "https://example.com/api/v1/videos/pr-2%2Frun.webm",
        "https://example.com/api/v1/videos/pr-2%5Crun.webm",
        "https://example.com/api/v1/videos/pr-2/run%zz.webm",
        "https://example.com/api/v1/videos/pr-2/readme.txt",
    ] {
        assert_eq!(qa_video_file(url, client.address()), None, "{url}");
    }
    let args = Json::parse_str(r#"{"file":"../run.webm"}"#).unwrap();
    assert_eq!(client.preview_file("videosGet", args).unwrap_err().status, 400);
    assert_eq!(stub.state().calls, 0);
}
