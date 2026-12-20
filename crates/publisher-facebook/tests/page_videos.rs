//! Contract tests for publishing a Page Video through the Graph API
//! Publisher, and for the daily Reel limit, against a local fake Graph API.
//! Requests and responses follow Meta's "Publish Videos to a Facebook Page"
//! guide (v27.0), which uses the Resumable Upload API: start a session on
//! `/{app-id}/uploads`, send the file to `/upload:{session}`, then publish
//! the returned file handle on `/{page-id}/videos`.

mod fake_graph;

use std::collections::HashMap;

use fake_graph::{FakeGraph, graph_error, ok};
use vidpipe_core::{
    JobId, PageId, PageToken, PostType, PublishPhase, PublishRequest, PublishStep,
    PublisherErrorKind, UploadProgress, UserToken, VideoUploader, run_publish,
};
use vidpipe_publisher_facebook::GraphPublisher;

const PAGE_TOKEN: &str = "EAApagetoken";
const USER_TOKEN: &str = "EAAusertoken";

/// Answers like Facebook does for a Page Video that publishes fine, and for
/// a Reel.
fn facebook(request: &fake_graph::Request) -> (u16, String) {
    let origin = request.base_url.trim_end_matches("/v27.0");
    match (request.method.as_str(), request.path.as_str()) {
        ("POST", "/v27.0/1234567890/uploads") => ok(r#"{"id":"upload:MTphc3NldA"}"#),
        ("POST", "/v27.0/upload:MTphc3NldA") => ok(r#"{"h":"2:c2FtcGxl"}"#),
        ("POST", "/v27.0/42/videos") => ok(r#"{"id":"777"}"#),
        ("GET", "/v27.0/777") => ok(r#"{"permalink_url":"/42/videos/777/","id":"777"}"#),
        ("POST", "/v27.0/42/video_reels") if !request.query.contains_key("upload_phase") => ok(
            &format!(r#"{{"video_id":"900","upload_url":"{origin}/video-upload/900"}}"#),
        ),
        ("POST", "/video-upload/900") => ok(r#"{"success":true}"#),
        ("POST", "/v27.0/42/video_reels") => ok(r#"{"success":true}"#),
        _ => (404, "{}".into()),
    }
}

fn request(file: &std::path::Path, post_type: PostType) -> PublishRequest {
    PublishRequest {
        job: JobId(1),
        page: PageId("42".into()),
        token: PageToken(PAGE_TOKEN.into()),
        post_type,
        file: file.to_owned(),
        description: "Sleepy cat 😴 #cats & dogs".into(),
        uploader: Some(VideoUploader {
            app_id: "1234567890".into(),
            user_token: UserToken(USER_TOKEN.into()),
        }),
        publish_at: None,
        phase: PublishPhase::Upload,
    }
}

fn video(dir: &tempfile::TempDir, size: usize) -> std::path::PathBuf {
    let path = dir.path().join("111.mp4");
    let bytes: Vec<u8> = (0..size).map(|i| (i % 251) as u8).collect();
    std::fs::write(&path, bytes).unwrap();
    path
}

fn publish(graph: &FakeGraph, request: &PublishRequest) -> Vec<PublishStep> {
    let mut publisher = GraphPublisher::with_graph_url(&graph.base_url);
    let mut steps = Vec::new();
    run_publish(&mut publisher, request, &mut |r| steps.push(r.step));
    // The core asks for the post once the upload is saved.
    if let Some(PublishStep::Uploaded(uploaded)) = steps.last().cloned() {
        let post = PublishRequest {
            phase: PublishPhase::Post(uploaded),
            ..request.clone()
        };
        run_publish(&mut publisher, &post, &mut |r| steps.push(r.step));
    }
    steps
}

fn form(body: &[u8]) -> HashMap<String, String> {
    url::form_urlencoded::parse(body).into_owned().collect()
}

#[test]
fn a_page_video_is_uploaded_resumably_then_published_on_the_pages_videos() {
    let graph = FakeGraph::start(facebook);
    let dir = tempfile::tempdir().unwrap();
    let file = video(&dir, 300_000);

    let steps = publish(&graph, &request(&file, PostType::PageVideo));

    let requests = graph.requests();
    let calls: Vec<_> = requests
        .iter()
        .map(|r| format!("{} {}", r.method, r.path))
        .collect();
    assert_eq!(
        calls,
        [
            "POST /v27.0/1234567890/uploads",
            "POST /v27.0/upload:MTphc3NldA",
            "POST /v27.0/42/videos",
            "GET /v27.0/777",
        ]
    );

    let start = &requests[0].query;
    assert_eq!(start["file_name"], "111.mp4");
    assert_eq!(start["file_length"], "300000");
    assert_eq!(start["file_type"], "video/mp4");
    assert_eq!(start["access_token"], USER_TOKEN);

    let upload = &requests[1];
    assert_eq!(
        upload.headers["authorization"],
        format!("OAuth {USER_TOKEN}")
    );
    assert_eq!(upload.headers["file_offset"], "0");
    assert_eq!(upload.body, std::fs::read(&file).unwrap());

    let posted = form(&requests[2].body);
    let expected: HashMap<String, String> = [
        ("access_token", PAGE_TOKEN),
        ("description", "Sleepy cat 😴 #cats & dogs"),
        ("fbuploader_video_file_chunk", "2:c2FtcGxl"),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_owned(), v.to_owned()))
    .collect();
    assert_eq!(posted, expected);

    assert_eq!(
        steps
            .iter()
            .filter_map(|s| match s {
                PublishStep::Progress(p) => Some(*p),
                _ => None,
            })
            .next_back(),
        Some(UploadProgress {
            sent: 300_000,
            total: 300_000
        })
    );
    match steps.last().unwrap() {
        PublishStep::Published(post) => {
            assert_eq!(post.post_type, PostType::PageVideo);
            assert_eq!(post.video_id, "777");
            assert_eq!(post.link, "https://www.facebook.com/42/videos/777/");
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn an_interrupted_page_video_upload_resumes_from_its_file_offset() {
    use vidpipe_core::Publisher as _;
    let graph = FakeGraph::start(facebook);
    let dir = tempfile::tempdir().unwrap();
    let file = video(&dir, 1000);
    let uploader = request(&file, PostType::PageVideo).uploader.unwrap();

    let handle = GraphPublisher::with_graph_url(&graph.base_url)
        .upload_video_file(&uploader, "upload:MTphc3NldA", &file, 600, &mut |_| {})
        .unwrap();

    assert_eq!(handle, "2:c2FtcGxl");
    let upload = graph.only_request();
    assert_eq!(upload.headers["file_offset"], "600");
    assert_eq!(upload.body, std::fs::read(&file).unwrap()[600..]);
}

#[test]
fn a_failed_page_video_step_keeps_the_error_without_either_token() {
    let graph = FakeGraph::start(|request| match request.path.as_str() {
        "/v27.0/42/videos" => graph_error(400, 100, "OAuthException", "Invalid parameter"),
        _ => facebook(request),
    });
    let dir = tempfile::tempdir().unwrap();

    let steps = publish(&graph, &request(&video(&dir, 10), PostType::PageVideo));

    match steps.last().unwrap() {
        PublishStep::Failed(error) => {
            assert_eq!(error.kind, PublisherErrorKind::Other);
            assert!(error.details.contains("/42/videos"), "{}", error.details);
            assert!(!error.details.contains(PAGE_TOKEN));
            assert!(!error.details.contains(USER_TOKEN));
        }
        other => panic!("{other:?}"),
    }
}

/// Facebook refusing to publish a Reel, on the `finish` phase where the
/// daily limit is enforced.
fn refusing_reels(code: u32, message: &'static str) -> FakeGraph {
    FakeGraph::start(
        move |request| match request.query.get("upload_phase").map(String::as_str) {
            Some("finish") => graph_error(400, code, "OAuthException", message),
            _ => facebook(request),
        },
    )
}

#[test]
fn a_throttling_error_when_publishing_a_reel_is_the_daily_reel_limit() {
    let cases = [
        (4, "(#4) Application request limit reached"),
        (
            9,
            "You've reached the maximum number of posts allowed in 24 hours.",
        ),
        (
            100,
            "The Page has reached the limit of Reels it can post in 24 hours",
        ),
    ];
    for (code, message) in cases {
        let graph = refusing_reels(code, message);
        let dir = tempfile::tempdir().unwrap();

        let steps = publish(&graph, &request(&video(&dir, 10), PostType::Reel));

        match steps.last().unwrap() {
            PublishStep::Failed(error) => {
                assert_eq!(error.kind, PublisherErrorKind::ReelLimitReached, "{code}");
                assert!(error.details.contains(message), "{}", error.details);
            }
            other => panic!("{other:?}"),
        }
    }
}

#[test]
fn other_reel_errors_and_throttling_elsewhere_are_not_the_daily_limit() {
    let dir = tempfile::tempdir().unwrap();
    let graph = refusing_reels(100, "Invalid parameter");
    match publish(&graph, &request(&video(&dir, 10), PostType::Reel)).last() {
        Some(PublishStep::Failed(error)) => assert_eq!(error.kind, PublisherErrorKind::Other),
        other => panic!("{other:?}"),
    }

    let graph = FakeGraph::start(|request| match request.query.get("upload_phase") {
        None if request.path.ends_with("video_reels") => graph_error(
            400,
            4,
            "OAuthException",
            "(#4) Application request limit reached",
        ),
        _ => facebook(request),
    });
    match publish(&graph, &request(&video(&dir, 10), PostType::Reel)).last() {
        Some(PublishStep::Failed(error)) => {
            assert_eq!(error.kind, PublisherErrorKind::RateLimited)
        }
        other => panic!("{other:?}"),
    }
}

/// Meta's Page videos reference: `published=false` with a
/// `scheduled_publish_time` (Unix seconds) between 10 minutes and 6 months
/// ahead holds the video until then.
#[test]
fn a_scheduled_page_video_is_posted_unpublished_with_its_publish_time() {
    let graph = FakeGraph::start(facebook);
    let dir = tempfile::tempdir().unwrap();
    let file = video(&dir, 1_000);
    let at = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_800_172_800);
    let request = PublishRequest {
        publish_at: Some(at),
        ..request(&file, PostType::PageVideo)
    };

    let steps = publish(&graph, &request);

    let requests = graph.requests();
    let posted = form(&requests[2].body);
    assert_eq!(requests[2].path, "/v27.0/42/videos");
    assert_eq!(posted["published"], "false");
    assert_eq!(posted["scheduled_publish_time"], "1800172800");
    assert_eq!(posted["description"], "Sleepy cat 😴 #cats & dogs");
    match steps.last().unwrap() {
        PublishStep::Published(post) => {
            assert!(post.scheduled);
            assert_eq!(post.published_at, at);
        }
        other => panic!("{other:?}"),
    }
}
