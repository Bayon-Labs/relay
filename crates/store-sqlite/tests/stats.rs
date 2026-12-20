//! Contract tests for the SQLite Store's recorded Stats events.

use std::time::{Duration, SystemTime};

use vidpipe_core::{FailureCategory, JobId, PostType, StatsEvent, StatsEventKind, Store};
use vidpipe_store_sqlite::SqliteStore;

fn at(secs: u64) -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_millis(1_800_000_000_000 + secs * 1_000)
}

#[test]
fn every_kind_of_stats_event_is_restored_in_order_after_reopening() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("vidpipe.sqlite3");
    let mut kinds = vec![
        StatsEventKind::Fetched {
            job: JobId(1),
            download: Duration::from_millis(12_345),
        },
        StatsEventKind::Published {
            job: JobId(1),
            post_type: PostType::Reel,
            upload: Duration::from_millis(67_890),
        },
        StatsEventKind::Published {
            job: JobId(2),
            post_type: PostType::PageVideo,
            upload: Duration::from_secs(3),
        },
        StatsEventKind::Scheduled { job: JobId(3) },
        StatsEventKind::LibraryMeasured {
            bytes: 12_000_000_000,
        },
    ];
    kinds.extend(FailureCategory::ALL.map(|category| StatsEventKind::Failed {
        job: JobId(4),
        category,
    }));
    let events: Vec<StatsEvent> = kinds
        .into_iter()
        .enumerate()
        .map(|(i, kind)| StatsEvent {
            at: at(i as u64),
            kind,
        })
        .collect();

    let mut store = SqliteStore::open(&path).unwrap();
    assert_eq!(store.load_stats_events().unwrap(), vec![]);
    for event in &events {
        store.append_stats_event(event).unwrap();
    }
    drop(store);

    let mut reopened = SqliteStore::open(&path).unwrap();
    assert_eq!(reopened.load_stats_events().unwrap(), events);
}
