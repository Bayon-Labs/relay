//! History and duplicate warnings, driven through the pipeline core's public
//! API against fake Store, Secrets, Publisher and Fetcher ports.

use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use vidpipe_core::fakes::{FakeFetcher, FakePublisher, InMemorySecrets, InMemoryStore};
use vidpipe_core::{
    Command, Event, FetchReport, FetchStep, HistoryEntry, HistoryFilter, HistoryStatus,
    InstalledTool, JobId, JobStatus, PageId, Pipeline, PostType, PublishReport, PublishRequest,
    PublishStep, PublishedPost, Stage, Store, Tool, ToolsReport,
};

const LINK: &str = "https://www.tiktok.com/@owner/video/111";
const JOB: JobId = JobId(1);
const DAY: u64 = 24 * 60 * 60;

fn page(id: &str) -> PageId {
    PageId(id.into())
}

fn at(days: u64) -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000 + days * DAY)
}

/// A History entry for TikTok video `video_id` on Page `page_id`, published
/// `days` after a fixed start.
fn entry(job: u64, video_id: &str, page_id: &str, page_name: &str, days: u64) -> HistoryEntry {
    HistoryEntry {
        job: JobId(job),
        video_id: video_id.into(),
        source_url: format!("https://www.tiktok.com/@owner/video/{video_id}"),
        page: page(page_id),
        page_name: page_name.into(),
        post: PublishedPost {
            post_type: PostType::Reel,
            video_id: format!("reel-{job}"),
            link: format!("https://www.facebook.com/reel/reel-{job}"),
            published_at: at(days),
            scheduled: false,
        },
    }
}

fn video_file(name: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!("vidpipe-history-{name}.mp4"));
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

/// Connected to Facebook with Cats (1) as the Default Page and Dogs (2) also
/// listed, History holding `history`, and TikTok video 111 at Review as Job 1.
fn at_review(history: &[HistoryEntry], name: &str) -> Pipeline<InMemoryStore> {
    let store = InMemoryStore::default();
    for entry in history {
        store.clone().append_history(entry).unwrap();
    }
    let publisher = FakePublisher::default();
    publisher.set_pages(vec![
        FakePublisher::page("1", "Cats"),
        FakePublisher::page("2", "Dogs"),
    ]);
    let mut pipeline = Pipeline::open(store)
        .unwrap()
        .with_facebook(publisher, InMemorySecrets::default());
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
    video.file = video_file(name);
    let events = pipeline.execute(Command::RecordFetch(FetchReport {
        job: JOB,
        step: FetchStep::Fetched(video),
    }));
    assert!(events.contains(&Event::ReadyForReview(JOB)), "{events:?}");
    pipeline
}

#[test]
fn review_warns_when_the_same_video_is_already_on_the_chosen_page() {
    let earlier = entry(9, "111", "1", "Cats", 0);
    let mut pipeline = at_review(&[entry(8, "222", "1", "Cats", 0), earlier.clone()], "warn");

    let model = pipeline.read_model();
    assert_eq!(model.duplicate_of(&model.queue[0]), Some(&earlier));

    pipeline.execute(Command::ChoosePage {
        job: JOB,
        page: page("2"),
    });
    let model = pipeline.read_model();
    assert_eq!(
        model.duplicate_of(&model.queue[0]),
        None,
        "the same video on another Page isn't a duplicate"
    );
}

#[test]
fn a_different_video_on_the_same_page_is_not_a_duplicate() {
    let pipeline = at_review(&[entry(9, "222", "1", "Cats", 0)], "different");

    let model = pipeline.read_model();
    assert_eq!(model.duplicate_of(&model.queue[0]), None);
}

#[test]
fn publish_holds_a_duplicate_back_with_a_warning() {
    let mut pipeline = at_review(&[entry(9, "111", "1", "Cats", 0)], "held");

    let events = pipeline.execute(Command::Publish(JOB));

    assert!(publishes(&events).is_empty(), "{events:?}");
    let failure = events
        .iter()
        .find_map(|e| match e {
            Event::Failed(failure) => Some(failure.clone()),
            _ => None,
        })
        .expect("a warning");
    assert_eq!(failure.title, "Already published to Cats");
    assert!(failure.action.contains("Post anyway"), "{failure:?}");
    let job = &pipeline.read_model().queue[0];
    assert_eq!(
        (job.stage, job.status),
        (Stage::Review, JobStatus::ReadyForReview)
    );
}

#[test]
fn post_anyway_publishes_a_duplicate_on_purpose() {
    let mut pipeline = at_review(&[entry(9, "111", "1", "Cats", 0)], "anyway");

    let events = pipeline.execute(Command::PublishAnyway(JOB));

    let requests = publishes(&events);
    assert_eq!(requests.len(), 1, "{events:?}");
    assert_eq!(requests[0].page, page("1"));

    let post = PublishedPost {
        post_type: PostType::Reel,
        video_id: "reel-1".into(),
        link: "https://www.facebook.com/reel/reel-1".into(),
        published_at: at(3),
        scheduled: false,
    };
    pipeline.execute(Command::RecordPublish(PublishReport {
        job: JOB,
        step: PublishStep::Published(post),
    }));
    let rows = pipeline
        .read_model()
        .find_history_at(&HistoryFilter::default(), pipeline.now());
    let statuses: Vec<_> = rows.iter().map(|r| (r.entry.job, r.status)).collect();
    assert_eq!(
        statuses,
        vec![
            (JOB, HistoryStatus::PostedAgain),
            (JobId(9), HistoryStatus::Published)
        ]
    );
}

#[test]
fn post_anyway_without_a_duplicate_publishes_like_publish() {
    let mut pipeline = at_review(&[], "plain");

    let events = pipeline.execute(Command::PublishAnyway(JOB));

    assert_eq!(publishes(&events).len(), 1, "{events:?}");
}

#[test]
fn history_lists_newest_first_and_filters_by_text_page_date_and_status() {
    let history = [
        entry(1, "111", "1", "Cats", 0),
        entry(2, "222", "2", "Dogs", 5),
        entry(3, "111", "1", "Cats", 10),
        entry(4, "333", "1", "Cats", 20),
    ];
    let pipeline = at_review(&history, "filters");
    let model = pipeline.read_model();
    let jobs = |filter: HistoryFilter| -> Vec<u64> {
        model
            .find_history_at(&filter, pipeline.now())
            .iter()
            .map(|r| r.entry.job.0)
            .collect()
    };

    assert_eq!(jobs(HistoryFilter::default()), vec![4, 3, 2, 1]);
    assert_eq!(
        jobs(HistoryFilter {
            text: "dOGs".into(),
            ..Default::default()
        }),
        vec![2],
        "matches the Page name, ignoring case"
    );
    assert_eq!(
        jobs(HistoryFilter {
            text: " 111 ".into(),
            ..Default::default()
        }),
        vec![3, 1],
        "matches the TikTok video"
    );
    assert_eq!(
        jobs(HistoryFilter {
            text: "reel-4".into(),
            ..Default::default()
        }),
        vec![4],
        "matches the post link"
    );
    assert_eq!(
        jobs(HistoryFilter {
            page: Some(page("1")),
            ..Default::default()
        }),
        vec![4, 3, 1]
    );
    assert_eq!(
        jobs(HistoryFilter {
            since: Some(at(5)),
            until: Some(at(10)),
            ..Default::default()
        }),
        vec![3, 2],
        "both ends of the date range are included"
    );
    assert_eq!(
        jobs(HistoryFilter {
            status: Some(HistoryStatus::PostedAgain),
            ..Default::default()
        }),
        vec![3]
    );
    assert_eq!(
        jobs(HistoryFilter {
            page: Some(page("1")),
            status: Some(HistoryStatus::Published),
            text: "333".into(),
            ..Default::default()
        }),
        vec![4],
        "filters combine"
    );
}
