//! Contract tests for publish failures and resuming, against a local fake
//! Graph API. Error codes follow Meta's "Handle Errors" and Video API error
//! references; they are not observed live and may need adjusting.

mod fake_graph;

use fake_graph::{FakeGraph, ok};
use vidpipe_core::{PageId, PageToken, PublishErrorKind, Publisher, PublisherErrorKind};
use vidpipe_publisher_facebook::GraphPublisher;

const TOKEN: &str = "EAApagetoken";

fn error_body(code: u32, subcode: Option<u32>, message: &str) -> String {
    let subcode = subcode
        .map(|s| format!(r#","error_subcode":{s}"#))
        .unwrap_or_default();
    format!(
        r#"{{"error":{{"message":"{message}","type":"OAuthException","code":{code}{subcode},"fbtrace_id":"A1"}}}}"#
    )
}

/// Starting a Reel against a Graph API that answers every call with `body`.
fn start_reel_failing_with(status: u16, body: String) -> vidpipe_core::PublisherError {
    let graph = FakeGraph::start(move |_| (status, body.clone()));
    let mut publisher = GraphPublisher::with_graph_url(&graph.base_url);
    publisher
        .start_reel(&PageId("42".into()), &PageToken(TOKEN.into()))
        .unwrap_err()
}

#[test]
fn graph_api_error_responses_map_to_publish_failure_categories() {
    use PublishErrorKind::*;
    let cases = [
        // Access revoked: expired, password changed, app removed.
        (
            400,
            190,
            Some(463),
            "Error validating access token: Session has expired",
            AccessRevoked,
        ),
        (
            400,
            190,
            Some(460),
            "The session has been invalidated because the user changed their password",
            AccessRevoked,
        ),
        (
            400,
            190,
            Some(458),
            "The user has not authorized application",
            AccessRevoked,
        ),
        (400, 102, None, "Session key invalid", AccessRevoked),
        // A permission turned off, or no role on the Page.
        (
            403,
            200,
            None,
            "(#200) The user hasn't authorized the app to perform this action",
            PermissionMissing,
        ),
        (
            403,
            10,
            None,
            "(#10) Application does not have permission for this action",
            PermissionMissing,
        ),
        // Throttling.
        (
            400,
            4,
            None,
            "(#4) Application request limit reached",
            RateLimited,
        ),
        (
            400,
            17,
            None,
            "(#17) User request limit reached",
            RateLimited,
        ),
        (
            400,
            32,
            None,
            "(#32) Page request limit reached",
            RateLimited,
        ),
        (
            400,
            80001,
            None,
            "There have been too many calls to this Page account",
            RateLimited,
        ),
        // The video itself.
        (
            400,
            352,
            None,
            "The video file you selected is in a format that we don't support.",
            VideoRejected,
        ),
        (
            400,
            6000,
            None,
            "There was a problem uploading your video file.",
            VideoRejected,
        ),
        (
            400,
            100,
            Some(1_363_040),
            "Video duration is too long for a Reel",
            VideoRejected,
        ),
        (
            400,
            368,
            None,
            "The action attempted has been deemed abusive or is otherwise disallowed",
            VideoRejected,
        ),
        // Anything else.
        (500, 1, None, "An unknown error has occurred.", Unknown),
        (400, 100, None, "Invalid parameter", Unknown),
    ];
    for (status, code, subcode, message, category) in cases {
        let error = start_reel_failing_with(status, error_body(code, subcode, message));
        assert_eq!(
            PublishErrorKind::from(error.kind),
            category,
            "code {code}/{subcode:?}: {error:?}"
        );
        assert!(error.details.contains(message), "{}", error.details);
        assert!(!error.details.contains(TOKEN));
    }
}

#[test]
fn an_unreachable_graph_api_is_offline() {
    let mut publisher = GraphPublisher::with_graph_url("http://127.0.0.1:9/v27.0");
    let error = publisher
        .start_reel(&PageId("42".into()), &PageToken(TOKEN.into()))
        .unwrap_err();
    assert_eq!(error.kind, PublisherErrorKind::Network);
    assert_eq!(
        PublishErrorKind::from(error.kind),
        PublishErrorKind::Offline
    );
}

/// Meta's Reels guide: `GET /{video-id}?fields=status` shows the
/// publishing phase, `not_started` until the finish went through.
#[test]
fn a_reel_whose_finish_went_through_is_found_with_its_link() {
    let graph = FakeGraph::start(|request| match request.path.as_str() {
        "/v27.0/900" => ok(r#"{"id":"900","permalink_url":"/reel/900","status":{
            "video_status":"ready",
            "uploading_phase":{"status":"complete","bytes_transferred":1000},
            "processing_phase":{"status":"complete"},
            "publishing_phase":{"status":"complete","publish_status":"published"}}}"#),
        _ => ok(r#"{"id":"901","status":{
            "video_status":"upload_complete",
            "uploading_phase":{"status":"complete","bytes_transferred":1000},
            "publishing_phase":{"status":"not_started"}}}"#),
    });
    let mut publisher = GraphPublisher::with_graph_url(&graph.base_url);
    let token = PageToken(TOKEN.into());

    let posted = publisher.find_reel_post(&token, "900").unwrap();
    let not_posted = publisher.find_reel_post(&token, "901").unwrap();

    assert_eq!(posted.as_deref(), Some("https://www.facebook.com/reel/900"));
    assert_eq!(not_posted, None);
    let request = &graph.requests()[0];
    assert_eq!(request.method, "GET");
    assert_eq!(request.query["fields"], "status,permalink_url");
}

#[test]
fn a_failed_status_check_is_an_error_not_a_missing_post() {
    let graph = FakeGraph::start(|_| (400, error_body(190, Some(463), "Session has expired")));
    let mut publisher = GraphPublisher::with_graph_url(&graph.base_url);

    let error = publisher
        .find_reel_post(&PageToken(TOKEN.into()), "900")
        .unwrap_err();

    assert_eq!(error.kind, PublisherErrorKind::InvalidToken);
}
