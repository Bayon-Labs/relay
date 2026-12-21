//! Review and publishing a Job as a Reel, driven through the pipeline core's
//! public API against fake Store, Secrets, Publisher and Fetcher ports.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use vidpipe_core::fakes::{
    FakeFetcher, FakePublisher, InMemorySecrets, InMemoryStore, PublisherStep, publish_through,
};
use vidpipe_core::{
    Command, Event, FetchReport, FetchStep, HistoryEntry, InstalledTool, JobId, JobStatus, PageId,
    PageToken, Pipeline, PostType, PublishPhase, PublishReport, PublishRequest, PublishStep,
    PublishedPost, PublisherError, PublisherErrorKind, Stage, Tool, ToolsReport, UploadProgress,
    Uploaded, run_publish,
};

const LINK: &str = "https://www.tiktok.com/@owner/video/111";
const JOB: JobId = JobId(1);

struct World {
    store: InMemoryStore,
    secrets: InMemorySecrets,
    publisher: FakePublisher,
}

impl World {
    fn new() -> Self {
        let publisher = FakePublisher::default();
        publisher.set_pages(vec![
            FakePublisher::page("1", "Cats"),
            FakePublisher::page("2", "Dogs"),
        ]);
        Self {
            store: InMemoryStore::default(),
            secrets: InMemorySecrets::default(),
            publisher,
        }
    }

    /// Opens a Pipeline on clones of the shared fakes, like relaunching the app.
    fn open(&self) -> Pipeline<InMemoryStore> {
        Pipeline::open(self.store.clone())
            .unwrap()
            .with_facebook(self.publisher.clone(), self.secrets.clone())
    }

    /// Connected to Facebook with Cats as the Default Page, and one Job at
    /// Review whose video was fetched to `file`.
    fn at_review(&self, file: &Path) -> Pipeline<InMemoryStore> {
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
        pipeline.execute(Command::SetDefaultPage { page: page("1") });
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
        let events = pipeline.execute(Command::RecordFetch(FetchReport {
            job: JOB,
            step: FetchStep::Fetched(video),
        }));
        assert!(events.contains(&Event::ReadyForReview(JOB)), "{events:?}");
        assert!(publishes(&events).is_empty());
        pipeline
    }
}

fn page(id: &str) -> PageId {
    PageId(id.into())
}

/// A small video file in the temp directory, unique to the test.
fn video_file(name: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!("vidpipe-publish-{name}.mp4"));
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

fn post(link: &str) -> PublishedPost {
    PublishedPost {
        post_type: PostType::Reel,
        video_id: "reel-1".into(),
        link: link.into(),
        published_at: SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000),
        scheduled: false,
    }
}

fn record(pipeline: &mut Pipeline<InMemoryStore>, step: PublishStep) -> Vec<Event> {
    pipeline.execute(Command::RecordPublish(PublishReport { job: JOB, step }))
}

#[test]
fn the_page_selector_starts_at_the_default_page_and_can_be_changed_for_each_job() {
    let world = World::new();
    let mut pipeline = world.at_review(&video_file("page"));

    let model = pipeline.read_model();
    assert_eq!(model.target_page(&model.queue[0]).unwrap().name, "Cats");

    let events = pipeline.execute(Command::ChoosePage {
        job: JOB,
        page: page("2"),
    });

    assert_eq!(events, vec![Event::JobChanged(JOB)]);
    let model = pipeline.read_model();
    assert_eq!(model.target_page(&model.queue[0]).unwrap().name, "Dogs");
    assert_eq!(world.store.saved_queue()[0].page, Some(page("2")));
    assert_eq!(
        model.facebook.default_page,
        Some(page("1")),
        "the Default Page stays"
    );
}

#[test]
fn the_description_can_be_edited_at_review_and_the_edit_is_saved() {
    let world = World::new();
    let mut pipeline = world.at_review(&video_file("edit"));

    let events = pipeline.execute(Command::EditDescription {
        job: JOB,
        description: "Sleepy cat 😴 #cats #nap".into(),
    });

    assert_eq!(events, vec![Event::JobChanged(JOB)]);
    let description = |job: &vidpipe_core::Job| job.info.as_ref().unwrap().description.clone();
    assert_eq!(
        description(&pipeline.read_model().queue[0]),
        "Sleepy cat 😴 #cats #nap"
    );
    assert_eq!(
        description(&world.open().read_model().queue[0]),
        "Sleepy cat 😴 #cats #nap",
        "kept after a relaunch"
    );
}

#[test]
fn publish_asks_for_the_reel_with_the_edited_description_and_the_chosen_pages_token() {
    let world = World::new();
    let file = video_file("request");
    let mut pipeline = world.at_review(&file);
    pipeline.execute(Command::EditDescription {
        job: JOB,
        description: "Edited #cats".into(),
    });
    pipeline.execute(Command::ChoosePage {
        job: JOB,
        page: page("2"),
    });

    let events = pipeline.execute(Command::Publish(JOB));

    assert_eq!(
        publishes(&events),
        vec![PublishRequest {
            job: JOB,
            page: page("2"),
            token: PageToken("page-token-2".into()),
            post_type: PostType::Reel,
            file,
            description: "Edited #cats".into(),
            uploader: None,
            publish_at: None,
            phase: PublishPhase::Upload,
        }]
    );
    let job = &pipeline.read_model().queue[0];
    assert_eq!(
        (job.stage, job.status),
        (Stage::Publish, JobStatus::Running)
    );
}

#[test]
fn run_publish_uploads_the_reel_then_finishes_it_once_the_upload_is_saved() {
    let world = World::new();
    let file = video_file("run");
    let mut pipeline = world.at_review(&file);
    let request = publishes(&pipeline.execute(Command::Publish(JOB)))
        .pop()
        .unwrap();

    let mut reports = Vec::new();
    run_publish(&mut world.publisher.clone(), &request, &mut |r| {
        reports.push(r)
    });

    assert_eq!(
        world.publisher.publish_calls(),
        ["start 1", "upload reel-1 from 0"],
        "nothing is posted by the upload"
    );
    let steps: Vec<_> = reports.iter().map(|r| r.step.clone()).collect();
    assert!(matches!(&steps[0], PublishStep::Started(s) if s.video_id == "reel-1"));
    assert!(steps.contains(&PublishStep::Progress(UploadProgress {
        sent: 1000,
        total: 1000
    })));
    let Some(PublishStep::Uploaded(uploaded)) = steps.last().cloned() else {
        panic!("{steps:?}");
    };
    assert!(matches!(&uploaded, Uploaded::Reel(s) if s.video_id == "reel-1"));

    let mut events = Vec::new();
    for report in reports {
        events.extend(pipeline.execute(Command::RecordPublish(report)));
    }
    assert_eq!(
        world.store.saved_queue()[0].uploaded,
        Some(uploaded.clone()),
        "the upload is saved before the post is asked for"
    );
    let post = publishes(&events).pop().unwrap();
    assert_eq!(post.phase, PublishPhase::Post(uploaded));

    let mut steps = Vec::new();
    run_publish(&mut world.publisher.clone(), &post, &mut |r| {
        steps.push(r.step)
    });
    assert_eq!(
        world.publisher.publish_calls().last().unwrap(),
        "finish reel-1 Sleepy cat #cats"
    );
    match steps.last().unwrap() {
        PublishStep::Published(post) => {
            assert_eq!(post.link, "https://www.facebook.com/reel/reel-1");
            assert_eq!(post.post_type, PostType::Reel);
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn upload_progress_is_shown_on_the_job() {
    let world = World::new();
    let mut pipeline = world.at_review(&video_file("progress"));
    pipeline.execute(Command::Publish(JOB));

    let events = record(
        &mut pipeline,
        PublishStep::Progress(UploadProgress {
            sent: 250,
            total: 1000,
        }),
    );

    assert_eq!(events, vec![Event::JobChanged(JOB)]);
    let upload = pipeline.read_model().queue[0].upload.unwrap();
    assert_eq!(upload.percent(), 25);
}

#[test]
fn a_published_job_is_done_with_its_post_link_and_a_history_entry() {
    let world = World::new();
    let mut pipeline = world.at_review(&video_file("done"));
    pipeline.execute(Command::Publish(JOB));
    let link = "https://www.facebook.com/reel/reel-1";

    let events = record(&mut pipeline, PublishStep::Published(post(link)));

    assert!(events.contains(&Event::Published(JOB)), "{events:?}");
    let job = &pipeline.read_model().queue[0];
    assert_eq!(job.status, JobStatus::Published);
    assert_eq!(job.post, Some(post(link)));
    assert_eq!(job.upload, None);
    let entry = HistoryEntry {
        job: JOB,
        video_id: "111".into(),
        source_url: LINK.into(),
        page: page("1"),
        page_name: "Cats".into(),
        post: post(link),
    };
    assert_eq!(pipeline.read_model().history, vec![entry.clone()]);

    let relaunched = world.open();
    assert_eq!(relaunched.read_model().history, vec![entry]);
    assert_eq!(relaunched.read_model().queue[0].post, Some(post(link)));
    assert_eq!(
        relaunched.read_model().queue[0].status,
        JobStatus::Published
    );
}

#[test]
fn opening_the_post_opens_its_link_in_the_browser() {
    let world = World::new();
    let mut pipeline = world.at_review(&video_file("open"));
    pipeline.execute(Command::Publish(JOB));
    let link = "https://www.facebook.com/reel/reel-1";
    record(&mut pipeline, PublishStep::Published(post(link)));

    let events = pipeline.execute(Command::OpenPost(JOB));

    assert_eq!(events, vec![Event::OpenBrowser { url: link.into() }]);
}

#[test]
fn nothing_is_published_without_the_publish_command_even_after_a_relaunch() {
    let world = World::new();
    let mut pipeline = world.at_review(&video_file("nothing"));
    let mut events = pipeline.execute(Command::EditDescription {
        job: JOB,
        description: "x".into(),
    });
    events.extend(pipeline.execute(Command::ChoosePage {
        job: JOB,
        page: page("2"),
    }));
    events.extend(pipeline.execute(Command::RetryJob(JOB)));
    events.extend(pipeline.execute(Command::ConnectionRestored));
    events.extend(pipeline.execute(Command::RefreshPages));

    let mut relaunched = world.open();
    events.extend(relaunched.execute(Command::CheckTools));

    assert!(publishes(&events).is_empty(), "{events:?}");
    assert_eq!(
        relaunched.read_model().queue[0].status,
        JobStatus::ReadyForReview
    );
}

#[test]
fn a_publish_cut_short_by_quitting_during_the_upload_starts_over_on_relaunch() {
    let world = World::new();
    let mut pipeline = world.at_review(&video_file("quit"));
    pipeline.execute(Command::Publish(JOB));
    drop(pipeline);

    let mut relaunched = world.open();
    let events = relaunched.execute(Command::CheckTools);

    let again = publishes(&events);
    assert_eq!(again.len(), 1, "{events:?}");
    assert_eq!(again[0].phase, PublishPhase::Upload);
    let job = &relaunched.read_model().queue[0];
    assert_eq!(
        (job.stage, job.status),
        (Stage::Publish, JobStatus::Running)
    );
}

#[test]
fn a_failed_publish_is_explained_and_retry_publishes_again_with_any_new_edits() {
    let world = World::new();
    let file = video_file("fail");
    let mut pipeline = world.at_review(&file);
    let request = publishes(&pipeline.execute(Command::Publish(JOB)))
        .pop()
        .unwrap();
    world.publisher.fail_next(
        PublisherStep::FinishReel,
        PublisherError::new(PublisherErrorKind::Other, "POST /1/video_reels: HTTP 500"),
    );
    let events = publish_through(&mut pipeline, &mut world.publisher.clone(), request);

    let job = &pipeline.read_model().queue[0];
    assert_eq!(job.status, JobStatus::Failed);
    let failure = job.failure.clone().unwrap();
    assert_eq!(failure.title, "Couldn't publish to Cats");
    assert_eq!(failure.details, "POST /1/video_reels: HTTP 500");
    assert!(events.contains(&Event::Failed(failure)));
    assert!(pipeline.read_model().history.is_empty());

    pipeline.execute(Command::EditDescription {
        job: JOB,
        description: "Second try".into(),
    });
    let again = publishes(&pipeline.execute(Command::RetryJob(JOB)));
    assert_eq!(again.len(), 1);
    assert_eq!(again[0].description, "Second try");
}

#[test]
fn publishing_needs_a_page_the_owner_can_publish_to() {
    let world = World::new();
    let mut pipeline = world.at_review(&video_file("no-page"));
    pipeline.execute(Command::DisconnectFacebook);

    let events = pipeline.execute(Command::Publish(JOB));

    assert!(publishes(&events).is_empty());
    assert!(
        events
            .iter()
            .any(|e| matches!(e, Event::Failed(f) if f.title == "Facebook isn't connected")),
        "{events:?}"
    );
    assert_eq!(
        pipeline.read_model().queue[0].status,
        JobStatus::ReadyForReview
    );
}

#[test]
fn publishing_records_the_post_type_and_upload_time_for_stats() {
    let world = World::new();
    let start = SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000);
    let clock = vidpipe_core::fakes::FakeClock::at(start);
    let mut pipeline = world
        .at_review(&video_file("stats"))
        .with_clock(clock.clone());

    pipeline.execute(Command::Publish(JOB));
    clock.advance(Duration::from_secs(75));
    record(
        &mut pipeline,
        PublishStep::Published(post("https://fb.example/reel/1")),
    );

    let last = pipeline.read_model().stats_events.last().cloned();
    assert_eq!(
        last,
        Some(vidpipe_core::StatsEvent {
            at: start + Duration::from_secs(75),
            kind: vidpipe_core::StatsEventKind::Published {
                job: JOB,
                post_type: PostType::Reel,
                upload: Duration::from_secs(75),
            },
        })
    );
}
