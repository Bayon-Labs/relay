//! Contract tests for the SQLite Store: what the pipeline core relies on.

use std::path::PathBuf;
use std::time::Duration;

use vidpipe_core::{
    Failure, FailureKind, FetchErrorKind, Job, JobId, JobStatus, Language, LibrarySettings,
    PublishErrorKind, Stage, Store, VideoInfo, VideoRef,
};
use vidpipe_store_sqlite::SqliteStore;

fn job(id: u64, video: VideoRef, url: &str) -> Job {
    Job::new(JobId(id), video, url)
}

#[test]
fn a_new_database_has_an_empty_queue() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = SqliteStore::open(dir.path().join("vidpipe.sqlite3")).unwrap();

    assert_eq!(store.load_queue().unwrap(), vec![]);
}

#[test]
fn appended_jobs_are_restored_in_queue_order_after_reopening() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("vidpipe.sqlite3");
    let first = vec![
        job(
            1,
            VideoRef::VideoId("7412345678901234567".into()),
            "https://www.tiktok.com/@a/video/7412345678901234567",
        ),
        job(
            2,
            VideoRef::ShortLink("vm.tiktok.com/ZMabc".into()),
            "https://vm.tiktok.com/ZMabc/",
        ),
    ];
    let second = vec![job(
        3,
        VideoRef::VideoId("9".into()),
        "https://www.tiktok.com/@a/video/9",
    )];

    {
        let mut store = SqliteStore::open(&path).unwrap();
        store.append_jobs(&first).unwrap();
        store.append_jobs(&second).unwrap();
    }
    let mut reopened = SqliteStore::open(&path).unwrap();

    let expected: Vec<Job> = first.into_iter().chain(second).collect();
    assert_eq!(reopened.load_queue().unwrap(), expected);
}

#[test]
fn appending_is_all_or_none() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = SqliteStore::open(dir.path().join("vidpipe.sqlite3")).unwrap();
    store
        .append_jobs(&[job(
            1,
            VideoRef::VideoId("1".into()),
            "https://www.tiktok.com/@a/video/1",
        )])
        .unwrap();

    // Job id 1 is already taken, so the whole batch must be refused.
    let result = store.append_jobs(&[
        job(
            2,
            VideoRef::VideoId("2".into()),
            "https://www.tiktok.com/@a/video/2",
        ),
        job(
            1,
            VideoRef::VideoId("3".into()),
            "https://www.tiktok.com/@a/video/3",
        ),
    ]);

    let error = result.unwrap_err();
    assert!(!error.details.is_empty());
    assert_eq!(store.load_queue().unwrap().len(), 1);
}

#[test]
fn a_file_that_is_not_a_database_fails_to_open_with_the_raw_error_kept() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("vidpipe.sqlite3");
    std::fs::write(
        &path,
        b"this is not a database, just some text that is long enough",
    )
    .unwrap();

    let error = SqliteStore::open(&path)
        .err()
        .expect("expected open to fail");

    assert!(
        error.details.contains("not a database"),
        "{}",
        error.details
    );
}

fn info(video_id: &str) -> VideoInfo {
    VideoInfo {
        video_id: video_id.into(),
        author: "scout2015".into(),
        description: "霸道总裁 第1集 #短剧 ❤️".into(),
        original_description: Some("原文".into()),
        duration: Duration::from_millis(10_500),
        width: 720,
        height: 1280,
        size: 1_542_130,
        language: Language::Chinese,
        file: PathBuf::from("/Library/vidpipe/6718335390845095173.mp4"),
        poster: Some(PathBuf::from("/Library/vidpipe/6718335390845095173.jpg")),
    }
}

#[test]
fn every_stage_and_status_and_the_fetched_info_survive_a_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("vidpipe.sqlite3");
    let short = job(
        1,
        VideoRef::ShortLink("vm.tiktok.com/ZMabc".into()),
        "https://vm.tiktok.com/ZMabc/",
    );
    let mut cases = Vec::new();
    for (i, (stage, status)) in [
        (Stage::Fetch, JobStatus::Running),
        (Stage::Transform(0), JobStatus::Waiting),
        (Stage::Transform(3), JobStatus::Running),
        (Stage::Review, JobStatus::ReadyForReview),
    ]
    .into_iter()
    .enumerate()
    {
        let id = i as u64 + 1;
        let mut job = job(
            id,
            VideoRef::VideoId(id.to_string()),
            "https://www.tiktok.com/@a/video/1",
        );
        job.stage = stage;
        job.status = status;
        if stage != Stage::Fetch {
            job.info = Some(info(&id.to_string()));
        }
        cases.push(job);
    }
    let mut failed = job(
        5,
        VideoRef::VideoId("5".into()),
        "https://www.tiktok.com/@a/video/5",
    );
    failed.status = JobStatus::Failed;
    failed.failure = Some(Failure {
        title: "TikTok download failed".into(),
        cause: "TikTok may have changed its site.".into(),
        action: "Update tools, then retry".into(),
        kind: FailureKind::Fetch(FetchErrorKind::ToolBroken),
        details: "ERROR: [TikTok] 5: Unable to extract".into(),
    });
    cases.push(failed.clone());
    // Each failure category round-trips.
    let kinds = [
        FailureKind::Other,
        FailureKind::Publish(PublishErrorKind::ReelDailyLimit),
        FailureKind::Publish(PublishErrorKind::Offline),
    ];
    for (n, kind) in kinds.into_iter().enumerate() {
        let mut other = failed.clone();
        other.id = JobId(20 + n as u64);
        other.failure.as_mut().unwrap().kind = kind;
        cases.push(other);
    }
    // A short link learns its video ID at Fetch.
    let mut resolved = short.clone();
    resolved.id = JobId(6);
    resolved.source_url = "https://vm.tiktok.com/ZMxyz/".into();

    {
        let mut store = SqliteStore::open(&path).unwrap();
        let mut waiting: Vec<Job> = cases
            .iter()
            .map(|j| job(j.id.0, j.video.clone(), &j.source_url))
            .collect();
        waiting.push(resolved.clone());
        store.append_jobs(&waiting).unwrap();
        for job in &cases {
            store.update_job(job).unwrap();
        }
        resolved.video = VideoRef::VideoId("777".into());
        store.update_job(&resolved).unwrap();
    }
    let mut reopened = SqliteStore::open(&path).unwrap();

    let mut expected = cases;
    expected.push(resolved);
    assert_eq!(reopened.load_queue().unwrap(), expected);
}

#[test]
fn download_progress_is_not_saved() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = SqliteStore::open(dir.path().join("vidpipe.sqlite3")).unwrap();
    let mut job = job(
        1,
        VideoRef::VideoId("1".into()),
        "https://www.tiktok.com/@a/video/1",
    );
    store.append_jobs(std::slice::from_ref(&job)).unwrap();

    job.status = JobStatus::Running;
    job.download = Some(vidpipe_core::FetchProgress {
        received: 5,
        total: Some(10),
        bytes_per_second: None,
    });
    store.update_job(&job).unwrap();

    assert_eq!(store.load_queue().unwrap()[0].download, None);
    assert_eq!(store.load_queue().unwrap()[0].status, JobStatus::Running);
}

#[test]
fn a_database_from_before_fetch_opens_with_its_queue_intact() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("vidpipe.sqlite3");
    {
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute_batch(
            "CREATE TABLE jobs (
                id INTEGER PRIMARY KEY, position INTEGER NOT NULL, video_kind TEXT NOT NULL,
                video TEXT NOT NULL, source_url TEXT NOT NULL, stage TEXT NOT NULL,
                status TEXT NOT NULL);
             INSERT INTO jobs VALUES (1, 1, 'video_id', '9', 'https://www.tiktok.com/@a/video/9', 'fetch', 'waiting');
             PRAGMA user_version = 1;",
        )
        .unwrap();
    }

    let mut store = SqliteStore::open(&path).unwrap();

    assert_eq!(
        store.load_queue().unwrap(),
        vec![job(
            1,
            VideoRef::VideoId("9".into()),
            "https://www.tiktok.com/@a/video/9"
        )]
    );
}

#[test]
fn library_settings_are_empty_until_saved_and_survive_reopening() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("vidpipe.sqlite3");
    {
        let mut store = SqliteStore::open(&path).unwrap();
        assert_eq!(store.load_library().unwrap(), None);
        store
            .save_library(&LibrarySettings {
                folder: PathBuf::from("/Movies/vidpipe"),
                cap: 10_000_000_000,
            })
            .unwrap();
        store
            .save_library(&LibrarySettings {
                folder: PathBuf::from("/Volumes/Big/vidpipe"),
                cap: 20_000_000_000,
            })
            .unwrap();
    }
    let mut reopened = SqliteStore::open(&path).unwrap();

    assert_eq!(
        reopened.load_library().unwrap(),
        Some(LibrarySettings {
            folder: PathBuf::from("/Volumes/Big/vidpipe"),
            cap: 20_000_000_000,
        })
    );
}
