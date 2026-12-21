//! Scheduled publishing: at Review the Owner picks Publish now or a time
//! inside Facebook's window, the post is uploaded right away and held by
//! Facebook, and History shows it as Scheduled until its time passes.
//! Driven through the pipeline core's public API with a fake clock.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use jiff::tz::TimeZone;
use vidpipe_core::fakes::{
    FakeClock, FakeFetcher, FakePublisher, InMemorySecrets, InMemoryStore, publish_through,
};
use vidpipe_core::{
    Command, DisplayStatus, Event, FetchReport, FetchStep, HistoryFilter, HistoryStatus,
    InstalledTool, JobId, JobStatus, PageId, Pipeline, PostType, PublishReport, PublishRequest,
    PublishStep, ScheduleWindow, Stage, StatsPeriod, Tool, ToolsReport,
};

const LINK: &str = "https://www.tiktok.com/@owner/video/111";
const JOB: JobId = JobId(1);
const MINUTE: Duration = Duration::from_secs(60);
const DAY: Duration = Duration::from_secs(24 * 60 * 60);

fn start() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000)
}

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
            clock: FakeClock::at(start()),
        }
    }

    fn open(&self) -> Pipeline<InMemoryStore> {
        Pipeline::open(self.store.clone())
            .unwrap()
            .with_facebook(self.publisher.clone(), self.secrets.clone())
            .with_clock(self.clock.clone())
    }

    /// Connected with Cats as the Default Page, one Job at Review whose
    /// video is `file`, `seconds` long.
    fn at_review(&self, file: &Path, seconds: u64) -> Pipeline<InMemoryStore> {
        let mut pipeline = self.open();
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
        let mut video = FakeFetcher::video("111", "Sleepy cat #cats");
        video.file = file.to_owned();
        video.duration = Duration::from_secs(seconds);
        let events = pipeline.execute(Command::RecordFetch(FetchReport {
            job: JOB,
            step: FetchStep::Fetched(video),
        }));
        assert!(events.contains(&Event::ReadyForReview(JOB)), "{events:?}");
        pipeline
    }
}

fn video_file(name: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!("vidpipe-schedule-{name}.mp4"));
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

fn failures(events: &[Event]) -> Vec<String> {
    events
        .iter()
        .filter_map(|e| match e {
            Event::Failed(f) => Some(f.title.clone()),
            _ => None,
        })
        .collect()
}

fn schedule(pipeline: &mut Pipeline<InMemoryStore>, at: Option<SystemTime>) -> Vec<Event> {
    pipeline.execute(Command::SetPublishTime { job: JOB, at })
}

#[test]
fn the_window_follows_facebooks_limits_for_each_post_type() {
    // Reels: more than 10 minutes ahead and within 29 days. Page Videos:
    // between 10 minutes and 6 months. vidpipe adds 5 minutes for the upload.
    let reel = ScheduleWindow::for_post(PostType::Reel, start());
    assert_eq!(reel.earliest, start() + 15 * MINUTE);
    assert_eq!(reel.latest, start() + 29 * DAY);

    let page_video = ScheduleWindow::for_post(PostType::PageVideo, start());
    assert_eq!(page_video.earliest, start() + 15 * MINUTE);
    assert_eq!(page_video.latest, start() + 180 * DAY);

    assert!(reel.contains(start() + 15 * MINUTE));
    assert!(reel.contains(start() + 29 * DAY));
    assert!(!reel.contains(start() + 14 * MINUTE));
    assert!(!reel.contains(start() + 29 * DAY + MINUTE));
}

#[test]
fn the_pickers_window_is_the_jobs_post_type_at_the_clocks_time() {
    let world = World::new();
    let pipeline = world.at_review(&video_file("window-reel"), 30);
    assert_eq!(
        pipeline.schedule_window(JOB),
        Some(ScheduleWindow::for_post(PostType::Reel, start()))
    );

    let long = World::new();
    long.clock.set(start() + MINUTE);
    let pipeline = long.at_review(&video_file("window-video"), 20 * 60);
    assert_eq!(
        pipeline.schedule_window(JOB),
        Some(ScheduleWindow::for_post(
            PostType::PageVideo,
            start() + MINUTE
        ))
    );
}

#[test]
fn a_time_inside_the_window_is_kept_on_the_job_and_saved() {
    let world = World::new();
    let mut pipeline = world.at_review(&video_file("keep"), 30);
    let at = start() + DAY;

    let events = schedule(&mut pipeline, Some(at));

    assert_eq!(events, vec![Event::JobChanged(JOB)]);
    assert_eq!(pipeline.read_model().queue[0].publish_at, Some(at));
    assert_eq!(world.store.saved_queue()[0].publish_at, Some(at));

    schedule(&mut pipeline, None);
    assert_eq!(
        pipeline.read_model().queue[0].publish_at,
        None,
        "Publish now"
    );
}

#[test]
fn times_outside_the_window_are_refused_with_a_plain_message() {
    let world = World::new();
    let mut pipeline = world.at_review(&video_file("refuse"), 30);

    let too_soon = schedule(&mut pipeline, Some(start() + 5 * MINUTE));
    let too_late = schedule(&mut pipeline, Some(start() + 30 * DAY));

    assert_eq!(
        failures(&too_soon),
        ["That time is too soon for Facebook"],
        "{too_soon:?}"
    );
    assert_eq!(
        failures(&too_late),
        ["That time is too far ahead for Facebook"]
    );
    assert_eq!(pipeline.read_model().queue[0].publish_at, None);
}

#[test]
fn a_page_video_can_be_scheduled_further_ahead_than_a_reel() {
    let world = World::new();
    let mut pipeline = world.at_review(&video_file("far"), 20 * 60);
    let at = start() + 100 * DAY;

    let events = schedule(&mut pipeline, Some(at));

    assert_eq!(events, vec![Event::JobChanged(JOB)]);
    let request = publishes(&pipeline.execute(Command::Publish(JOB)))
        .pop()
        .unwrap();
    assert_eq!(request.post_type, PostType::PageVideo);
    assert_eq!(request.publish_at, Some(at));
}

#[test]
fn a_time_that_has_become_too_soon_is_checked_again_when_publishing() {
    let world = World::new();
    let mut pipeline = world.at_review(&video_file("stale"), 30);
    schedule(&mut pipeline, Some(start() + 20 * MINUTE));
    world.clock.advance(10 * MINUTE);

    let events = pipeline.execute(Command::Publish(JOB));

    assert!(publishes(&events).is_empty());
    assert_eq!(failures(&events), ["That time is too soon for Facebook"]);
    assert_eq!(pipeline.read_model().queue[0].stage, Stage::Review);
}

#[test]
fn a_scheduled_reel_is_uploaded_now_and_finished_as_scheduled() {
    let world = World::new();
    let mut pipeline = world.at_review(&video_file("reel"), 30);
    let at = start() + 2 * DAY;
    schedule(&mut pipeline, Some(at));
    let request = publishes(&pipeline.execute(Command::Publish(JOB)))
        .pop()
        .unwrap();
    assert_eq!(request.publish_at, Some(at));

    publish_through(&mut pipeline, &mut world.publisher.clone(), request);

    assert_eq!(
        world.publisher.publish_calls(),
        [
            "start 1",
            "upload reel-1 from 0",
            "finish reel-1 Sleepy cat #cats scheduled 1800172800",
        ]
    );
    let post = pipeline.read_model().queue[0].post.clone().unwrap();
    assert!(post.scheduled);
    assert_eq!(post.published_at, at);
}

#[test]
fn a_scheduled_page_video_is_posted_unpublished_with_its_time() {
    let world = World::new();
    let mut pipeline = world.at_review(&video_file("video"), 20 * 60);
    let at = start() + 2 * DAY;
    schedule(&mut pipeline, Some(at));
    let request = publishes(&pipeline.execute(Command::Publish(JOB)))
        .pop()
        .unwrap();

    publish_through(&mut pipeline, &mut world.publisher.clone(), request);

    let calls = world.publisher.publish_calls();
    assert_eq!(
        calls.last().unwrap(),
        "post video 1 handle-1 Sleepy cat #cats scheduled 1800172800"
    );
    let post = pipeline.read_model().queue[0].post.clone().unwrap();
    assert!(post.scheduled);
}

#[test]
fn history_shows_scheduled_until_the_time_passes_then_published() {
    let world = World::new();
    let mut pipeline = world.at_review(&video_file("history"), 30);
    let at = start() + DAY;
    schedule(&mut pipeline, Some(at));
    let request = publishes(&pipeline.execute(Command::Publish(JOB)))
        .pop()
        .unwrap();
    publish_through(&mut pipeline, &mut world.publisher.clone(), request);

    let model = pipeline.read_model();
    assert_eq!(model.queue[0].status, JobStatus::Published);
    let status = |now| {
        let rows = model.find_history_at(&HistoryFilter::default(), now);
        rows[0].status
    };
    assert_eq!(status(start()), HistoryStatus::Scheduled);
    assert_eq!(status(at - MINUTE), HistoryStatus::Scheduled);
    assert_eq!(status(at), HistoryStatus::Published);

    let filter = HistoryFilter {
        status: Some(HistoryStatus::Scheduled),
        ..HistoryFilter::default()
    };
    assert_eq!(model.find_history_at(&filter, start()).len(), 1);
    assert_eq!(model.find_history_at(&filter, at + MINUTE).len(), 0);

    let relaunched = world.open();
    let entry = &relaunched.read_model().history[0];
    assert!(entry.post.scheduled, "kept after a relaunch");
    assert_eq!(entry.post.published_at, at);
}

#[test]
fn a_reel_held_by_the_daily_limit_keeps_its_time_as_a_page_video() {
    let world = World::new();
    let mut pipeline = world.at_review(&video_file("fallback"), 30);
    let at = start() + DAY;
    schedule(&mut pipeline, Some(at));
    pipeline.execute(Command::Publish(JOB));

    let events = pipeline.execute(Command::RecordPublish(PublishReport {
        job: JOB,
        step: PublishStep::Failed(vidpipe_core::PublisherError::new(
            vidpipe_core::PublisherErrorKind::ReelLimitReached,
            "limit",
        )),
    }));

    let request = publishes(&events).pop().unwrap();
    assert_eq!(request.post_type, PostType::PageVideo);
    assert_eq!(request.publish_at, Some(at));
}

#[test]
fn a_scheduled_post_is_recorded_for_stats_as_scheduled() {
    let world = World::new();
    let mut pipeline = world.at_review(&video_file("stats"), 30);
    schedule(&mut pipeline, Some(start() + 2 * DAY));
    let request = publishes(&pipeline.execute(Command::Publish(JOB)))
        .pop()
        .unwrap();
    publish_through(&mut pipeline, &mut world.publisher.clone(), request);

    let kinds: Vec<_> = pipeline
        .read_model()
        .stats_events
        .iter()
        .map(|e| e.kind.clone())
        .collect();
    assert!(kinds.contains(&vidpipe_core::StatsEventKind::Scheduled { job: JOB }));
}

#[test]
fn a_scheduled_post_counts_as_scheduled_and_as_published_only_once_its_time_has_passed() {
    let world = World::new();
    let mut pipeline = world.at_review(&video_file("stats-later"), 30);
    let at = start() + 2 * DAY;
    schedule(&mut pipeline, Some(at));
    let request = publishes(&pipeline.execute(Command::Publish(JOB)))
        .pop()
        .unwrap();
    publish_through(&mut pipeline, &mut world.publisher.clone(), request);
    let stats = |now| {
        pipeline
            .read_model()
            .stats(StatsPeriod::Day, &TimeZone::UTC, now)
    };

    let before = stats(start());
    assert_eq!(before.buckets.iter().map(|b| b.scheduled).sum::<usize>(), 1);
    assert_eq!(
        before.buckets.iter().map(|b| b.published()).sum::<usize>(),
        0
    );

    let after = stats(at + MINUTE);
    assert_eq!(after.buckets.iter().map(|b| b.scheduled).sum::<usize>(), 1);
    let published: Vec<_> = after.buckets.iter().filter(|b| b.published() > 0).collect();
    assert_eq!(published.len(), 1);
    assert_eq!(published[0].reels, 1);
    assert_eq!(
        published[0].start,
        TimeZone::UTC
            .to_datetime(jiff::Timestamp::try_from(at).unwrap())
            .date(),
        "counted on the day it went out"
    );
}

#[test]
fn a_job_shows_scheduled_until_its_time_then_done_by_the_pipeline_clock() {
    let world = World::new();
    let mut pipeline = world.at_review(&video_file("job-status"), 30);
    let at = start() + DAY;
    schedule(&mut pipeline, Some(at));
    let request = publishes(&pipeline.execute(Command::Publish(JOB)))
        .pop()
        .unwrap();
    publish_through(&mut pipeline, &mut world.publisher.clone(), request);

    let status = |p: &Pipeline<InMemoryStore>| p.read_model().queue[0].display_status(p.now());
    let history = |p: &Pipeline<InMemoryStore>| {
        p.read_model()
            .find_history_at(&HistoryFilter::default(), p.now())[0]
            .status
    };
    assert_eq!(status(&pipeline), DisplayStatus::Scheduled);
    assert_eq!(history(&pipeline), HistoryStatus::Scheduled);

    world.clock.set(at);

    assert_eq!(status(&pipeline), DisplayStatus::Done);
    assert_eq!(history(&pipeline), HistoryStatus::Published);
}
