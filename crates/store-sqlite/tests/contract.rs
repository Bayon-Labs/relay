//! Contract tests for the SQLite Store: what the pipeline core relies on.

use vidpipe_core::{Job, JobId, JobStatus, Stage, Store, VideoRef};
use vidpipe_store_sqlite::SqliteStore;

fn job(id: u64, video: VideoRef, url: &str) -> Job {
    Job {
        id: JobId(id),
        video,
        source_url: url.to_owned(),
        stage: Stage::Fetch,
        status: JobStatus::Waiting,
    }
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
