//! Choosing between a Reel and a Page Video, and falling back to a Page
//! Video when the Page has reached its daily Reel limit. Driven through the
//! pipeline core's public API against fakes.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use vidpipe_core::fakes::{
    FakeClock, FakeFetcher, FakePublisher, InMemorySecrets, InMemoryStore, PublisherStep,
    publish_through,
};
use vidpipe_core::{
    Command, Event, FetchReport, FetchStep, FetchedVideo, InstalledTool, JobId, JobStatus, Notice,
    PageId, PageToken, Pipeline, PostType, PublishPhase, PublishReport, PublishRequest,
    PublishStep, PublisherError, PublisherErrorKind, Stage, Tool, ToolsReport, UserToken,
    VideoUploader, run_publish,
};

const LINK: &str = "https://www.tiktok.com/@owner/video/111";
const JOB: JobId = JobId(1);

struct World {
    store: InMemoryStore,
    secrets: InMemorySecrets,
    publisher: FakePublisher,
    clock: FakeClock,
}

impl World {
    fn new() -> Self {
        let publisher = FakePublisher::default();
        publisher.set_pages(vec![FakePublisher::page("1", "Cats")]);
        Self {
            store: InMemoryStore::default(),
            secrets: InMemorySecrets::default(),
            publisher,
            clock: FakeClock::at(SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000)),
        }
    }

    /// Connected to Facebook with Cats as the Default Page, and one Job at
    /// Review for `video`.
    fn at_review(&self, video: FetchedVideo) -> Pipeline<InMemoryStore> {
        let mut pipeline = Pipeline::open(self.store.clone())
            .unwrap()
            .with_facebook(self.publisher.clone(), self.secrets.clone())
            .with_clock(self.clock.clone());
        pipeline.execute(Command::SaveFacebookApp {
            app_id: "1234567890".into(),
            app_secret: "app-secret".into(),
        });
        let redirect = "http://localhost:47863/facebook/callback";
        pipeline.execute(Command::ConnectFacebook {
            redirect_uri: redirect.into(),
        });
        pipeline.execute(Command::FinishFacebookLogin {
            redirect_url: format!("{redirect}?code=abc&state=state-1"),
        });
        pipeline.execute(Command::SetDefaultPage {
            page: PageId("1".into()),
        });
        for tool in Tool::ALL {
            pipeline.execute(Command::RecordTools(ToolsReport::Found {
                tool,
                installed: Some(InstalledTool {
                    version: "1".into(),
                    release: "1".into(),
                }),
                latest: Some("1".into()),
            }));
        }
        pipeline.execute(Command::RecordTools(ToolsReport::Finished));
        pipeline.execute(Command::AddLinks { text: LINK.into() });
        let events = pipeline.execute(Command::RecordFetch(FetchReport {
            job: JOB,
            step: FetchStep::Fetched(video),
        }));
        assert!(events.contains(&Event::ReadyForReview(JOB)), "{events:?}");
        pipeline
    }
}

/// A fetched video: 1080x1920, 42 seconds, an MP4 at `file`.
fn video(file: &Path) -> FetchedVideo {
    let mut video = FakeFetcher::video("111", "Sleepy cat #cats");
    video.file = file.to_owned();
    video
}

fn video_file(name: &str, extension: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!("vidpipe-post-type-{name}.{extension}"));
    std::fs::write(&path, vec![7u8; 1000]).unwrap();
    path
}

fn publishes(events: &[Event]) -> Vec<PublishRequest> {
    events
        .iter()
        .filter_map(|e| match e {
            Event::PublishRequested(request) => Some(request.clone()),
            _ => None,
        })
        .collect()
}

/// The post type and reason Review shows for the Job.
fn plan(pipeline: &Pipeline<InMemoryStore>) -> (PostType, String) {
    let plan = pipeline.read_model().queue[0].post_plan().unwrap();
    (plan.post_type, plan.reason)
}

#[test]
fn a_vertical_mp4_within_the_reel_limits_is_a_reel() {
    let world = World::new();
    let pipeline = world.at_review(video(&video_file("reel", "mp4")));

    let (post_type, reason) = plan(&pipeline);

    assert_eq!(post_type, PostType::Reel);
    assert_eq!(reason, "A vertical 9:16 MP4, 42 seconds long.");
}

#[test]
fn a_video_that_breaks_a_reel_limit_is_a_page_video_with_the_reason() {
    type Case = (&'static str, fn(&mut FetchedVideo), &'static str);
    let cases: [Case; 6] = [
        (
            "landscape",
            |v| (v.width, v.height) = (1920, 1080),
            "Reels must be vertical (9:16), and this video is 1920×1080.",
        ),
        (
            "square",
            |v| (v.width, v.height) = (1080, 1080),
            "Reels must be vertical (9:16), and this video is 1080×1080.",
        ),
        (
            "small",
            |v| (v.width, v.height) = (360, 640),
            "Reels must be at least 540×960, and this video is 360×640.",
        ),
        (
            "long",
            |v| v.duration = Duration::from_secs(125),
            "Reels must be 3 to 90 seconds long, and this video is 2 min 5 s.",
        ),
        (
            "short",
            |v| v.duration = Duration::from_secs(2),
            "Reels must be 3 to 90 seconds long, and this video is 2 seconds.",
        ),
        (
            "webm",
            |v| {
                v.file.set_extension("webm");
            },
            "Reels must be MP4 files, and this is a WEBM file.",
        ),
    ];
    for (name, change, expected) in cases {
        let world = World::new();
        let mut fetched = video(&video_file(name, "mp4"));
        change(&mut fetched);

        let pipeline = world.at_review(fetched);

        assert_eq!(
            plan(&pipeline),
            (PostType::PageVideo, expected.to_owned()),
            "{name}"
        );
    }
}

#[test]
fn exactly_90_seconds_at_the_minimum_resolution_is_still_a_reel() {
    let world = World::new();
    let mut fetched = video(&video_file("edge", "mp4"));
    fetched.duration = Duration::from_secs(90);
    (fetched.width, fetched.height) = (540, 960);

    let pipeline = world.at_review(fetched);

    assert_eq!(plan(&pipeline).0, PostType::Reel);
}

#[test]
fn a_page_video_is_requested_with_the_developer_app_and_user_token_for_the_resumable_upload() {
    let world = World::new();
    let file = video_file("request", "mp4");
    let mut fetched = video(&file);
    fetched.duration = Duration::from_secs(300);
    let mut pipeline = world.at_review(fetched);

    let events = pipeline.execute(Command::Publish(JOB));

    assert_eq!(
        publishes(&events),
        vec![PublishRequest {
            job: JOB,
            page: PageId("1".into()),
            token: PageToken("page-token-1".into()),
            post_type: PostType::PageVideo,
            file,
            description: "Sleepy cat #cats".into(),
            uploader: Some(VideoUploader {
                app_id: "1234567890".into(),
                user_token: UserToken("long-lived-abc".into()),
            }),
            publish_at: None,
            phase: PublishPhase::Upload,
        }]
    );
}

#[test]
fn run_publish_uploads_a_page_video_resumably_then_posts_it_to_the_pages_videos() {
    let world = World::new();
    let file = video_file("run", "mp4");
    let mut fetched = video(&file);
    (fetched.width, fetched.height) = (1920, 1080);
    let mut pipeline = world.at_review(fetched);
    let request = publishes(&pipeline.execute(Command::Publish(JOB)))
        .pop()
        .unwrap();

    let events = publish_through(&mut pipeline, &mut world.publisher.clone(), request);

    assert_eq!(
        world.publisher.publish_calls(),
        vec![
            "start upload vidpipe-post-type-run.mp4 1000".to_owned(),
            "upload file upload:1 from 0".to_owned(),
            "post video 1 handle-1 Sleepy cat #cats".to_owned(),
        ]
    );
    let post = pipeline.read_model().queue[0].post.clone().unwrap();
    assert_eq!(post.post_type, PostType::PageVideo);
    assert_eq!(post.video_id, "video-1");
    assert_eq!(post.link, "https://www.facebook.com/1/videos/video-1");
    assert!(events.contains(&Event::Published(JOB)));
    assert_eq!(
        pipeline.read_model().history[0].post.post_type,
        PostType::PageVideo,
        "History records the post type"
    );
}

#[test]
fn when_the_page_reaches_its_daily_reel_limit_the_job_falls_back_to_a_page_video_with_a_notice() {
    let world = World::new();
    let mut pipeline = world.at_review(video(&video_file("limit", "mp4")));
    let request = publishes(&pipeline.execute(Command::Publish(JOB)))
        .pop()
        .unwrap();
    assert_eq!(request.post_type, PostType::Reel);
    world.publisher.fail_next(
        PublisherStep::FinishReel,
        PublisherError::new(
            PublisherErrorKind::ReelLimitReached,
            "POST /1/video_reels (finish): Graph API error 4",
        ),
    );
    let mut events = Vec::new();
    let mut next = Some(request);
    while let Some(request) = next.take() {
        let mut reports = Vec::new();
        run_publish(&mut world.publisher.clone(), &request, &mut |r| {
            reports.push(r)
        });
        events = Vec::new();
        for report in reports {
            events.extend(pipeline.execute(Command::RecordPublish(report)));
        }
        // Upload, then the Reel's post, which Facebook refuses.
        next = publishes(&events)
            .pop()
            .filter(|r| r.post_type == PostType::Reel);
    }

    let notice = Notice::ReelLimitReached {
        page_name: "Cats".into(),
    };
    assert!(
        events.contains(&Event::Notice(notice.clone())),
        "{events:?}"
    );
    assert_eq!(
        notice.message(),
        "Cats has reached Facebook's limit of 30 Reels a day, so this video is being \
         posted as a Page Video instead."
    );
    let fallback = publishes(&events);
    assert_eq!(fallback.len(), 1, "{events:?}");
    assert_eq!(fallback[0].post_type, PostType::PageVideo);
    assert!(fallback[0].uploader.is_some());
    let job = &pipeline.read_model().queue[0];
    assert_eq!(
        (job.stage, job.status, job.failure.clone()),
        (Stage::Publish, JobStatus::Running, None)
    );
    assert_eq!(
        plan(&pipeline),
        (
            PostType::PageVideo,
            "Facebook refused it as a Reel: the Page has reached its limit of 30 Reels a day."
                .to_owned()
        )
    );

    let events = publish_through(
        &mut pipeline,
        &mut world.publisher.clone(),
        fallback[0].clone(),
    );
    assert!(events.contains(&Event::Published(JOB)), "{events:?}");
    assert_eq!(
        pipeline.read_model().history[0].post.post_type,
        PostType::PageVideo
    );
}

#[test]
fn other_reel_failures_do_not_fall_back() {
    let world = World::new();
    let mut pipeline = world.at_review(video(&video_file("other", "mp4")));
    pipeline.execute(Command::Publish(JOB));

    let events = pipeline.execute(Command::RecordPublish(PublishReport {
        job: JOB,
        step: PublishStep::Failed(PublisherError::new(
            PublisherErrorKind::PermissionMissing,
            "(#200) no permission",
        )),
    }));

    assert!(publishes(&events).is_empty());
    assert_eq!(pipeline.read_model().queue[0].status, JobStatus::Failed);
    assert_eq!(plan(&pipeline).0, PostType::Reel);
}

/// Adds a link for TikTok video `id` and finishes its Fetch, so it reaches Review.
fn add_fetched(pipeline: &mut Pipeline<InMemoryStore>, job: JobId, id: &str) {
    pipeline.execute(Command::AddLinks {
        text: format!("https://www.tiktok.com/@owner/video/{id}"),
    });
    let mut video = FakeFetcher::video(id, "Another cat #cats");
    video.file = video_file(&format!("limit-{id}"), "mp4");
    let events = pipeline.execute(Command::RecordFetch(FetchReport {
        job,
        step: FetchStep::Fetched(video),
    }));
    assert!(events.contains(&Event::ReadyForReview(job)), "{events:?}");
}

fn plan_of(pipeline: &Pipeline<InMemoryStore>, job: JobId) -> (PostType, String) {
    let job = pipeline
        .read_model()
        .queue
        .iter()
        .find(|j| j.id == job)
        .unwrap();
    let plan = job.post_plan().unwrap();
    (plan.post_type, plan.reason)
}

#[test]
fn once_a_page_reaches_its_daily_reel_limit_later_jobs_to_it_are_page_videos_for_a_day() {
    let world = World::new();
    let mut pipeline = world.at_review(video(&video_file("limit-day", "mp4")));
    let request = publishes(&pipeline.execute(Command::Publish(JOB)))
        .pop()
        .unwrap();
    world.publisher.fail_next(
        PublisherStep::FinishReel,
        PublisherError::new(PublisherErrorKind::ReelLimitReached, "Graph API error 4"),
    );
    let events = publish_through(&mut pipeline, &mut world.publisher.clone(), request);
    assert!(events.contains(&Event::Published(JOB)), "{events:?}");

    add_fetched(&mut pipeline, JobId(2), "222");

    let limited = (
        PostType::PageVideo,
        "Facebook refused it as a Reel: the Page has reached its limit of 30 Reels a day."
            .to_owned(),
    );
    assert_eq!(plan_of(&pipeline, JobId(2)), limited);
    let request = publishes(&pipeline.execute(Command::Publish(JobId(2))))
        .pop()
        .unwrap();
    assert_eq!(request.post_type, PostType::PageVideo);
    publish_through(&mut pipeline, &mut world.publisher.clone(), request);

    world.clock.advance(Duration::from_secs(24 * 60 * 60 + 1));
    add_fetched(&mut pipeline, JobId(3), "333");

    assert_eq!(plan_of(&pipeline, JobId(3)).0, PostType::Reel);
}
