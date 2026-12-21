//! Contract tests for publishing a Reel through the Graph API Publisher,
//! against a local fake Graph API. Requests and responses follow Meta's
//! "Publish Reels to Facebook Pages" guide (v27.0): start on
//! `/{page-id}/video_reels`, upload to the returned `upload_url`
//! (rupload.facebook.com), then finish on `/{page-id}/video_reels`.

mod fake_graph;

use std::collections::HashMap;

use fake_graph::{FakeGraph, graph_error, ok};
use vidpipe_core::{
    JobId, PageId, PageToken, PostType, PublishPhase, PublishRequest, PublishStep,
    PublisherErrorKind, UploadProgress, UploadSession, run_publish,
};
use vidpipe_publisher_facebook::GraphPublisher;

const TOKEN: &str = "EAApagetoken";

/// Answers like Facebook does for a Reel that publishes fine.
fn facebook(request: &fake_graph::Request) -> (u16, String) {
    let origin = request.base_url.trim_end_matches("/v27.0");
    match (request.method.as_str(), request.path.as_str()) {
        ("POST", "/v27.0/42/video_reels") if !request.query.contains_key("upload_phase") => ok(
            &format!(r#"{{"video_id":"900","upload_url":"{origin}/video-upload/900"}}"#),
        ),
        ("POST", "/video-upload/900") => ok(r#"{"success":true}"#),
        ("POST", "/v27.0/42/video_reels") => ok(r#"{"success":true}"#),
        ("GET", "/v27.0/900") => ok(r#"{"permalink_url":"/reel/900","id":"900"}"#),
        _ => (404, "{}".into()),
    }
}

fn request(file: &std::path::Path) -> PublishRequest {
    PublishRequest {
        job: JobId(1),
        page: PageId("42".into()),
        token: PageToken(TOKEN.into()),
        post_type: PostType::Reel,
        file: file.to_owned(),
        description: "Sleepy cat 😴 #cats & dogs".into(),
        uploader: None,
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

#[test]
fn a_reel_is_started_uploaded_and_finished_with_the_description() {
    let graph = FakeGraph::start(facebook);
    let dir = tempfile::tempdir().unwrap();
    let file = video(&dir, 300_000);

    let steps = publish(&graph, &request(&file));

    let requests = graph.requests();
    let calls: Vec<_> = requests
        .iter()
        .map(|r| format!("{} {}", r.method, r.path))
        .collect();
    assert_eq!(
        calls,
        [
            "POST /v27.0/42/video_reels",
            "POST /video-upload/900",
            "POST /v27.0/42/video_reels",
            "GET /v27.0/900",
        ]
    );

    let start: serde_json::Value = serde_json::from_slice(&requests[0].body).unwrap();
    assert_eq!(start["upload_phase"], "start");
    assert_eq!(start["access_token"], TOKEN);

    let upload = &requests[1];
    assert_eq!(upload.headers["authorization"], format!("OAuth {TOKEN}"));
    assert_eq!(upload.headers["offset"], "0");
    assert_eq!(upload.headers["file_size"], "300000");
    assert_eq!(upload.headers["content-type"], "application/octet-stream");
    assert_eq!(upload.body, std::fs::read(&file).unwrap());

    let finish = &requests[2].query;
    let expected: HashMap<String, String> = [
        ("access_token", TOKEN),
        ("video_id", "900"),
        ("upload_phase", "finish"),
        ("video_state", "PUBLISHED"),
        ("description", "Sleepy cat 😴 #cats & dogs"),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_owned(), v.to_owned()))
    .collect();
    assert_eq!(finish, &expected);
    assert_eq!(requests[3].query["fields"], "permalink_url");

    assert_eq!(
        steps[0],
        PublishStep::Started(UploadSession {
            video_id: "900".into(),
            upload_url: format!("{}/video-upload/900", graph.origin()),
        })
    );
    let progress: Vec<_> = steps
        .iter()
        .filter_map(|s| match s {
            PublishStep::Progress(p) => Some(*p),
            _ => None,
        })
        .collect();
    assert!(progress.len() >= 2, "{progress:?}");
    assert_eq!(
        progress.last(),
        Some(&UploadProgress {
            sent: 300_000,
            total: 300_000
        })
    );
    match steps.last().unwrap() {
        PublishStep::Published(post) => {
            assert_eq!(post.video_id, "900");
            assert_eq!(post.link, "https://www.facebook.com/reel/900");
            assert_eq!(post.post_type, PostType::Reel);
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn when_facebook_gives_no_permalink_the_link_is_the_reel_address() {
    let graph = FakeGraph::start(|request| match request.method.as_str() {
        "GET" => graph_error(400, 100, "OAuthException", "Unsupported get request."),
        _ => facebook(request),
    });
    let dir = tempfile::tempdir().unwrap();

    let steps = publish(&graph, &request(&video(&dir, 10)));

    match steps.last().unwrap() {
        PublishStep::Published(post) => {
            assert_eq!(post.link, "https://www.facebook.com/reel/900")
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn an_upload_resumes_from_the_offset_it_is_given() {
    use vidpipe_core::Publisher as _;
    let graph = FakeGraph::start(facebook);
    let dir = tempfile::tempdir().unwrap();
    let file = video(&dir, 1000);
    let session = UploadSession {
        video_id: "900".into(),
        upload_url: format!("{}/video-upload/900", graph.origin()),
    };

    let mut sent = Vec::new();
    GraphPublisher::with_graph_url(&graph.base_url)
        .upload_video(&session, &PageToken(TOKEN.into()), &file, 600, &mut |p| {
            sent.push(p)
        })
        .unwrap();

    let upload = graph.only_request();
    assert_eq!(upload.headers["offset"], "600");
    assert_eq!(upload.headers["file_size"], "1000");
    assert_eq!(upload.body, std::fs::read(&file).unwrap()[600..]);
    assert_eq!(
        sent.last(),
        Some(&UploadProgress {
            sent: 1000,
            total: 1000
        })
    );
}

#[test]
fn a_failed_phase_stops_the_publish_with_the_error_and_no_token_in_the_details() {
    let graph = FakeGraph::start(|request| match request.query.get("upload_phase") {
        Some(_) => graph_error(
            400,
            190,
            "OAuthException",
            "Error validating access token: The session has been invalidated.",
        ),
        None => facebook(request),
    });
    let dir = tempfile::tempdir().unwrap();

    let steps = publish(&graph, &request(&video(&dir, 10)));

    match steps.last().unwrap() {
        PublishStep::Failed(error) => {
            assert_eq!(error.kind, PublisherErrorKind::InvalidToken);
            assert!(error.details.contains("video_reels"), "{}", error.details);
            assert!(!error.details.contains(TOKEN), "{}", error.details);
        }
        other => panic!("{other:?}"),
    }
    assert!(
        !graph.requests().iter().any(|r| r.method == "GET"),
        "no link is looked up for a Reel that wasn't published"
    );
}

#[test]
fn an_upload_error_from_rupload_is_kept_for_show_details() {
    let graph = FakeGraph::start(|request| {
        match request.path.as_str() {
        "/video-upload/900" => (
            400,
            r#"{"debug_info":{"retriable":false,"type":"OffsetInvalidError","message":"Request starting offset is invalid"}}"#.into(),
        ),
        _ => facebook(request),
    }
    });
    let dir = tempfile::tempdir().unwrap();

    let steps = publish(&graph, &request(&video(&dir, 10)));

    match steps.last().unwrap() {
        PublishStep::Failed(error) => {
            assert!(
                error.details.contains("OffsetInvalidError"),
                "{}",
                error.details
            );
            assert!(!error.details.contains(TOKEN));
        }
        other => panic!("{other:?}"),
    }
}

/// Meta's Reels guide: finishing with `video_state=SCHEDULED` and a
/// `scheduled_publish_time` (Unix seconds) more than 10 minutes and within
/// 29 days ahead holds the Reel until then.
#[test]
fn a_scheduled_reel_is_finished_in_the_scheduled_state_with_its_publish_time() {
    let graph = FakeGraph::start(facebook);
    let dir = tempfile::tempdir().unwrap();
    let file = video(&dir, 1_000);
    let at = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_800_172_800);
    let request = PublishRequest {
        publish_at: Some(at),
        ..request(&file)
    };

    let steps = publish(&graph, &request);

    let requests = graph.requests();
    let finish = &requests[2].query;
    assert_eq!(finish["upload_phase"], "finish");
    assert_eq!(finish["video_state"], "SCHEDULED");
    assert_eq!(finish["scheduled_publish_time"], "1800172800");
    assert_eq!(finish["description"], "Sleepy cat 😴 #cats & dogs");
    match steps.last().unwrap() {
        PublishStep::Published(post) => {
            assert!(post.scheduled);
            assert_eq!(post.published_at, at);
            assert_eq!(post.link, "https://www.facebook.com/reel/900");
        }
        other => panic!("{other:?}"),
    }
}
