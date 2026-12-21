//! Notifications, the Channel setting and cancelling around Review and
//! publishing, driven through the pipeline core's public API against fakes.

use std::time::{Duration, SystemTime};

use vidpipe_core::fakes::{
    FakeFetcher, FakeNotifier, FakePublisher, InMemorySecrets, InMemoryStore,
};
use vidpipe_core::{
    Command, Event, FetchError, FetchErrorKind, FetchReport, FetchStep, InstalledTool, JobId,
    JobStatus, Notice, NotificationKind, PageId, Pipeline, PostType, PublishReport, PublishStep,
    PublishedPost, Settings, Stage, Tool, ToolsReport,
};

const LINK: &str = "https://www.tiktok.com/@owner/video/111";
const JOB: JobId = JobId(1);

struct World {
    store: InMemoryStore,
    secrets: InMemorySecrets,
    publisher: FakePublisher,
    notifier: FakeNotifier,
}

impl World {
    fn new() -> Self {
        let publisher = FakePublisher::default();
        publisher.set_pages(vec![FakePublisher::page("1", "Cats")]);
        Self {
            store: InMemoryStore::default(),
            secrets: InMemorySecrets::default(),
            publisher,
            notifier: FakeNotifier::default(),
        }
    }

    fn open(&self) -> Pipeline<InMemoryStore> {
        Pipeline::open(self.store.clone())
            .unwrap()
            .with_facebook(self.publisher.clone(), self.secrets.clone())
            .with_notifier(self.notifier.clone())
    }

    /// Connected to Facebook with Cats as the Default Page, the tools
    /// installed, and one Job fetching.
    fn fetching(&self) -> Pipeline<InMemoryStore> {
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
        pipeline
    }

    fn at_review(&self) -> Pipeline<InMemoryStore> {
        let mut pipeline = self.fetching();
        fetched(&mut pipeline, "owner");
        pipeline
    }
}

fn fetched(pipeline: &mut Pipeline<InMemoryStore>, author: &str) -> Vec<Event> {
    let mut video = FakeFetcher::video("111", "Sleepy cat #cats\nsecond line");
    video.author = author.into();
    pipeline.execute(Command::RecordFetch(FetchReport {
        job: JOB,
        step: FetchStep::Fetched(video),
    }))
}

fn published(pipeline: &mut Pipeline<InMemoryStore>) -> Vec<Event> {
    pipeline.execute(Command::RecordPublish(PublishReport {
        job: JOB,
        step: PublishStep::Published(PublishedPost {
            post_type: PostType::Reel,
            video_id: "reel-1".into(),
            link: "https://www.facebook.com/reel/reel-1".into(),
            published_at: SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000),
            scheduled: false,
        }),
    }))
}

fn kinds(notifier: &FakeNotifier) -> Vec<NotificationKind> {
    notifier.sent().iter().map(|n| n.kind).collect()
}

#[test]
fn a_notification_says_when_a_job_is_ready_for_review_and_when_it_is_published() {
    let world = World::new();
    let mut pipeline = world.at_review();

    let ready = &world.notifier.sent()[0];
    assert_eq!(ready.kind, NotificationKind::ReadyForReview);
    assert_eq!(ready.job, JOB);
    assert_eq!(ready.title, "Ready for Review");
    assert_eq!(ready.body, "Sleepy cat #cats");

    pipeline.execute(Command::Publish(JOB));
    published(&mut pipeline);

    let done = &world.notifier.sent()[1];
    assert_eq!(done.kind, NotificationKind::Published);
    assert_eq!(done.title, "Published to Cats");
    assert_eq!(world.notifier.sent().len(), 2);
}

#[test]
fn a_notification_says_when_a_job_fails_in_plain_language() {
    let world = World::new();
    let mut pipeline = world.fetching();

    pipeline.execute(Command::RecordFetch(FetchReport {
        job: JOB,
        step: FetchStep::Failed(FetchError::new(
            FetchErrorKind::Unavailable,
            "ERROR: [TikTok] 111: Video not available",
        )),
    }));

    let sent = world.notifier.sent();
    assert_eq!(kinds(&world.notifier), vec![NotificationKind::Failed]);
    let failure = pipeline.read_model().queue[0].failure.clone().unwrap();
    assert_eq!(sent[0].title, failure.title);
    assert_eq!(sent[0].body, failure.cause);
}

#[test]
fn notifications_can_be_turned_off_and_stay_off_after_a_relaunch() {
    let world = World::new();
    let mut pipeline = world.open();

    let events = pipeline.execute(Command::SetNotifications { enabled: false });
    assert_eq!(events, vec![Event::SettingsChanged]);

    let mut pipeline = world.at_review();
    pipeline.execute(Command::Publish(JOB));
    published(&mut pipeline);

    assert_eq!(world.notifier.sent(), vec![]);
    assert!(!pipeline.read_model().settings.notifications);
}

#[test]
fn notifications_are_on_until_the_owner_turns_them_off() {
    let world = World::new();
    assert!(world.open().read_model().settings.notifications);
}

#[test]
fn the_channel_handle_is_saved_without_its_at_sign() {
    let world = World::new();
    let mut pipeline = world.open();

    pipeline.execute(Command::SetChannel {
        handle: "  @Owner ".into(),
    });

    let expected = Settings {
        channel: Some("owner".into()),
        notifications: true,
        ..Settings::default()
    };
    assert_eq!(pipeline.read_model().settings, expected);
    assert_eq!(world.open().read_model().settings, expected);

    pipeline.execute(Command::SetChannel { handle: "".into() });
    assert_eq!(pipeline.read_model().settings.channel, None);
}

#[test]
fn a_video_from_another_author_gives_a_warning_but_still_reaches_review() {
    let world = World::new();
    let mut pipeline = world.fetching();
    pipeline.execute(Command::SetChannel {
        handle: "owner".into(),
    });

    let events = fetched(&mut pipeline, "someone_else");

    let notice = Notice::NotFromChannel {
        author: "someone_else".into(),
        channel: "owner".into(),
    };
    assert!(
        events.contains(&Event::Notice(notice.clone())),
        "{events:?}"
    );
    assert!(notice.message().contains("@someone_else"));
    assert!(events.contains(&Event::ReadyForReview(JOB)));
    let model = pipeline.read_model();
    assert_eq!(model.other_author(&model.queue[0]), Some("someone_else"));

    let publishing = pipeline.execute(Command::Publish(JOB));
    assert!(
        publishing
            .iter()
            .any(|e| matches!(e, Event::PublishRequested(_))),
        "not blocked: {publishing:?}"
    );
}

#[test]
fn a_video_from_the_channel_gives_no_warning_whatever_the_case() {
    let world = World::new();
    let mut pipeline = world.fetching();
    pipeline.execute(Command::SetChannel {
        handle: "owner".into(),
    });

    let events = fetched(&mut pipeline, "Owner");

    assert!(!events.iter().any(|e| matches!(e, Event::Notice(_))));
    let model = pipeline.read_model();
    assert_eq!(model.other_author(&model.queue[0]), None);
}

#[test]
fn without_a_channel_set_no_author_is_warned_about() {
    let world = World::new();
    let mut pipeline = world.fetching();

    let events = fetched(&mut pipeline, "someone_else");

    assert!(!events.iter().any(|e| matches!(e, Event::Notice(_))));
}

#[test]
fn a_job_publishing_cant_be_cancelled() {
    let world = World::new();
    let mut pipeline = world.at_review();
    pipeline.execute(Command::Publish(JOB));
    assert_eq!(pipeline.read_model().queue[0].status, JobStatus::Running);

    let events = pipeline.execute(Command::CancelJob(JOB));

    assert_eq!(events, vec![Event::Notice(Notice::PublishCantBeCancelled)]);
    let removing = pipeline.execute(Command::RemoveJob(JOB));
    assert!(!removing.contains(&Event::JobRemoved(JOB)));
    assert_eq!(pipeline.read_model().queue.len(), 1);
}

#[test]
fn a_published_job_can_be_removed_from_the_queue_and_history_keeps_it() {
    let world = World::new();
    let mut pipeline = world.at_review();
    pipeline.execute(Command::Publish(JOB));
    published(&mut pipeline);

    pipeline.execute(Command::RemoveJob(JOB));

    let reopened = world.open();
    assert!(reopened.read_model().queue.is_empty());
    assert_eq!(reopened.read_model().history.len(), 1);
}

#[test]
fn cancelling_a_job_waiting_to_publish_takes_it_back_to_review() {
    let world = World::new();
    let mut pipeline = world.fetching();
    pipeline.execute(Command::AddLinks {
        text: "https://www.tiktok.com/@owner/video/222".into(),
    });
    fetched(&mut pipeline, "owner");
    // Job 2 now fetches; Job 1 waits to publish behind it.
    pipeline.execute(Command::Publish(JOB));
    assert_eq!(
        (
            pipeline.read_model().queue[0].stage,
            pipeline.read_model().queue[0].status
        ),
        (Stage::Publish, JobStatus::Waiting)
    );

    pipeline.execute(Command::CancelJob(JOB));

    let job = &pipeline.read_model().queue[0];
    assert_eq!(
        (job.stage, job.status),
        (Stage::Review, JobStatus::ReadyForReview)
    );
}
