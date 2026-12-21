//! Contract tests for the SQLite Store: what publishing relies on.

use std::time::{Duration, SystemTime};

use vidpipe_core::{
    HistoryEntry, Job, JobId, JobStatus, PageId, PostType, PublishedPost, Stage, Store,
    UploadProgress, UploadSession, Uploaded, VideoRef,
};
use vidpipe_store_sqlite::SqliteStore;

fn post(video_id: &str) -> PublishedPost {
    PublishedPost {
        post_type: PostType::Reel,
        video_id: video_id.into(),
        link: format!("https://www.facebook.com/reel/{video_id}"),
        published_at: SystemTime::UNIX_EPOCH + Duration::from_millis(1_766_000_000_123),
        scheduled: false,
    }
}

#[test]
fn the_chosen_page_and_the_post_survive_a_reopen_but_upload_progress_does_not() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("vidpipe.sqlite3");
    let mut job = Job::new(JobId(1), VideoRef::VideoId("1".into()), "https://t/1");
    SqliteStore::open(&path)
        .unwrap()
        .append_jobs(&[job.clone()])
        .unwrap();
    job.stage = Stage::Publish;
    job.status = JobStatus::Published;
    job.page = Some(PageId("42".into()));
    job.post = Some(post("900"));
    job.upload = Some(UploadProgress { sent: 1, total: 2 });
    SqliteStore::open(&path).unwrap().update_job(&job).unwrap();

    let saved = SqliteStore::open(&path).unwrap().load_queue().unwrap();

    assert_eq!(
        saved,
        vec![Job {
            upload: None,
            ..job
        }]
    );
}

#[test]
fn history_entries_are_restored_oldest_first() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("vidpipe.sqlite3");
    let entry = |job: u64, video_id: &str| HistoryEntry {
        job: JobId(job),
        video_id: format!("tiktok-{job}"),
        source_url: format!("https://www.tiktok.com/@a/video/{job}"),
        page: PageId("42".into()),
        page_name: "Cats".into(),
        post: post(video_id),
    };
    let mut store = SqliteStore::open(&path).unwrap();
    assert_eq!(store.load_history().unwrap(), vec![]);
    store.append_history(&entry(2, "900")).unwrap();
    store.append_history(&entry(1, "901")).unwrap();

    let history = SqliteStore::open(&path).unwrap().load_history().unwrap();

    assert_eq!(history, vec![entry(2, "900"), entry(1, "901")]);
}

#[test]
fn history_keeps_whether_a_job_was_posted_as_a_reel_or_a_page_video() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("vidpipe.sqlite3");
    let entry = |job: u64, post_type: PostType| HistoryEntry {
        job: JobId(job),
        video_id: format!("tiktok-{job}"),
        source_url: format!("https://www.tiktok.com/@a/video/{job}"),
        page: PageId("42".into()),
        page_name: "Cats".into(),
        post: PublishedPost {
            post_type,
            ..post(&format!("90{job}"))
        },
    };
    let mut store = SqliteStore::open(&path).unwrap();
    store.append_history(&entry(1, PostType::Reel)).unwrap();
    store
        .append_history(&entry(2, PostType::PageVideo))
        .unwrap();

    let history = SqliteStore::open(&path).unwrap().load_history().unwrap();

    assert_eq!(
        history,
        vec![entry(1, PostType::Reel), entry(2, PostType::PageVideo)]
    );
}

#[test]
fn a_scheduled_time_and_a_scheduled_post_survive_a_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("vidpipe.sqlite3");
    let mut job = Job::new(JobId(1), VideoRef::VideoId("1".into()), "https://t/1");
    SqliteStore::open(&path)
        .unwrap()
        .append_jobs(&[job.clone()])
        .unwrap();
    job.publish_at = Some(SystemTime::UNIX_EPOCH + Duration::from_millis(1_766_100_000_000));
    job.post = Some(PublishedPost {
        scheduled: true,
        ..post("900")
    });
    SqliteStore::open(&path).unwrap().update_job(&job).unwrap();
    let entry = HistoryEntry {
        job: JobId(1),
        video_id: "1".into(),
        source_url: "https://t/1".into(),
        page: PageId("42".into()),
        page_name: "Cats".into(),
        post: job.post.clone().unwrap(),
    };
    SqliteStore::open(&path)
        .unwrap()
        .append_history(&entry)
        .unwrap();

    let mut reopened = SqliteStore::open(&path).unwrap();

    assert_eq!(reopened.load_queue().unwrap(), vec![job]);
    assert_eq!(reopened.load_history().unwrap(), vec![entry]);
}

#[test]
fn an_upload_not_yet_posted_survives_a_reopen_until_it_is_cleared() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("vidpipe.sqlite3");
    let reel = Job::new(JobId(1), VideoRef::VideoId("1".into()), "https://t/1");
    let video = Job::new(JobId(2), VideoRef::VideoId("2".into()), "https://t/2");
    let mut store = SqliteStore::open(&path).unwrap();
    store.append_jobs(&[reel.clone(), video.clone()]).unwrap();
    let mut reel = Job {
        stage: Stage::Publish,
        status: JobStatus::Running,
        uploaded: Some(Uploaded::Reel(UploadSession {
            video_id: "900".into(),
            upload_url: "https://rupload.facebook.com/video-upload/v27.0/900".into(),
        })),
        ..reel
    };
    let video = Job {
        uploaded: Some(Uploaded::PageVideo {
            file_handle: "4:aGFuZGxl".into(),
        }),
        ..video
    };
    store.update_job(&reel).unwrap();
    store.update_job(&video).unwrap();

    let saved = SqliteStore::open(&path).unwrap().load_queue().unwrap();
    assert_eq!(saved, vec![reel.clone(), video]);

    reel.uploaded = None;
    store.update_job(&reel).unwrap();
    let saved = SqliteStore::open(&path).unwrap().load_queue().unwrap();
    assert_eq!(saved[0].uploaded, None);
}
