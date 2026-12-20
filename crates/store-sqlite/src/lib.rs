//! SQLite adapter for the vidpipe core's [`Store`] port.
//!
//! One database file in the app's support directory. The schema is versioned
//! with SQLite's `user_version`; add a step to [`MIGRATIONS`] to change it.

use std::path::Path;

use rusqlite::{Connection, OptionalExtension as _, params};
use vidpipe_core::{
    FacebookAccount, FacebookRecord, Job, JobId, JobStatus, Page, PageAvailability, PageId, Stage,
    Store, StoreError, VideoRef,
};

/// Schema migrations, applied in order. Index + 1 is the `user_version`.
const MIGRATIONS: &[&str] = &[
    "CREATE TABLE jobs (
        id         INTEGER PRIMARY KEY,
        position   INTEGER NOT NULL,
        video_kind TEXT    NOT NULL,
        video      TEXT    NOT NULL,
        source_url TEXT    NOT NULL,
        stage      TEXT    NOT NULL,
        status     TEXT    NOT NULL
    );",
    // The Facebook connection. Nothing secret: tokens live in the Keychain.
    "CREATE TABLE facebook_account (
        singleton  INTEGER PRIMARY KEY CHECK (singleton = 1),
        account_id TEXT    NOT NULL,
        name       TEXT    NOT NULL,
        default_page TEXT
    );
    CREATE TABLE pages (
        position     INTEGER PRIMARY KEY,
        page_id      TEXT    NOT NULL UNIQUE,
        name         TEXT    NOT NULL,
        availability TEXT    NOT NULL
    );",
];

pub struct SqliteStore {
    conn: Connection,
}

impl SqliteStore {
    /// Opens or creates the database at `path` and brings its schema up to date.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, StoreError> {
        let mut conn = Connection::open(path).map_err(raw)?;
        migrate(&mut conn)?;
        Ok(Self { conn })
    }
}

fn migrate(conn: &mut Connection) -> Result<(), StoreError> {
    let version: usize = conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .map_err(raw)?;
    for (index, sql) in MIGRATIONS.iter().enumerate().skip(version) {
        let tx = conn.transaction().map_err(raw)?;
        tx.execute_batch(sql).map_err(raw)?;
        tx.pragma_update(None, "user_version", index + 1)
            .map_err(raw)?;
        tx.commit().map_err(raw)?;
    }
    Ok(())
}

impl Store for SqliteStore {
    fn load_queue(&mut self) -> Result<Vec<Job>, StoreError> {
        let mut statement = self
            .conn
            .prepare(
                "SELECT id, video_kind, video, source_url, stage, status
                 FROM jobs ORDER BY position",
            )
            .map_err(raw)?;
        let rows = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, String>(5)?,
                ))
            })
            .map_err(raw)?;
        rows.map(|row| {
            let (id, video_kind, video, source_url, stage, status) = row.map_err(raw)?;
            Ok(Job {
                id: JobId(id as u64),
                video: video_from_columns(&video_kind, video)?,
                source_url,
                stage: stage_from_column(&stage)?,
                status: status_from_column(&status)?,
            })
        })
        .collect()
    }

    fn append_jobs(&mut self, jobs: &[Job]) -> Result<(), StoreError> {
        let tx = self.conn.transaction().map_err(raw)?;
        {
            let mut position: i64 = tx
                .query_row("SELECT COALESCE(MAX(position), 0) FROM jobs", [], |row| {
                    row.get(0)
                })
                .map_err(raw)?;
            let mut insert = tx
                .prepare(
                    "INSERT INTO jobs (id, position, video_kind, video, source_url, stage, status)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                )
                .map_err(raw)?;
            for job in jobs {
                position += 1;
                let (video_kind, video) = video_to_columns(&job.video);
                insert
                    .execute(params![
                        job.id.0 as i64,
                        position,
                        video_kind,
                        video,
                        job.source_url,
                        stage_to_column(job.stage),
                        status_to_column(job.status),
                    ])
                    .map_err(raw)?;
            }
        }
        tx.commit().map_err(raw)
    }

    fn load_facebook(&mut self) -> Result<FacebookRecord, StoreError> {
        let account = self
            .conn
            .query_row(
                "SELECT account_id, name, default_page FROM facebook_account",
                [],
                |row| {
                    Ok((
                        FacebookAccount {
                            id: row.get(0)?,
                            name: row.get(1)?,
                        },
                        row.get::<_, Option<String>>(2)?,
                    ))
                },
            )
            .optional()
            .map_err(raw)?;
        let mut statement = self
            .conn
            .prepare("SELECT page_id, name, availability FROM pages ORDER BY position")
            .map_err(raw)?;
        let pages = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })
            .map_err(raw)?
            .map(|row| {
                let (id, name, availability) = row.map_err(raw)?;
                Ok(Page {
                    id: PageId(id),
                    name,
                    availability: availability_from_column(&availability)?,
                })
            })
            .collect::<Result<Vec<_>, StoreError>>()?;
        let (account, default_page) = match account {
            Some((account, default_page)) => (Some(account), default_page.map(PageId)),
            None => (None, None),
        };
        Ok(FacebookRecord {
            account,
            pages,
            default_page,
        })
    }

    fn save_facebook(&mut self, record: &FacebookRecord) -> Result<(), StoreError> {
        let tx = self.conn.transaction().map_err(raw)?;
        tx.execute_batch("DELETE FROM facebook_account; DELETE FROM pages;")
            .map_err(raw)?;
        if let Some(account) = &record.account {
            tx.execute(
                "INSERT INTO facebook_account (singleton, account_id, name, default_page)
                 VALUES (1, ?1, ?2, ?3)",
                params![
                    account.id,
                    account.name,
                    record.default_page.as_ref().map(|p| &p.0)
                ],
            )
            .map_err(raw)?;
        }
        {
            let mut insert = tx
                .prepare(
                    "INSERT INTO pages (position, page_id, name, availability)
                     VALUES (?1, ?2, ?3, ?4)",
                )
                .map_err(raw)?;
            for (position, page) in record.pages.iter().enumerate() {
                insert
                    .execute(params![
                        position as i64 + 1,
                        page.id.0,
                        page.name,
                        availability_to_column(page.availability),
                    ])
                    .map_err(raw)?;
            }
        }
        tx.commit().map_err(raw)
    }
}

fn raw(error: rusqlite::Error) -> StoreError {
    StoreError::new(error.to_string())
}

fn corrupt(column: &str, value: &str) -> StoreError {
    StoreError::new(format!("unexpected value {value:?} in jobs.{column}"))
}

fn video_to_columns(video: &VideoRef) -> (&'static str, &str) {
    match video {
        VideoRef::VideoId(id) => ("video_id", id),
        VideoRef::ShortLink(code) => ("short_link", code),
    }
}

fn video_from_columns(kind: &str, value: String) -> Result<VideoRef, StoreError> {
    match kind {
        "video_id" => Ok(VideoRef::VideoId(value)),
        "short_link" => Ok(VideoRef::ShortLink(value)),
        other => Err(corrupt("video_kind", other)),
    }
}

fn stage_to_column(stage: Stage) -> &'static str {
    match stage {
        Stage::Fetch => "fetch",
    }
}

fn stage_from_column(value: &str) -> Result<Stage, StoreError> {
    match value {
        "fetch" => Ok(Stage::Fetch),
        other => Err(corrupt("stage", other)),
    }
}

fn status_to_column(status: JobStatus) -> &'static str {
    match status {
        JobStatus::Waiting => "waiting",
    }
}

fn status_from_column(value: &str) -> Result<JobStatus, StoreError> {
    match value {
        "waiting" => Ok(JobStatus::Waiting),
        other => Err(corrupt("status", other)),
    }
}

fn availability_to_column(availability: PageAvailability) -> &'static str {
    match availability {
        PageAvailability::Available => "available",
        PageAvailability::NoContentRole => "no_content_role",
        PageAvailability::NoPageToken => "no_page_token",
    }
}

fn availability_from_column(value: &str) -> Result<PageAvailability, StoreError> {
    match value {
        "available" => Ok(PageAvailability::Available),
        "no_content_role" => Ok(PageAvailability::NoContentRole),
        "no_page_token" => Ok(PageAvailability::NoPageToken),
        other => Err(StoreError::new(format!(
            "unexpected value {other:?} in pages.availability"
        ))),
    }
}
