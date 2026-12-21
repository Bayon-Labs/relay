//! Contract tests for the SQLite Store: Queue order, removed Jobs and the
//! Owner's settings survive a reopen.

use vidpipe_core::{Job, JobId, JobStatus, Settings, Store, VideoRef};
use vidpipe_store_sqlite::SqliteStore;

fn jobs() -> Vec<Job> {
    (1..=3)
        .map(|id| {
            Job::new(
                JobId(id),
                VideoRef::VideoId(format!("{id}{id}{id}")),
                format!("https://www.tiktok.com/@owner/video/{id}{id}{id}"),
            )
        })
        .collect()
}

fn ids(store: &mut SqliteStore) -> Vec<JobId> {
    store.load_queue().unwrap().iter().map(|j| j.id).collect()
}

#[test]
fn a_saved_queue_order_is_restored_after_reopening_and_new_jobs_go_last() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("vidpipe.sqlite3");
    let mut store = SqliteStore::open(&path).unwrap();
    store.append_jobs(&jobs()).unwrap();

    store
        .save_queue_order(&[JobId(3), JobId(1), JobId(2)])
        .unwrap();
    let late = Job::new(JobId(4), VideoRef::VideoId("444".into()), "https://x/444");
    store.append_jobs(&[late]).unwrap();

    let mut reopened = SqliteStore::open(&path).unwrap();
    assert_eq!(
        ids(&mut reopened),
        vec![JobId(3), JobId(1), JobId(2), JobId(4)]
    );
}

#[test]
fn a_removed_job_is_gone_after_reopening() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("vidpipe.sqlite3");
    let mut store = SqliteStore::open(&path).unwrap();
    store.append_jobs(&jobs()).unwrap();

    store.remove_job(JobId(2)).unwrap();

    assert_eq!(
        ids(&mut SqliteStore::open(&path).unwrap()),
        vec![JobId(1), JobId(3)]
    );
}

#[test]
fn a_cancelled_job_stays_cancelled_after_reopening() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("vidpipe.sqlite3");
    let mut store = SqliteStore::open(&path).unwrap();
    let mut queue = jobs();
    store.append_jobs(&queue).unwrap();

    queue[0].status = JobStatus::Cancelled;
    store.update_job(&queue[0]).unwrap();

    let reopened = SqliteStore::open(&path).unwrap().load_queue().unwrap();
    assert_eq!(reopened[0].status, JobStatus::Cancelled);
}

#[test]
fn settings_are_none_until_saved_then_restored_after_reopening() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("vidpipe.sqlite3");
    let mut store = SqliteStore::open(&path).unwrap();
    assert_eq!(store.load_settings().unwrap(), None);

    let settings = Settings {
        channel: Some("owner".into()),
        notifications: false,
        transforms_off: vec!["Translate".into(), "Hashtags".into()],
        instructions: [(
            "Hashtags".to_owned(),
            "Always include #ខ្មែរ\nNo emoji".to_owned(),
        )]
        .into(),
    };
    store.save_settings(&settings).unwrap();
    store
        .save_settings(&Settings {
            channel: None,
            ..settings.clone()
        })
        .unwrap();

    let mut reopened = SqliteStore::open(&path).unwrap();
    assert_eq!(
        reopened.load_settings().unwrap(),
        Some(Settings {
            channel: None,
            notifications: false,
            transforms_off: vec!["Translate".into(), "Hashtags".into()],
            instructions: [(
                "Hashtags".to_owned(),
                "Always include #ខ្មែរ\nNo emoji".to_owned()
            )]
            .into(),
        })
    );
}
