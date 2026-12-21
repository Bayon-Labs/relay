//! Stats: numbers about the pipeline, computed from the recorded stats
//! events (not kept as counters), driven through the core's public API.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use jiff::civil::date;
use jiff::tz::{Offset, TimeZone};
use vidpipe_core::fakes::{
    FakeClock, FakeFetcher, FakeLibraryFiles, FakePublisher, InMemorySecrets, InMemoryStore,
};
use vidpipe_core::{
    Command, FailureCategory, FetchError, FetchErrorKind, FetchReport, FetchStep, FetchedVideo,
    InstalledTool, JobId, Pipeline, PostType, StatsEvent, StatsEventKind, StatsPeriod, Store, Tool,
    ToolsReport,
};

/// 2027-01-04 00:00 UTC, a Monday.
fn monday() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_799_020_800)
}

fn at(days: u64, hours: u64) -> SystemTime {
    monday() + Duration::from_secs(days * 86_400 + hours * 3_600)
}

fn event(at: SystemTime, kind: StatsEventKind) -> StatsEvent {
    StatsEvent { at, kind }
}

fn fetched(job: u64, secs: u64) -> StatsEventKind {
    StatsEventKind::Fetched {
        job: JobId(job),
        download: Duration::from_secs(secs),
    }
}

fn published(job: u64, post_type: PostType, secs: u64) -> StatsEventKind {
    StatsEventKind::Published {
        job: JobId(job),
        post_type,
        upload: Duration::from_secs(secs),
    }
}

fn failed(job: u64, category: FailureCategory) -> StatsEventKind {
    StatsEventKind::Failed {
        job: JobId(job),
        category,
    }
}

/// Three weeks of pipeline activity, across a month boundary.
fn seeded_history() -> Vec<StatsEvent> {
    vec![
        // Monday 2027-01-04
        event(at(0, 9), fetched(1, 10)),
        event(at(0, 9), StatsEventKind::LibraryMeasured { bytes: 100 }),
        event(at(0, 10), published(1, PostType::Reel, 30)),
        event(at(0, 11), fetched(2, 20)),
        event(at(0, 12), failed(2, FailureCategory::RateLimited)),
        // Tuesday 2027-01-05
        event(at(1, 9), fetched(3, 30)),
        event(at(1, 10), published(3, PostType::PageVideo, 60)),
        event(at(1, 11), StatsEventKind::Scheduled { job: JobId(4) }),
        event(at(1, 12), StatsEventKind::LibraryMeasured { bytes: 300 }),
        // Monday 2027-01-11
        event(at(7, 9), failed(5, FailureCategory::VideoUnavailable)),
        event(at(7, 10), failed(6, FailureCategory::RateLimited)),
        // Monday 2027-02-01
        event(at(28, 9), fetched(7, 40)),
        event(at(28, 10), published(7, PostType::Reel, 90)),
        event(at(28, 11), StatsEventKind::LibraryMeasured { bytes: 200 }),
    ]
}

fn seeded_pipeline() -> Pipeline<InMemoryStore> {
    let mut store = InMemoryStore::default();
    for event in seeded_history() {
        store.append_stats_event(&event).unwrap();
    }
    Pipeline::open(store).unwrap()
}

#[test]
fn counts_by_day() {
    let pipeline = seeded_pipeline();
    let stats = pipeline
        .read_model()
        .stats(StatsPeriod::Day, &TimeZone::UTC, at(365, 0));

    // Every day from the first event to the last, empty days included.
    assert_eq!(stats.buckets.len(), 29);
    let first = &stats.buckets[0];
    assert_eq!(first.start, date(2027, 1, 4));
    assert_eq!(
        (
            first.processed,
            first.reels,
            first.page_videos,
            first.scheduled,
            first.failed
        ),
        (2, 1, 0, 0, 1)
    );
    let second = &stats.buckets[1];
    assert_eq!(second.start, date(2027, 1, 5));
    assert_eq!(
        (
            second.processed,
            second.reels,
            second.page_videos,
            second.scheduled,
            second.failed
        ),
        (1, 0, 1, 1, 0)
    );
    let empty = &stats.buckets[2];
    assert_eq!(empty.start, date(2027, 1, 6));
    assert_eq!(empty.published(), 0);
    assert_eq!(stats.buckets[28].start, date(2027, 2, 1));
    assert_eq!(stats.buckets[28].reels, 1);
}

#[test]
fn counts_by_week_start_on_monday() {
    let pipeline = seeded_pipeline();
    let stats = pipeline
        .read_model()
        .stats(StatsPeriod::Week, &TimeZone::UTC, at(365, 0));

    let starts: Vec<_> = stats.buckets.iter().map(|b| b.start).collect();
    assert_eq!(
        starts,
        [
            date(2027, 1, 4),
            date(2027, 1, 11),
            date(2027, 1, 18),
            date(2027, 1, 25),
            date(2027, 2, 1)
        ]
    );
    let week = &stats.buckets[0];
    assert_eq!(
        (
            week.processed,
            week.published(),
            week.scheduled,
            week.failed
        ),
        (3, 2, 1, 1)
    );
    assert_eq!(stats.buckets[1].failed, 2);
}

#[test]
fn counts_by_month() {
    let pipeline = seeded_pipeline();
    let stats = pipeline
        .read_model()
        .stats(StatsPeriod::Month, &TimeZone::UTC, at(365, 0));

    assert_eq!(stats.buckets.len(), 2);
    let january = &stats.buckets[0];
    assert_eq!(january.start, date(2027, 1, 1));
    assert_eq!(
        (
            january.processed,
            january.reels,
            january.page_videos,
            january.scheduled,
            january.failed
        ),
        (3, 1, 1, 1, 3)
    );
    let february = &stats.buckets[1];
    assert_eq!(february.start, date(2027, 2, 1));
    assert_eq!((february.processed, february.reels), (1, 1));
}

#[test]
fn buckets_follow_the_owners_time_zone() {
    let pipeline = seeded_pipeline();
    // In UTC-10, Monday 09:00 UTC is still Sunday 2027-01-03.
    let hawaii = TimeZone::fixed(Offset::constant(-10));
    let stats = pipeline
        .read_model()
        .stats(StatsPeriod::Day, &hawaii, at(365, 0));

    assert_eq!(stats.buckets[0].start, date(2027, 1, 3));
    assert_eq!(stats.buckets[0].processed, 1);
}

#[test]
fn averages_download_and_upload_times() {
    let pipeline = seeded_pipeline();
    let stats = pipeline
        .read_model()
        .stats(StatsPeriod::Month, &TimeZone::UTC, at(365, 0));

    // (10 + 20 + 30 + 40) / 4 and (30 + 60 + 90) / 3.
    assert_eq!(stats.average_download, Some(Duration::from_secs(25)));
    assert_eq!(stats.average_upload, Some(Duration::from_secs(60)));
}

#[test]
fn groups_failures_by_category_most_common_first() {
    let pipeline = seeded_pipeline();
    let stats = pipeline
        .read_model()
        .stats(StatsPeriod::Week, &TimeZone::UTC, at(365, 0));

    let failures: Vec<_> = stats
        .failures
        .iter()
        .map(|f| (f.category.name(), f.count))
        .collect();
    assert_eq!(
        failures,
        [("Facebook rate limit", 2), ("Video unavailable", 1)]
    );
}

#[test]
fn library_disk_use_over_time() {
    let pipeline = seeded_pipeline();
    let stats = pipeline
        .read_model()
        .stats(StatsPeriod::Day, &TimeZone::UTC, at(365, 0));

    let usage: Vec<_> = stats
        .library_usage
        .iter()
        .map(|p| (p.at, p.bytes))
        .collect();
    assert_eq!(
        usage,
        [(at(0, 9), 100), (at(1, 12), 300), (at(28, 11), 200)]
    );
}

#[test]
fn no_history_means_empty_stats() {
    let pipeline = Pipeline::open(InMemoryStore::default()).unwrap();
    let stats = pipeline
        .read_model()
        .stats(StatsPeriod::Day, &TimeZone::UTC, at(365, 0));

    assert!(stats.buckets.is_empty());
    assert_eq!(stats.average_download, None);
    assert_eq!(stats.average_upload, None);
    assert!(stats.failures.is_empty());
    assert!(stats.library_usage.is_empty());
}

// Recording: the pipeline records stats events as Jobs move, and saves them.

fn tools_ready(pipeline: &mut Pipeline<InMemoryStore>) {
    for tool in Tool::ALL {
        let installed = InstalledTool {
            version: "1".into(),
            release: "1".into(),
        };
        pipeline.execute(Command::RecordTools(ToolsReport::Found {
            tool,
            installed: Some(installed),
            latest: Some("1".into()),
        }));
    }
    pipeline.execute(Command::RecordTools(ToolsReport::Finished));
}

fn video(id: &str) -> FetchedVideo {
    FakeFetcher::video(id, "A video")
}

#[test]
fn records_download_time_and_failures_as_jobs_run() {
    let store = InMemoryStore::default();
    let clock = FakeClock::at(monday());
    let mut pipeline = Pipeline::open(store.clone())
        .unwrap()
        .with_clock(clock.clone());
    tools_ready(&mut pipeline);
    pipeline.execute(Command::AddLinks {
        text: "https://www.tiktok.com/@owner/video/111 https://www.tiktok.com/@owner/video/222"
            .into(),
    });

    clock.advance(Duration::from_secs(42));
    pipeline.execute(Command::RecordFetch(FetchReport {
        job: JobId(1),
        step: FetchStep::Fetched(video("111")),
    }));
    clock.advance(Duration::from_secs(5));
    pipeline.execute(Command::RecordFetch(FetchReport {
        job: JobId(2),
        step: FetchStep::Failed(FetchError::new(FetchErrorKind::Unavailable, "private")),
    }));

    let expected = vec![
        event(monday() + Duration::from_secs(42), fetched(1, 42)),
        event(
            monday() + Duration::from_secs(47),
            failed(2, FailureCategory::VideoUnavailable),
        ),
    ];
    assert_eq!(pipeline.read_model().stats_events, expected);
    // Saved, so they're still there after a relaunch.
    let reopened = Pipeline::open(store).unwrap();
    assert_eq!(reopened.read_model().stats_events, expected);
}

#[test]
fn records_library_disk_use_when_it_changes() {
    let files = FakeLibraryFiles::default();
    let clock = FakeClock::at(monday());
    let mut pipeline = Pipeline::open(InMemoryStore::default())
        .unwrap()
        .with_clock(clock.clone())
        .with_library(files.clone(), PathBuf::from("/Movies/vidpipe"));

    files.add(Path::new("/Movies/vidpipe/a.mp4"), 1_000);
    pipeline.execute(Command::CheckLibrary);
    clock.advance(Duration::from_secs(60));
    pipeline.execute(Command::CheckLibrary); // unchanged: not recorded again
    files.add(Path::new("/Movies/vidpipe/b.mp4"), 500);
    pipeline.execute(Command::CheckLibrary);

    let usage: Vec<_> = pipeline
        .read_model()
        .stats(StatsPeriod::Day, &TimeZone::UTC, at(365, 0))
        .library_usage
        .iter()
        .map(|p| p.bytes)
        .collect();
    assert_eq!(usage, [1_000, 1_500]);
}

#[test]
fn a_stats_event_that_cant_be_saved_is_an_alert_and_the_job_goes_on() {
    let store = InMemoryStore::default();
    let mut pipeline = Pipeline::open(store.clone())
        .unwrap()
        .with_clock(FakeClock::at(monday()))
        .with_facebook(FakePublisher::default(), InMemorySecrets::default());
    tools_ready(&mut pipeline);
    pipeline.execute(Command::AddLinks {
        text: "https://www.tiktok.com/@owner/video/111".into(),
    });
    store.fail_writes_with("disk I/O error");
    pipeline.execute(Command::RecordFetch(FetchReport {
        job: JobId(1),
        step: FetchStep::Fetched(video("111")),
    }));

    let model = pipeline.read_model();
    assert!(model.stats_events.is_empty());
    assert!(
        model
            .alerts
            .iter()
            .any(|a| a.title == "Couldn't save Stats" && a.details == "disk I/O error")
    );
}

#[test]
fn an_unchanged_library_is_not_recorded_again_after_a_relaunch() {
    let store = InMemoryStore::default();
    let files = FakeLibraryFiles::default();
    files.add(Path::new("/Movies/vidpipe/a.mp4"), 1_000);
    for _ in 0..2 {
        let mut pipeline = Pipeline::open(store.clone())
            .unwrap()
            .with_clock(FakeClock::at(monday()))
            .with_library(files.clone(), PathBuf::from("/Movies/vidpipe"));
        pipeline.execute(Command::CheckLibrary);
    }

    let reopened = Pipeline::open(store).unwrap();
    assert_eq!(reopened.read_model().stats_events.len(), 1);
}
