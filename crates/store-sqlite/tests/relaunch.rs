//! The pipeline core on the real SQLite Store: the Queue survives a relaunch.

use vidpipe_core::{Command, Pipeline};
use vidpipe_store_sqlite::SqliteStore;

#[test]
fn the_queue_is_restored_after_a_relaunch() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("vidpipe.sqlite3");

    let before = {
        let mut pipeline = Pipeline::open(SqliteStore::open(&path).unwrap()).unwrap();
        pipeline.execute(Command::AddLinks {
            text: "https://www.tiktok.com/@a/video/1\nhttps://vm.tiktok.com/ZMtwo/".into(),
        });
        pipeline.read_model().queue.clone()
    };
    let after = Pipeline::open(SqliteStore::open(&path).unwrap()).unwrap();

    assert_eq!(before.len(), 2);
    assert_eq!(after.read_model().queue, before);
}
