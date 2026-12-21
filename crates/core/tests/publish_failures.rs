//! Plain-language publish failures, Jobs that wait and retry, and publishes
//! interrupted by a quit that resume without a second post. Driven through
//! the pipeline core's public API against fakes.

use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use vidpipe_core::fakes::{
    FakeClock, FakeFetcher, FakePublisher, InMemorySecrets, InMemoryStore, publish_through,
};
use vidpipe_core::{
    BannerAction, Clock, Command, DisplayStatus, Event, FetchReport, FetchStep, InstalledTool,
    JobId, JobStatus, PUBLISH_RETRY_DELAY, PageId, Pipeline, PublishErrorKind, PublishPhase,
    PublishReport, PublishRequest, PublishStep, PublisherError, PublisherErrorKind, Stage, Tool,
    ToolsReport, Uploaded, run_publish,
};

const LINK: &str = "https://www.tiktok.com/@owner/video/111";
const JOB: JobId = JobId(1);
const REDIRECT: &str = "http://localhost:47863/facebook/callback";
/// Under 90 seconds: a Reel. Longer: a Page Video.
const REEL: u64 = 30;
const PAGE_VIDEO: u64 = 20 * 60;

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

    /// Opens a Pipeline on clones of the shared fakes, like relaunching.
    fn open(&self) -> Pipeline<InMemoryStore> {
        Pipeline::open(self.store.clone())
            .unwrap()
            .with_facebook(self.publisher.clone(), self.secrets.clone())
            .with_clock(self.clock.clone())
    }

    /// Connected with Cats as the Default Page, and one Job, `seconds` long,
    /// at Review.
    fn at_review(&self, name: &str, seconds: u64) -> Pipeline<InMemoryStore> {
        let mut pipeline = self.open();
        pipeline.execute(Command::SaveFacebookApp {
            app_id: "1234567890".into(),
            app_secret: "app-secret".into(),
        });
        connect(&mut pipeline, 1);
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
        let mut video = FakeFetcher::video("111", "Sleepy cat #cats");
        video.file = video_file(name);
        video.duration = Duration::from_secs(seconds);
        pipeline.execute(Command::RecordFetch(FetchReport {
            job: JOB,
            step: FetchStep::Fetched(video),
        }));
        pipeline
    }
}

/// Logs in to Facebook; `login` counts the logins so far, this one included.
fn connect(pipeline: &mut Pipeline<InMemoryStore>, login: u32) -> Vec<Event> {
    pipeline.execute(Command::ConnectFacebook {
        redirect_uri: REDIRECT.into(),
    });
    pipeline.execute(Command::FinishFacebookLogin {
        redirect_url: format!("{REDIRECT}?code=abc&state=state-{login}"),
    })
}

fn video_file(name: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!("vidpipe-publish-failures-{name}.mp4"));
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

fn fail(pipeline: &mut Pipeline<InMemoryStore>, kind: PublisherErrorKind) -> Vec<Event> {
    pipeline.execute(Command::RecordPublish(PublishReport {
        job: JOB,
        step: PublishStep::Failed(PublisherError::new(kind, "Graph API error (raw)")),
    }))
}

/// Runs `request` with the fake publisher and feeds its reports back.
fn run(
    world: &World,
    pipeline: &mut Pipeline<InMemoryStore>,
    request: &PublishRequest,
) -> Vec<Event> {
    let mut reports = Vec::new();
    run_publish(&mut world.publisher.clone(), request, &mut |r| {
        reports.push(r)
    });
    reports
        .into_iter()
        .flat_map(|r| pipeline.execute(Command::RecordPublish(r)))
        .collect()
}

fn finishes(world: &World) -> usize {
    let calls = world.publisher.publish_calls();
    calls
        .iter()
        .filter(|c| c.starts_with("finish") || c.starts_with("post video"))
        .count()
}

#[test]
fn each_publish_failure_category_has_a_title_cause_and_action_and_keeps_the_raw_error() {
    let cases = [
        (
            PublisherErrorKind::InvalidToken,
            PublishErrorKind::AccessRevoked,
        ),
        (
            PublisherErrorKind::InvalidApp,
            PublishErrorKind::AccessRevoked,
        ),
        (
            PublisherErrorKind::PermissionMissing,
            PublishErrorKind::PermissionMissing,
        ),
        (
            PublisherErrorKind::VideoRejected,
            PublishErrorKind::VideoRejected,
        ),
        (
            PublisherErrorKind::RateLimited,
            PublishErrorKind::RateLimited,
        ),
        (PublisherErrorKind::Network, PublishErrorKind::Offline),
        (PublisherErrorKind::Other, PublishErrorKind::Unknown),
    ];
    let mut seen = Vec::new();
    for (error, category) in cases {
        let world = World::new();
        let mut pipeline = world.at_review("category", REEL);
        pipeline.execute(Command::Publish(JOB));

        fail(&mut pipeline, error);

        let failure = pipeline.read_model().queue[0].failure.clone().unwrap();
        assert!(
            !failure.title.is_empty() && !failure.cause.is_empty() && !failure.action.is_empty()
        );
        assert_eq!(
            failure.details, "Graph API error (raw)",
            "kept for Show details"
        );
        assert_eq!(failure.publish_kind(), Some(category), "{failure:?}");
        let banners = pipeline.read_model().banners();
        assert_eq!(banners[0].publish_kind, Some(category));
        seen.push((failure.title, failure.cause));
    }
    seen.sort();
    seen.dedup_by(|a, b| a.1 == b.1);
    assert_eq!(seen.len(), 6, "each category explains itself");
}

#[test]
fn revoked_access_asks_to_reconnect_and_publishes_by_itself_once_reconnected() {
    let world = World::new();
    let mut pipeline = world.at_review("revoked", REEL);
    pipeline.execute(Command::Publish(JOB));

    fail(&mut pipeline, PublisherErrorKind::InvalidToken);

    let job = &pipeline.read_model().queue[0];
    assert_eq!(job.status, JobStatus::Failed);
    let failure = job.failure.clone().unwrap();
    assert_eq!(failure.title, "Facebook access has ended");
    assert!(
        failure.action.starts_with("Reconnect Facebook"),
        "{failure:?}"
    );
    assert!(failure.publish_kind().unwrap().needs_reconnect());
    let banners = pipeline.read_model().banners();
    assert_eq!(banners[0].action, BannerAction::ReconnectFacebook);

    let events = connect(&mut pipeline, 2);

    let again = publishes(&events);
    assert_eq!(again.len(), 1, "{events:?}");
    assert_eq!(again[0].phase, PublishPhase::Upload);
}

#[test]
fn publishing_with_facebook_disconnected_is_not_connected_until_connected_again() {
    let world = World::new();
    let mut pipeline = world.at_review("disconnected", REEL);
    pipeline.execute(Command::Publish(JOB));
    fail(&mut pipeline, PublisherErrorKind::Other);
    pipeline.execute(Command::DisconnectFacebook);

    let events = pipeline.execute(Command::RetryJob(JOB));

    assert!(publishes(&events).is_empty());
    let failure = pipeline.read_model().queue[0].failure.clone().unwrap();
    assert_eq!(failure.publish_kind(), Some(PublishErrorKind::NotConnected));
    assert_eq!(failure.title, "Facebook isn't connected");
    assert_eq!(publishes(&connect(&mut pipeline, 2)).len(), 1);
}

#[test]
fn a_rate_limited_publish_waits_then_retries_by_itself() {
    let world = World::new();
    let mut pipeline = world.at_review("rate", REEL);
    pipeline.execute(Command::Publish(JOB));

    let events = fail(&mut pipeline, PublisherErrorKind::RateLimited);

    let at = world.clock.now() + PUBLISH_RETRY_DELAY;
    assert!(events.contains(&Event::RetryLater { at }), "{events:?}");
    let job = &pipeline.read_model().queue[0];
    assert_eq!(
        (job.stage, job.status),
        (Stage::Publish, JobStatus::Waiting)
    );
    assert!(
        publishes(&pipeline.execute(Command::RetryDue)).is_empty(),
        "too early"
    );

    world.clock.advance(PUBLISH_RETRY_DELAY);
    let events = pipeline.execute(Command::RetryDue);

    assert_eq!(publishes(&events).len(), 1, "{events:?}");
    assert_eq!(pipeline.read_model().queue[0].failure, None);
}

#[test]
fn an_offline_publish_waits_for_the_connection_then_carries_on() {
    let world = World::new();
    let mut pipeline = world.at_review("offline", REEL);
    pipeline.execute(Command::Publish(JOB));

    let events = fail(&mut pipeline, PublisherErrorKind::Network);

    assert!(events.contains(&Event::ConnectionLost), "{events:?}");
    assert_eq!(pipeline.read_model().queue[0].status, JobStatus::Waiting);
    assert_eq!(
        pipeline.read_model().queue[0].display_status(pipeline.now()),
        DisplayStatus::WaitingForConnection
    );
    assert!(publishes(&pipeline.execute(Command::RetryDue)).is_empty());

    let events = pipeline.execute(Command::ConnectionRestored);

    assert_eq!(publishes(&events).len(), 1, "{events:?}");
}

#[test]
fn a_reel_posted_just_before_quitting_is_found_on_relaunch_and_not_posted_again() {
    let world = World::new();
    let mut pipeline = world.at_review("posted", REEL);
    let upload = publishes(&pipeline.execute(Command::Publish(JOB)))
        .pop()
        .unwrap();
    let post = publishes(&run(&world, &mut pipeline, &upload))
        .pop()
        .unwrap();
    // Facebook posts the Reel, then vidpipe quits before hearing back.
    run_publish(&mut world.publisher.clone(), &post, &mut |_| {});
    drop(pipeline);

    let mut relaunched = world.open();
    let resume = publishes(&relaunched.execute(Command::CheckTools));

    assert_eq!(resume.len(), 1);
    assert!(matches!(&resume[0].phase, PublishPhase::Recover(s) if s.video_id == "reel-1"));
    let events = publish_through(
        &mut relaunched,
        &mut world.publisher.clone(),
        resume[0].clone(),
    );
    assert!(events.contains(&Event::Published(JOB)), "{events:?}");
    assert_eq!(
        finishes(&world),
        1,
        "exactly one publish: {:?}",
        world.publisher.publish_calls()
    );
    assert_eq!(relaunched.read_model().history.len(), 1);
    assert_eq!(
        relaunched.read_model().queue[0].post.as_ref().unwrap().link,
        "https://www.facebook.com/reel/reel-1"
    );
}

#[test]
fn a_reel_uploaded_but_not_posted_before_quitting_is_posted_once_on_relaunch() {
    let world = World::new();
    let mut pipeline = world.at_review("uploaded", REEL);
    let upload = publishes(&pipeline.execute(Command::Publish(JOB)))
        .pop()
        .unwrap();
    run(&world, &mut pipeline, &upload);
    drop(pipeline);

    let mut relaunched = world.open();
    let resume = publishes(&relaunched.execute(Command::CheckTools))
        .pop()
        .unwrap();
    publish_through(&mut relaunched, &mut world.publisher.clone(), resume);

    assert_eq!(
        world.publisher.publish_calls(),
        [
            "start 1",
            "upload reel-1 from 0",
            "find reel-1",
            "finish reel-1 Sleepy cat #cats",
        ],
        "resumed from the upload"
    );
    assert_eq!(
        relaunched.read_model().queue[0].status,
        JobStatus::Published
    );
    assert_eq!(relaunched.read_model().queue[0].uploaded, None);
}

#[test]
fn a_reel_whose_post_was_cut_off_by_the_connection_is_checked_before_posting_again() {
    let world = World::new();
    let mut pipeline = world.at_review("cut-off", REEL);
    let upload = publishes(&pipeline.execute(Command::Publish(JOB)))
        .pop()
        .unwrap();
    let post = publishes(&run(&world, &mut pipeline, &upload))
        .pop()
        .unwrap();
    // Facebook posts it, but the answer never arrives.
    run_publish(&mut world.publisher.clone(), &post, &mut |_| {});
    fail(&mut pipeline, PublisherErrorKind::Network);

    let resume = publishes(&pipeline.execute(Command::ConnectionRestored))
        .pop()
        .unwrap();
    publish_through(&mut pipeline, &mut world.publisher.clone(), resume);

    assert_eq!(finishes(&world), 1, "{:?}", world.publisher.publish_calls());
    assert_eq!(pipeline.read_model().queue[0].status, JobStatus::Published);
}

#[test]
fn a_page_video_interrupted_while_posting_is_left_to_the_owner_and_never_posted_twice() {
    let world = World::new();
    let mut pipeline = world.at_review("page-video", PAGE_VIDEO);
    let upload = publishes(&pipeline.execute(Command::Publish(JOB)))
        .pop()
        .unwrap();
    let post = publishes(&run(&world, &mut pipeline, &upload))
        .pop()
        .unwrap();
    assert!(matches!(
        post.phase,
        PublishPhase::Post(Uploaded::PageVideo { .. })
    ));
    run_publish(&mut world.publisher.clone(), &post, &mut |_| {});
    drop(pipeline);

    let mut relaunched = world.open();
    let events = relaunched.execute(Command::CheckTools);

    assert!(publishes(&events).is_empty(), "{events:?}");
    let job = &relaunched.read_model().queue[0];
    assert_eq!((job.stage, job.status), (Stage::Publish, JobStatus::Failed));
    assert_eq!(
        job.failure.as_ref().unwrap().title,
        "Publishing was interrupted"
    );
    assert_eq!(finishes(&world), 1);
    let retry = publishes(&relaunched.execute(Command::RetryJob(JOB)));
    assert_eq!(
        retry[0].phase,
        PublishPhase::Upload,
        "the Owner's Retry starts over"
    );
}

#[test]
fn a_page_video_whose_post_was_cut_off_by_the_connection_is_left_to_the_owner() {
    let world = World::new();
    let mut pipeline = world.at_review("page-video-offline", PAGE_VIDEO);
    let upload = publishes(&pipeline.execute(Command::Publish(JOB)))
        .pop()
        .unwrap();
    run(&world, &mut pipeline, &upload);

    let events = fail(&mut pipeline, PublisherErrorKind::Network);

    assert!(!events.contains(&Event::ConnectionLost));
    let job = &pipeline.read_model().queue[0];
    assert_eq!(job.status, JobStatus::Failed);
    assert_eq!(
        job.failure.as_ref().unwrap().title,
        "Couldn't confirm the post on Cats"
    );
    assert!(publishes(&pipeline.execute(Command::ConnectionRestored)).is_empty());
}

#[test]
fn a_publish_quit_during_the_upload_starts_over_without_a_post() {
    let world = World::new();
    let mut pipeline = world.at_review("restart", PAGE_VIDEO);
    let upload = publishes(&pipeline.execute(Command::Publish(JOB)))
        .pop()
        .unwrap();
    pipeline.execute(Command::RecordPublish(PublishReport {
        job: JOB,
        step: PublishStep::Progress(vidpipe_core::UploadProgress {
            sent: 400,
            total: 1000,
        }),
    }));
    drop(pipeline);
    let _ = upload;

    let mut relaunched = world.open();
    let restart = publishes(&relaunched.execute(Command::CheckTools))
        .pop()
        .unwrap();
    assert_eq!(restart.phase, PublishPhase::Upload);
    publish_through(&mut relaunched, &mut world.publisher.clone(), restart);

    assert_eq!(finishes(&world), 1);
    assert_eq!(
        relaunched.read_model().queue[0].status,
        JobStatus::Published
    );
}

#[test]
fn publish_failures_are_recorded_for_stats_but_waiting_offline_is_not() {
    use vidpipe_core::{FailureCategory, StatsEventKind};
    let world = World::new();
    let mut pipeline = world.at_review("stats", REEL);
    pipeline.execute(Command::Publish(JOB));
    fail(&mut pipeline, PublisherErrorKind::Network);
    pipeline.execute(Command::ConnectionRestored);
    fail(&mut pipeline, PublisherErrorKind::VideoRejected);

    let failed: Vec<_> = pipeline
        .read_model()
        .stats_events
        .iter()
        .filter_map(|e| match &e.kind {
            StatsEventKind::Failed { category, .. } => Some(*category),
            _ => None,
        })
        .collect();
    assert_eq!(failed, [FailureCategory::VideoRejected]);
}

#[test]
fn the_same_failure_category_on_two_pages_shares_one_banner() {
    let world = World::new();
    world.publisher.set_pages(vec![
        FakePublisher::page("1", "Cats"),
        FakePublisher::page("2", "Dogs"),
    ]);
    let mut pipeline = world.at_review("two-pages", REEL);
    pipeline.execute(Command::AddLinks {
        text: "https://www.tiktok.com/@owner/video/222".into(),
    });
    let mut video = FakeFetcher::video("222", "Sleepy dog #dogs");
    video.file = video_file("two-pages-2");
    video.duration = Duration::from_secs(REEL);
    pipeline.execute(Command::RecordFetch(FetchReport {
        job: JobId(2),
        step: FetchStep::Fetched(video),
    }));
    pipeline.execute(Command::ChoosePage {
        job: JobId(2),
        page: PageId("2".into()),
    });
    for job in [JOB, JobId(2)] {
        pipeline.execute(Command::Publish(job));
        pipeline.execute(Command::RecordPublish(PublishReport {
            job,
            step: PublishStep::Failed(PublisherError::new(PublisherErrorKind::Other, "raw")),
        }));
    }

    let queue = &pipeline.read_model().queue;
    assert_ne!(
        queue[0].failure.as_ref().unwrap().title,
        queue[1].failure.as_ref().unwrap().title,
        "each names its Page"
    );
    let banners = pipeline.read_model().banners();
    assert_eq!(banners.len(), 1, "{banners:?}");
    assert_eq!(banners[0].jobs, vec![JOB, JobId(2)]);
    assert_eq!(banners[0].publish_kind, Some(PublishErrorKind::Unknown));
}
