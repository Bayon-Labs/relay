//! Contract tests for the SQLite Store's Facebook record: what the pipeline
//! core relies on to restore the connection after a relaunch.

use vidpipe_core::{FacebookAccount, FacebookRecord, Page, PageAvailability, PageId, Store};
use vidpipe_store_sqlite::SqliteStore;

fn page(id: &str, name: &str, availability: PageAvailability) -> Page {
    Page {
        id: PageId(id.into()),
        name: name.into(),
        availability,
    }
}

fn record() -> FacebookRecord {
    FacebookRecord {
        account: Some(FacebookAccount {
            id: "10001".into(),
            name: "Sokha Owner".into(),
        }),
        pages: vec![
            page("202", "Funny Clips KH", PageAvailability::Available),
            page("201", "Khmer Drama Daily", PageAvailability::Available),
            page("203", "Cousin's Shop", PageAvailability::NoContentRole),
            page("204", "Old Page", PageAvailability::NoPageToken),
        ],
        default_page: Some(PageId("201".into())),
    }
}

#[test]
fn a_new_database_has_no_facebook_connection() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = SqliteStore::open(dir.path().join("vidpipe.sqlite3")).unwrap();

    assert_eq!(store.load_facebook().unwrap(), FacebookRecord::default());
}

#[test]
fn the_facebook_connection_is_restored_in_page_order_after_reopening() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("vidpipe.sqlite3");
    SqliteStore::open(&path)
        .unwrap()
        .save_facebook(&record())
        .unwrap();

    let mut reopened = SqliteStore::open(&path).unwrap();

    assert_eq!(reopened.load_facebook().unwrap(), record());
}

#[test]
fn saving_replaces_the_whole_record() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = SqliteStore::open(dir.path().join("vidpipe.sqlite3")).unwrap();
    store.save_facebook(&record()).unwrap();
    let smaller = FacebookRecord {
        account: record().account,
        pages: vec![page("205", "New Page", PageAvailability::Available)],
        default_page: None,
    };

    store.save_facebook(&smaller).unwrap();
    assert_eq!(store.load_facebook().unwrap(), smaller);

    store.save_facebook(&FacebookRecord::default()).unwrap();
    assert_eq!(store.load_facebook().unwrap(), FacebookRecord::default());
}

#[test]
fn a_database_from_before_facebook_keeps_its_queue_and_gains_an_empty_connection() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("vidpipe.sqlite3");
    {
        // The schema as #2 shipped it: user_version 1, jobs only.
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute_batch(
            "CREATE TABLE jobs (
                id INTEGER PRIMARY KEY, position INTEGER NOT NULL,
                video_kind TEXT NOT NULL, video TEXT NOT NULL, source_url TEXT NOT NULL,
                stage TEXT NOT NULL, status TEXT NOT NULL);
             INSERT INTO jobs VALUES (1, 1, 'video_id', '1', 'https://www.tiktok.com/@a/video/1',
                'fetch', 'waiting');
             PRAGMA user_version = 1;",
        )
        .unwrap();
    }

    let mut store = SqliteStore::open(&path).unwrap();

    assert_eq!(store.load_queue().unwrap().len(), 1);
    assert_eq!(store.load_facebook().unwrap(), FacebookRecord::default());
}
