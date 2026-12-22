//! The Library size cap: usage, the over-cap alert and cleanup, driven
//! through the pipeline core's public API against a fake file store.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use vidpipe_core::fakes::{FakeFetcher, FakeLibraryFiles, InMemoryStore};
use vidpipe_core::{
    Command, Event, FetchReport, FetchStep, HistoryEntry, InstalledTool, Job, JobId, JobStatus,
    Language, LibrarySettings, PageId, Pipeline, PostType, PublishedPost, Stage, Store, Tool,
    ToolsReport, VideoInfo, VideoRef,
};

const MB: u64 = 1_000_000;
const GB: u64 = 1_000_000_000;

fn library() -> PathBuf {
    PathBuf::from("/Movies/vidpipe")
}

fn file(name: &str) -> PathBuf {
    library().join(name)
}

/// A Job for TikTok video `video_id` whose video (and poster) are in the
/// Library, published `days` after a fixed start when `published` is set.
fn job(id: u64, video_id: &str, published: Option<u64>) -> Job {
    let mut job = Job::new(
        JobId(id),
        VideoRef::VideoId(video_id.into()),
        format!("https://www.tiktok.com/@owner/video/{video_id}"),
    );
    job.info = Some(VideoInfo {
        original_description: None,
        video_id: video_id.into(),
        author: "owner".into(),
        description: "A video".into(),
        duration: Duration::from_secs(30),
        width: 1080,
        height: 1920,
        size: 0,
        language: Language::English,
        file: file(&format!("{video_id}.mp4")),
        poster: Some(file(&format!("{video_id}.jpg"))),
    });
    match published {
        Some(days) => {
            job.stage = Stage::Publish;
            job.status = JobStatus::Published;
            job.page = Some(PageId("1".into()));
            job.post = Some(PublishedPost {
                post_type: PostType::Reel,
                video_id: format!("reel-{id}"),
                link: format!("https://www.facebook.com/reel/reel-{id}"),
                published_at: SystemTime::UNIX_EPOCH
                    + Duration::from_secs(1_800_000_000 + days * 86_400),
                scheduled: false,
            });
        }
        None => {
            job.stage = Stage::Review;
            job.status = JobStatus::ReadyForReview;
        }
    }
    job
}

/// The Library holds each Job's video (`video` bytes) and a 1 MB poster.
fn open(
    jobs: &[Job],
    video: u64,
    cap: u64,
) -> (Pipeline<InMemoryStore>, FakeLibraryFiles, InMemoryStore) {
    let store = InMemoryStore::default();
    store.clone().append_jobs(jobs).unwrap();
    store
        .clone()
        .save_library(&LibrarySettings {
            folder: library(),
            cap,
        })
        .unwrap();
    let files = FakeLibraryFiles::default();
    for job in jobs {
        let info = job.info.as_ref().unwrap();
        files.add(&info.file, video);
        if let Some(poster) = &info.poster {
            files.add(poster, MB);
        }
    }
    let pipeline = Pipeline::open(store.clone())
        .unwrap()
        .with_library(files.clone(), PathBuf::from("/default"));
    (pipeline, files, store)
}

fn over_cap(events: &[Event]) -> bool {
    events.contains(&Event::LibraryOverCap)
}

#[test]
fn launch_shows_the_saved_library_and_its_usage() {
    let (mut pipeline, _, _) = open(&[job(1, "111", Some(0))], 100 * MB, GB);

    let events = pipeline.execute(Command::CheckLibrary);

    let model = &pipeline.read_model().library;
    assert_eq!(model.folder, library());
    assert_eq!(model.cap, GB);
    assert_eq!(model.usage, Some(101 * MB));
    assert!(!model.over_cap());
    assert!(!over_cap(&events));
    assert!(pipeline.read_model().alerts.is_empty());
}

#[test]
fn a_new_library_uses_the_default_folder_and_cap() {
    let pipeline = Pipeline::open(InMemoryStore::default())
        .unwrap()
        .with_library(FakeLibraryFiles::default(), PathBuf::from("/default"));

    let model = &pipeline.read_model().library;
    assert_eq!(model.folder, PathBuf::from("/default"));
    assert_eq!(model.cap, vidpipe_core::DEFAULT_LIBRARY_CAP);
    assert_eq!(model.usage, None);
}

#[test]
fn going_over_the_cap_on_launch_raises_one_alert() {
    let jobs = [job(1, "111", Some(0)), job(2, "222", Some(1))];
    let (mut pipeline, _, _) = open(&jobs, 600 * MB, GB);

    let events = pipeline.execute(Command::CheckLibrary);

    assert!(over_cap(&events), "{events:?}");
    assert!(pipeline.read_model().library.over_cap());
    let alerts = &pipeline.read_model().alerts;
    assert_eq!(alerts.len(), 1);
    assert_eq!(alerts[0].title, "The Library is over its size cap");
    assert_eq!(
        alerts[0].cause,
        "The Library uses 1.2 GB, more than its 1.0 GB cap."
    );

    let again = pipeline.execute(Command::CheckLibrary);
    assert!(!over_cap(&again), "still over: no second alert");
    assert_eq!(pipeline.read_model().alerts.len(), 1);
}

#[test]
fn the_cap_is_checked_after_each_fetch() {
    let (mut pipeline, files, _) = open(&[], 0, GB);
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
    pipeline.execute(Command::CheckLibrary);
    pipeline.execute(Command::AddLinks {
        text: "https://www.tiktok.com/@owner/video/333".into(),
    });
    let mut video = FakeFetcher::video("333", "Big video");
    video.file = file("333.mp4");
    files.add(&video.file, 2 * GB);

    let events = pipeline.execute(Command::RecordFetch(FetchReport {
        job: JobId(1),
        step: FetchStep::Fetched(video),
    }));

    assert!(over_cap(&events), "{events:?}");
    assert_eq!(pipeline.read_model().library.usage, Some(2 * GB));
}

#[test]
fn lowering_the_cap_below_usage_raises_the_alert_and_is_saved() {
    let (mut pipeline, _, store) = open(&[job(1, "111", Some(0))], 300 * MB, GB);
    pipeline.execute(Command::CheckLibrary);

    let events = pipeline.execute(Command::SetLibraryCap { bytes: 200 * MB });

    assert!(over_cap(&events), "{events:?}");
    assert_eq!(pipeline.read_model().library.cap, 200 * MB);
    assert_eq!(
        store.clone().load_library().unwrap().map(|s| s.cap),
        Some(200 * MB)
    );
}

#[test]
fn the_library_location_can_be_changed() {
    let (mut pipeline, files, store) = open(&[job(1, "111", Some(0))], 300 * MB, GB);
    pipeline.execute(Command::CheckLibrary);
    let elsewhere = PathBuf::from("/Volumes/Big/vidpipe");
    files.add(&elsewhere.join("old.mp4"), 50 * MB);

    let events = pipeline.execute(Command::SetLibraryFolder {
        folder: elsewhere.clone(),
    });

    assert!(events.contains(&Event::LibraryFolderChanged(elsewhere.clone())));
    let model = &pipeline.read_model().library;
    assert_eq!(model.folder, elsewhere);
    assert_eq!(model.usage, Some(50 * MB));
    assert_eq!(
        store.clone().load_library().unwrap().map(|s| s.folder),
        Some(elsewhere)
    );
}

#[test]
fn cleanup_deletes_nothing_until_the_owner_confirms() {
    let jobs = [job(1, "111", Some(0)), job(2, "222", Some(1))];
    let (mut pipeline, files, _) = open(&jobs, 600 * MB, GB);
    pipeline.execute(Command::CheckLibrary);

    pipeline.execute(Command::CleanUpLibrary);

    let plan = pipeline.read_model().library.cleanup.clone().unwrap();
    assert_eq!(plan.jobs(), 1);
    assert_eq!(plan.bytes(), 601 * MB);
    assert!(
        files.deleted().is_empty(),
        "nothing deleted before confirming"
    );

    pipeline.execute(Command::CancelCleanup);
    assert_eq!(pipeline.read_model().library.cleanup, None);
    assert!(files.deleted().is_empty());
}

#[test]
fn cleanup_deletes_the_oldest_published_files_first() {
    // Queue order differs from publish order: 222, then 111, then 333.
    let jobs = [
        job(1, "111", Some(5)),
        job(2, "222", Some(1)),
        job(3, "333", Some(9)),
    ];
    let (mut pipeline, files, _) = open(&jobs, 400 * MB, 500 * MB);
    pipeline.execute(Command::CheckLibrary);
    assert_eq!(pipeline.read_model().library.usage, Some(1203 * MB));

    pipeline.execute(Command::CleanUpLibrary);
    let events = pipeline.execute(Command::ConfirmCleanup);

    assert_eq!(
        files.deleted(),
        vec![
            file("222.mp4"),
            file("222.jpg"),
            file("111.mp4"),
            file("111.jpg")
        ],
        "just enough of the oldest to get under the cap"
    );
    assert!(files.exists(&file("333.mp4")));
    assert!(events.contains(&Event::LibraryChanged), "{events:?}");
    let model = &pipeline.read_model().library;
    assert_eq!(model.usage, Some(401 * MB));
    assert_eq!(model.cleanup, None);
    assert!(!model.over_cap());
}

#[test]
fn unpublished_jobs_files_are_never_deleted() {
    let jobs = [
        job(1, "111", None),
        job(2, "222", Some(3)),
        job(3, "333", None),
    ];
    let (mut pipeline, files, _) = open(&jobs, 900 * MB, GB);
    pipeline.execute(Command::CheckLibrary);

    pipeline.execute(Command::CleanUpLibrary);
    pipeline.execute(Command::ConfirmCleanup);

    assert_eq!(files.deleted(), vec![file("222.mp4"), file("222.jpg")]);
    assert!(files.exists(&file("111.mp4")));
    assert!(files.exists(&file("333.mp4")));
    assert!(pipeline.read_model().library.over_cap(), "still over");

    // Only unpublished files are left: nothing to clean up, and it says why.
    let events = pipeline.execute(Command::CleanUpLibrary);
    assert_eq!(pipeline.read_model().library.cleanup, None);
    let failure = events
        .iter()
        .find_map(|e| match e {
            Event::Failed(failure) => Some(failure.clone()),
            _ => None,
        })
        .expect("a plain-language failure");
    assert_eq!(failure.title, "Nothing to clean up");
    assert_eq!(files.deleted().len(), 2);
}

#[test]
fn a_file_an_unpublished_job_shares_is_kept() {
    // The same TikTok video, published once and fetched again into the same
    // file for a Job that isn't published yet.
    let jobs = [job(1, "111", Some(0)), job(2, "111", None)];
    let (mut pipeline, files, _) = open(&jobs, 2 * GB, GB);
    pipeline.execute(Command::CheckLibrary);

    pipeline.execute(Command::CleanUpLibrary);
    pipeline.execute(Command::ConfirmCleanup);

    assert!(files.deleted().is_empty(), "{:?}", files.deleted());
}

#[test]
fn files_outside_the_library_are_never_deleted() {
    let mut old = job(1, "111", Some(0));
    if let Some(info) = &mut old.info {
        info.file = PathBuf::from("/Old/111.mp4");
        info.poster = None;
    }
    let (mut pipeline, files, _) = open(&[old, job(2, "222", Some(1))], 2 * GB, GB);
    pipeline.execute(Command::CheckLibrary);

    pipeline.execute(Command::CleanUpLibrary);
    pipeline.execute(Command::ConfirmCleanup);

    assert_eq!(files.deleted(), vec![file("222.mp4"), file("222.jpg")]);
    assert!(files.exists(Path::new("/Old/111.mp4")));
}

#[test]
fn a_file_that_cant_be_deleted_is_reported_in_plain_language() {
    let (mut pipeline, files, _) = open(&[job(1, "111", Some(0))], 2 * GB, GB);
    pipeline.execute(Command::CheckLibrary);
    files.fail_deletes_with("Operation not permitted (os error 1)");

    pipeline.execute(Command::CleanUpLibrary);
    let events = pipeline.execute(Command::ConfirmCleanup);

    let failure = events
        .iter()
        .find_map(|e| match e {
            Event::Failed(failure) => Some(failure.clone()),
            _ => None,
        })
        .expect("a plain-language failure");
    assert_eq!(failure.title, "Couldn't clean up the Library");
    assert!(failure.details.contains("Operation not permitted"));
}

#[test]
fn cleanup_also_frees_the_files_of_published_jobs_removed_from_the_queue() {
    let jobs = [
        job(1, "111", Some(1)),
        job(2, "222", None),
        job(3, "333", Some(5)),
    ];
    let (pipeline, files, store) = open(&jobs, 400 * MB, 500 * MB);
    for published in [&jobs[0], &jobs[2]] {
        store
            .clone()
            .append_history(&HistoryEntry {
                job: published.id,
                video_id: published.info.as_ref().unwrap().video_id.clone(),
                source_url: published.source_url.clone(),
                page: PageId("1".into()),
                page_name: "Cats".into(),
                post: published.post.clone().unwrap(),
            })
            .unwrap();
    }
    // A relaunch reads History back; then the Owner clears published Jobs.
    let mut pipeline = {
        drop(pipeline);
        Pipeline::open(store.clone())
            .unwrap()
            .with_library(files.clone(), PathBuf::from("/default"))
    };
    pipeline.execute(Command::RemoveJob(JobId(1)));
    pipeline.execute(Command::RemoveJob(JobId(3)));
    pipeline.execute(Command::CheckLibrary);

    pipeline.execute(Command::CleanUpLibrary);
    pipeline.execute(Command::ConfirmCleanup);

    assert_eq!(
        files.deleted(),
        vec![
            file("111.jpg"),
            file("111.mp4"),
            file("333.jpg"),
            file("333.mp4")
        ],
        "oldest first, found in the Library by the TikTok video ID"
    );
    assert!(
        files.exists(&file("222.mp4")),
        "still in the Queue, unpublished"
    );
}

#[test]
fn removing_a_job_deletes_its_videos_files_but_not_others() {
    let (mut pipeline, files, _) = open(&[job(1, "111", None), job(2, "222", None)], 100 * MB, GB);
    files.add(&file("111.en.srt"), 1);
    files.add(&file("111.km.mp4"), 100 * MB);

    let events = pipeline.execute(Command::RemoveJob(JobId(1)));

    assert!(events.contains(&Event::VideoRemoved("111".into())));
    let mut deleted = files.deleted();
    deleted.sort();
    assert_eq!(
        deleted,
        [
            file("111.en.srt"),
            file("111.jpg"),
            file("111.km.mp4"),
            file("111.mp4")
        ]
    );
    assert!(files.exists(&file("222.mp4")));
    assert_eq!(pipeline.read_model().library.usage, Some(101 * MB));
}

#[test]
fn removing_a_job_keeps_files_another_job_of_the_same_video_uses() {
    let (mut pipeline, files, _) = open(&[job(1, "111", None), job(2, "111", None)], 100 * MB, GB);

    let events = pipeline.execute(Command::RemoveJob(JobId(1)));

    assert!(files.deleted().is_empty());
    assert!(!events.iter().any(|e| matches!(e, Event::VideoRemoved(_))));
}
