//! SQLite adapter for the vidpipe core's [`Store`] port.
//!
//! One database file in the app's support directory. The schema is versioned
//! with SQLite's `user_version`; add a step to [`MIGRATIONS`] to change it.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use rusqlite::{Connection, OptionalExtension as _, Row, params};
use vidpipe_core::FailureCategory;
use vidpipe_core::{
    FacebookAccount, FacebookRecord, Failure, FailureKind, HistoryEntry, Job, JobId, JobStatus,
    Language, LibrarySettings, Page, PageAvailability, PageId, PostType, PublishedPost, Settings,
    Stage, StatsEvent, StatsEventKind, Store, StoreError, UploadSession, Uploaded, VideoInfo,
    VideoRef,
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
    // 3, Fetch (#4): what Fetch found (all NULL until then), and the last failure.
    "ALTER TABLE jobs ADD COLUMN info_video_id    TEXT;
     ALTER TABLE jobs ADD COLUMN info_author      TEXT;
     ALTER TABLE jobs ADD COLUMN info_description TEXT;
     ALTER TABLE jobs ADD COLUMN info_duration_ms INTEGER;
     ALTER TABLE jobs ADD COLUMN info_width       INTEGER;
     ALTER TABLE jobs ADD COLUMN info_height      INTEGER;
     ALTER TABLE jobs ADD COLUMN info_size        INTEGER;
     ALTER TABLE jobs ADD COLUMN info_language    TEXT;
     ALTER TABLE jobs ADD COLUMN info_file        TEXT;
     ALTER TABLE jobs ADD COLUMN info_poster      TEXT;
     ALTER TABLE jobs ADD COLUMN failure_title    TEXT;
     ALTER TABLE jobs ADD COLUMN failure_cause    TEXT;
     ALTER TABLE jobs ADD COLUMN failure_action   TEXT;
     ALTER TABLE jobs ADD COLUMN failure_details  TEXT;",
    // 4, Publish (#7): the Page chosen at Review, the post once published,
    // and History. Times are milliseconds since the Unix epoch.
    "ALTER TABLE jobs ADD COLUMN page_id           TEXT;
     ALTER TABLE jobs ADD COLUMN post_type         TEXT;
     ALTER TABLE jobs ADD COLUMN post_video_id     TEXT;
     ALTER TABLE jobs ADD COLUMN post_link         TEXT;
     ALTER TABLE jobs ADD COLUMN post_published_ms INTEGER;
     CREATE TABLE history (
        id            INTEGER PRIMARY KEY AUTOINCREMENT,
        job_id        INTEGER NOT NULL,
        video_id      TEXT    NOT NULL,
        source_url    TEXT    NOT NULL,
        page_id       TEXT    NOT NULL,
        page_name     TEXT    NOT NULL,
        post_type     TEXT    NOT NULL,
        post_video_id TEXT    NOT NULL,
        post_link     TEXT    NOT NULL,
        published_ms  INTEGER NOT NULL
     );",
    // 5, Library size cap (#12): the Library folder and its cap in bytes.
    "CREATE TABLE library (
        id        INTEGER PRIMARY KEY CHECK (id = 1),
        folder    TEXT    NOT NULL,
        cap_bytes INTEGER NOT NULL
     );",
    // 6, Scheduled publishing (#9): the time chosen at Review, and whether
    // a post is held by Facebook until its published time.
    "ALTER TABLE jobs ADD COLUMN publish_at_ms  INTEGER;
     ALTER TABLE jobs ADD COLUMN post_scheduled INTEGER NOT NULL DEFAULT 0;
     ALTER TABLE history ADD COLUMN scheduled   INTEGER NOT NULL DEFAULT 0;",
    // 7, Stats (#13): what happened in the pipeline, for the Stats view.
    // `kind` says which other columns are set; durations are milliseconds.
    "CREATE TABLE stats_events (
        id          INTEGER PRIMARY KEY AUTOINCREMENT,
        at_ms       INTEGER NOT NULL,
        kind        TEXT    NOT NULL,
        job_id      INTEGER,
        post_type   TEXT,
        duration_ms INTEGER,
        category    TEXT,
        bytes       INTEGER
     );",
    // 8, Crash-safe uploads (#10): a video uploaded and not yet posted:
    // `reel` (video ID, upload URL) or `page_video` (file handle).
    "ALTER TABLE jobs ADD COLUMN uploaded_kind TEXT;
     ALTER TABLE jobs ADD COLUMN uploaded_id   TEXT;
     ALTER TABLE jobs ADD COLUMN uploaded_url  TEXT;",
    // 9, Queue controls (#14): the Owner's Channel handle and whether
    // notifications are on.
    "CREATE TABLE settings (
        id            INTEGER PRIMARY KEY CHECK (id = 1),
        channel       TEXT,
        notifications INTEGER NOT NULL
     );",
    // 10, Code review: the failure's category (`FailureKind::code`), so
    // banners and waiting Jobs don't depend on the failure's wording.
    "ALTER TABLE jobs ADD COLUMN failure_kind TEXT;",
    // 11, Translate & Hashtags (#20, #21): the Description as fetched, once a
    // Transform changes it, and the Transforms turned off, one name per line.
    "ALTER TABLE jobs ADD COLUMN info_original_description TEXT;
     ALTER TABLE settings ADD COLUMN transforms_off TEXT NOT NULL DEFAULT '';",
    // 12, Instructions: the Owner's standing guidance for each Transform.
    "CREATE TABLE transform_instructions (
        name         TEXT PRIMARY KEY,
        instructions TEXT NOT NULL
     );",
];

const JOB_COLUMNS: &str = "id, video_kind, video, source_url, stage, status,
    info_video_id, info_author, info_description, info_duration_ms, info_width, info_height,
    info_size, info_language, info_file, info_poster,
    failure_title, failure_cause, failure_action, failure_details,
    page_id, post_type, post_video_id, post_link, post_published_ms,
    publish_at_ms, post_scheduled, uploaded_kind, uploaded_id, uploaded_url, failure_kind,
    info_original_description";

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
            .prepare(&format!("SELECT {JOB_COLUMNS} FROM jobs ORDER BY position"))
            .map_err(raw)?;
        let rows = statement.query_map([], SavedJob::read).map_err(raw)?;
        rows.map(|row| row.map_err(raw)?.into_job()).collect()
    }

    fn load_history(&mut self) -> Result<Vec<HistoryEntry>, StoreError> {
        let mut statement = self
            .conn
            .prepare(
                "SELECT job_id, video_id, source_url, page_id, page_name, post_type,
                        post_video_id, post_link, published_ms, scheduled
                 FROM history ORDER BY id",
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
                    row.get::<_, String>(6)?,
                    row.get::<_, String>(7)?,
                    row.get::<_, i64>(8)?,
                    row.get::<_, bool>(9)?,
                ))
            })
            .map_err(raw)?;
        rows.map(|row| {
            let (
                job,
                video_id,
                source_url,
                page,
                page_name,
                post_type,
                post_video_id,
                link,
                ms,
                scheduled,
            ) = row.map_err(raw)?;
            Ok(HistoryEntry {
                job: JobId(job as u64),
                video_id,
                source_url,
                page: PageId(page),
                page_name,
                post: PublishedPost {
                    post_type: post_type_from_column(&post_type)?,
                    video_id: post_video_id,
                    link,
                    published_at: time_from_column(ms),
                    scheduled,
                },
            })
        })
        .collect()
    }

    fn append_history(&mut self, entry: &HistoryEntry) -> Result<(), StoreError> {
        self.conn
            .execute(
                "INSERT INTO history (job_id, video_id, source_url, page_id, page_name,
                    post_type, post_video_id, post_link, published_ms, scheduled)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![
                    entry.job.0 as i64,
                    entry.video_id,
                    entry.source_url,
                    entry.page.0,
                    entry.page_name,
                    post_type_to_column(entry.post.post_type),
                    entry.post.video_id,
                    entry.post.link,
                    time_to_column(entry.post.published_at),
                    entry.post.scheduled,
                ],
            )
            .map_err(raw)?;
        Ok(())
    }

    fn update_job(&mut self, job: &Job) -> Result<(), StoreError> {
        let (video_kind, video) = video_to_columns(&job.video);
        let info = job.info.as_ref();
        let failure = job.failure.as_ref();
        let (uploaded_kind, uploaded_id, uploaded_url) = match &job.uploaded {
            None => (None, None, None),
            Some(Uploaded::Reel(session)) => (
                Some("reel"),
                Some(session.video_id.as_str()),
                Some(session.upload_url.as_str()),
            ),
            Some(Uploaded::PageVideo { file_handle }) => {
                (Some("page_video"), Some(file_handle.as_str()), None)
            }
        };
        let changed = self
            .conn
            .execute(
                "UPDATE jobs SET video_kind = ?2, video = ?3, stage = ?4, status = ?5,
                    info_video_id = ?6, info_author = ?7, info_description = ?8,
                    info_duration_ms = ?9, info_width = ?10, info_height = ?11, info_size = ?12,
                    info_language = ?13, info_file = ?14, info_poster = ?15,
                    failure_title = ?16, failure_cause = ?17, failure_action = ?18,
                    failure_details = ?19, page_id = ?20, post_type = ?21,
                    post_video_id = ?22, post_link = ?23, post_published_ms = ?24,
                    publish_at_ms = ?25, post_scheduled = ?26,
                    uploaded_kind = ?27, uploaded_id = ?28, uploaded_url = ?29,
                    failure_kind = ?30, info_original_description = ?31
                 WHERE id = ?1",
                params![
                    job.id.0 as i64,
                    video_kind,
                    video,
                    stage_to_column(job.stage),
                    status_to_column(job.status),
                    info.map(|i| &i.video_id),
                    info.map(|i| &i.author),
                    info.map(|i| &i.description),
                    info.map(|i| i.duration.as_millis() as i64),
                    info.map(|i| i.width),
                    info.map(|i| i.height),
                    info.map(|i| i.size as i64),
                    info.map(|i| language_to_column(i.language)),
                    info.map(|i| i.file.to_string_lossy().into_owned()),
                    info.and_then(|i| i.poster.as_ref())
                        .map(|p| p.to_string_lossy().into_owned()),
                    failure.map(|f| &f.title),
                    failure.map(|f| &f.cause),
                    failure.map(|f| &f.action),
                    failure.map(|f| &f.details),
                    job.page.as_ref().map(|p| &p.0),
                    job.post.as_ref().map(|p| post_type_to_column(p.post_type)),
                    job.post.as_ref().map(|p| &p.video_id),
                    job.post.as_ref().map(|p| &p.link),
                    job.post.as_ref().map(|p| time_to_column(p.published_at)),
                    job.publish_at.map(time_to_column),
                    job.post.as_ref().is_some_and(|p| p.scheduled),
                    uploaded_kind,
                    uploaded_id,
                    uploaded_url,
                    failure.map(|f| f.kind.code()),
                    info.and_then(|i| i.original_description.as_ref()),
                ],
            )
            .map_err(raw)?;
        if changed == 0 {
            return Err(StoreError::new(format!(
                "no saved job with id {}",
                job.id.0
            )));
        }
        Ok(())
    }

    fn save_queue_order(&mut self, order: &[JobId]) -> Result<(), StoreError> {
        let tx = self.conn.transaction().map_err(raw)?;
        {
            let mut update = tx
                .prepare("UPDATE jobs SET position = ?2 WHERE id = ?1")
                .map_err(raw)?;
            for (position, id) in order.iter().enumerate() {
                let changed = update
                    .execute(params![id.0 as i64, position as i64 + 1])
                    .map_err(raw)?;
                if changed != 1 {
                    return Err(StoreError::new(format!("no saved job {}", id.0)));
                }
            }
        }
        tx.commit().map_err(raw)
    }

    fn remove_job(&mut self, id: JobId) -> Result<(), StoreError> {
        self.conn
            .execute("DELETE FROM jobs WHERE id = ?1", params![id.0 as i64])
            .map_err(raw)?;
        Ok(())
    }

    fn load_settings(&mut self) -> Result<Option<Settings>, StoreError> {
        let mut select = self
            .conn
            .prepare("SELECT name, instructions FROM transform_instructions")
            .map_err(raw)?;
        let instructions = select
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .map_err(raw)?
            .collect::<Result<_, _>>()
            .map_err(raw)?;
        drop(select);
        self.conn
            .query_row(
                "SELECT channel, notifications, transforms_off FROM settings",
                [],
                |row| {
                    Ok(Settings {
                        channel: row.get(0)?,
                        notifications: row.get::<_, i64>(1)? != 0,
                        transforms_off: row
                            .get::<_, String>(2)?
                            .lines()
                            .map(str::to_owned)
                            .collect(),
                        instructions,
                    })
                },
            )
            .optional()
            .map_err(raw)
    }

    fn save_settings(&mut self, settings: &Settings) -> Result<(), StoreError> {
        let tx = self.conn.transaction().map_err(raw)?;
        tx.execute("DELETE FROM transform_instructions", [])
            .map_err(raw)?;
        for (name, text) in &settings.instructions {
            tx.execute(
                "INSERT INTO transform_instructions (name, instructions) VALUES (?1, ?2)",
                params![name, text],
            )
            .map_err(raw)?;
        }
        tx.execute(
            "INSERT INTO settings (id, channel, notifications, transforms_off)
                 VALUES (1, ?1, ?2, ?3)
                 ON CONFLICT (id) DO UPDATE
                 SET channel = ?1, notifications = ?2, transforms_off = ?3",
            params![
                settings.channel,
                i64::from(settings.notifications),
                settings.transforms_off.join("\n")
            ],
        )
        .map_err(raw)?;
        tx.commit().map_err(raw)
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

    fn load_stats_events(&mut self) -> Result<Vec<StatsEvent>, StoreError> {
        let mut statement = self
            .conn
            .prepare(
                "SELECT at_ms, kind, job_id, post_type, duration_ms, category, bytes
                 FROM stats_events ORDER BY id",
            )
            .map_err(raw)?;
        let rows = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<i64>>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, Option<i64>>(4)?,
                    row.get::<_, Option<String>>(5)?,
                    row.get::<_, Option<i64>>(6)?,
                ))
            })
            .map_err(raw)?;
        rows.map(|row| {
            let (at, kind, job, post_type, duration, category, bytes) = row.map_err(raw)?;
            let job = JobId(job.unwrap_or(0) as u64);
            let duration = Duration::from_millis(duration.unwrap_or(0).max(0) as u64);
            let kind = match kind.as_str() {
                "fetched" => StatsEventKind::Fetched {
                    job,
                    download: duration,
                },
                "published" => StatsEventKind::Published {
                    job,
                    post_type: post_type_from_column(post_type.as_deref().unwrap_or(""))?,
                    upload: duration,
                },
                "scheduled" => StatsEventKind::Scheduled { job },
                "failed" => {
                    let code = category.unwrap_or_default();
                    StatsEventKind::Failed {
                        job,
                        category: FailureCategory::from_code(&code)
                            .ok_or_else(|| corrupt("category", &code))?,
                    }
                }
                "library_measured" => StatsEventKind::LibraryMeasured {
                    bytes: bytes.unwrap_or(0).max(0) as u64,
                },
                other => return Err(corrupt("kind", other)),
            };
            Ok(StatsEvent {
                at: time_from_column(at),
                kind,
            })
        })
        .collect()
    }

    fn append_stats_event(&mut self, event: &StatsEvent) -> Result<(), StoreError> {
        let millis = |d: Duration| d.as_millis().min(i64::MAX as u128) as i64;
        let (kind, job, post_type, duration, category, bytes) = match &event.kind {
            StatsEventKind::Fetched { job, download } => (
                "fetched",
                Some(job),
                None,
                Some(millis(*download)),
                None,
                None,
            ),
            StatsEventKind::Published {
                job,
                post_type,
                upload,
            } => (
                "published",
                Some(job),
                Some(post_type_to_column(*post_type)),
                Some(millis(*upload)),
                None,
                None,
            ),
            StatsEventKind::Scheduled { job } => ("scheduled", Some(job), None, None, None, None),
            StatsEventKind::Failed { job, category } => {
                ("failed", Some(job), None, None, Some(category.code()), None)
            }
            StatsEventKind::LibraryMeasured { bytes } => (
                "library_measured",
                None,
                None,
                None,
                None,
                Some((*bytes).min(i64::MAX as u64) as i64),
            ),
        };
        self.conn
            .execute(
                "INSERT INTO stats_events (at_ms, kind, job_id, post_type, duration_ms, category, bytes)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    time_to_column(event.at),
                    kind,
                    job.map(|j| j.0 as i64),
                    post_type,
                    duration,
                    category,
                    bytes,
                ],
            )
            .map_err(raw)?;
        Ok(())
    }

    fn load_library(&mut self) -> Result<Option<LibrarySettings>, StoreError> {
        self.conn
            .query_row("SELECT folder, cap_bytes FROM library", [], |row| {
                Ok(LibrarySettings {
                    folder: PathBuf::from(row.get::<_, String>(0)?),
                    cap: row.get::<_, i64>(1)? as u64,
                })
            })
            .optional()
            .map_err(raw)
    }

    fn save_library(&mut self, settings: &LibrarySettings) -> Result<(), StoreError> {
        self.conn
            .execute(
                "INSERT INTO library (id, folder, cap_bytes) VALUES (1, ?1, ?2)
                 ON CONFLICT (id) DO UPDATE SET folder = ?1, cap_bytes = ?2",
                params![
                    settings.folder.to_string_lossy(),
                    settings.cap.min(i64::MAX as u64) as i64
                ],
            )
            .map_err(raw)?;
        Ok(())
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

/// A row of `jobs`, as read.
struct SavedJob {
    id: i64,
    video_kind: String,
    video: String,
    source_url: String,
    stage: String,
    status: String,
    info_video_id: Option<String>,
    info_author: Option<String>,
    info_description: Option<String>,
    info_duration_ms: Option<i64>,
    info_width: Option<u32>,
    info_height: Option<u32>,
    info_size: Option<i64>,
    info_language: Option<String>,
    info_file: Option<String>,
    info_poster: Option<String>,
    failure_title: Option<String>,
    failure_cause: Option<String>,
    failure_action: Option<String>,
    failure_details: Option<String>,
    page_id: Option<String>,
    post_type: Option<String>,
    post_video_id: Option<String>,
    post_link: Option<String>,
    post_published_ms: Option<i64>,
    publish_at_ms: Option<i64>,
    post_scheduled: bool,
    uploaded_kind: Option<String>,
    uploaded_id: Option<String>,
    uploaded_url: Option<String>,
    failure_kind: Option<String>,
    info_original_description: Option<String>,
}

impl SavedJob {
    /// Reads a row selected with [`JOB_COLUMNS`].
    fn read(row: &Row) -> rusqlite::Result<Self> {
        Ok(Self {
            id: row.get(0)?,
            video_kind: row.get(1)?,
            video: row.get(2)?,
            source_url: row.get(3)?,
            stage: row.get(4)?,
            status: row.get(5)?,
            info_video_id: row.get(6)?,
            info_author: row.get(7)?,
            info_description: row.get(8)?,
            info_duration_ms: row.get(9)?,
            info_width: row.get(10)?,
            info_height: row.get(11)?,
            info_size: row.get(12)?,
            info_language: row.get(13)?,
            info_file: row.get(14)?,
            info_poster: row.get(15)?,
            failure_title: row.get(16)?,
            failure_cause: row.get(17)?,
            failure_action: row.get(18)?,
            failure_details: row.get(19)?,
            page_id: row.get(20)?,
            post_type: row.get(21)?,
            post_video_id: row.get(22)?,
            post_link: row.get(23)?,
            post_published_ms: row.get(24)?,
            publish_at_ms: row.get(25)?,
            post_scheduled: row.get(26)?,
            uploaded_kind: row.get(27)?,
            uploaded_id: row.get(28)?,
            uploaded_url: row.get(29)?,
            failure_kind: row.get(30)?,
            info_original_description: row.get(31)?,
        })
    }

    fn into_job(self) -> Result<Job, StoreError> {
        let info = match self.info_video_id {
            None => None,
            Some(video_id) => Some(VideoInfo {
                video_id,
                author: self.info_author.unwrap_or_default(),
                description: self.info_description.unwrap_or_default(),
                original_description: self.info_original_description,
                duration: Duration::from_millis(self.info_duration_ms.unwrap_or(0) as u64),
                width: self.info_width.unwrap_or(0),
                height: self.info_height.unwrap_or(0),
                size: self.info_size.unwrap_or(0) as u64,
                language: language_from_column(self.info_language.as_deref().unwrap_or(""))?,
                file: PathBuf::from(self.info_file.unwrap_or_default()),
                poster: self.info_poster.map(PathBuf::from),
            }),
        };
        let failure = self.failure_title.map(|title| Failure {
            title,
            cause: self.failure_cause.unwrap_or_default(),
            action: self.failure_action.unwrap_or_default(),
            kind: self
                .failure_kind
                .as_deref()
                .map_or(FailureKind::Other, FailureKind::from_code),
            details: self.failure_details.unwrap_or_default(),
        });
        let mut job = Job::new(
            JobId(self.id as u64),
            video_from_columns(&self.video_kind, self.video)?,
            self.source_url,
        );
        job.stage = stage_from_column(&self.stage)?;
        job.status = status_from_column(&self.status)?;
        job.info = info;
        job.failure = failure;
        job.page = self.page_id.map(PageId);
        job.publish_at = self.publish_at_ms.map(time_from_column);
        job.uploaded = match (self.uploaded_kind.as_deref(), self.uploaded_id) {
            (Some("reel"), Some(video_id)) => Some(Uploaded::Reel(UploadSession {
                video_id,
                upload_url: self.uploaded_url.unwrap_or_default(),
            })),
            (Some("page_video"), Some(file_handle)) => Some(Uploaded::PageVideo { file_handle }),
            (None, _) => None,
            (Some(other), _) => {
                return Err(StoreError::new(format!("unknown uploaded kind {other:?}")));
            }
        };
        job.post = match (self.post_type, self.post_link) {
            (Some(post_type), Some(link)) => Some(PublishedPost {
                post_type: post_type_from_column(&post_type)?,
                video_id: self.post_video_id.unwrap_or_default(),
                link,
                published_at: time_from_column(self.post_published_ms.unwrap_or(0)),
                scheduled: self.post_scheduled,
            }),
            _ => None,
        };
        Ok(job)
    }
}

fn stage_to_column(stage: Stage) -> String {
    match stage {
        Stage::Fetch => "fetch".to_owned(),
        Stage::Transform(index) => format!("transform:{index}"),
        Stage::Review => "review".to_owned(),
        Stage::Publish => "publish".to_owned(),
    }
}

fn stage_from_column(value: &str) -> Result<Stage, StoreError> {
    match value {
        "fetch" => Ok(Stage::Fetch),
        "review" => Ok(Stage::Review),
        "publish" => Ok(Stage::Publish),
        other => other
            .strip_prefix("transform:")
            .and_then(|index| index.parse().ok())
            .map(Stage::Transform)
            .ok_or_else(|| corrupt("stage", other)),
    }
}

fn status_to_column(status: JobStatus) -> &'static str {
    match status {
        JobStatus::Waiting => "waiting",
        JobStatus::Running => "running",
        JobStatus::ReadyForReview => "ready_for_review",
        JobStatus::Failed => "failed",
        JobStatus::Published => "published",
        JobStatus::Cancelled => "cancelled",
    }
}

fn status_from_column(value: &str) -> Result<JobStatus, StoreError> {
    match value {
        "waiting" => Ok(JobStatus::Waiting),
        "running" => Ok(JobStatus::Running),
        "ready_for_review" => Ok(JobStatus::ReadyForReview),
        "failed" => Ok(JobStatus::Failed),
        "published" => Ok(JobStatus::Published),
        "cancelled" => Ok(JobStatus::Cancelled),
        other => Err(corrupt("status", other)),
    }
}

fn post_type_to_column(post_type: PostType) -> &'static str {
    match post_type {
        PostType::Reel => "reel",
        PostType::PageVideo => "page_video",
    }
}

fn post_type_from_column(value: &str) -> Result<PostType, StoreError> {
    match value {
        "reel" => Ok(PostType::Reel),
        "page_video" => Ok(PostType::PageVideo),
        other => Err(corrupt("post_type", other)),
    }
}

fn time_to_column(time: SystemTime) -> i64 {
    time.duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

fn time_from_column(ms: i64) -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_millis(ms.max(0) as u64)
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

fn language_to_column(language: Language) -> &'static str {
    match language {
        Language::Chinese => "zh",
        Language::English => "en",
    }
}

fn language_from_column(value: &str) -> Result<Language, StoreError> {
    match value {
        "zh" => Ok(Language::Chinese),
        "en" => Ok(Language::English),
        other => Err(corrupt("info_language", other)),
    }
}
