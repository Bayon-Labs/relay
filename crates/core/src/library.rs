//! The Library: the folder holding the downloaded videos, its size cap, and
//! the cleanup that frees space by deleting the oldest published Jobs' files.
//!
//! Files of Jobs that aren't published are never deleted, and neither is any
//! file outside the Library folder.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::pipeline::{Event, ReadModel};
use crate::{Failure, FailureKind, HistoryEntry, Job, JobId, JobStatus, Store, StoreError};

const GB: u64 = 1_000_000_000;

/// The size cap of a new Library: 10 GB.
pub const DEFAULT_LIBRARY_CAP: u64 = 10 * GB;

/// The size caps the Owner can choose from, smallest first.
pub const LIBRARY_CAPS: [u64; 6] = [2 * GB, 5 * GB, 10 * GB, 20 * GB, 50 * GB, 100 * GB];

/// The Owner's Library choices, as saved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibrarySettings {
    pub folder: PathBuf,
    /// The size cap, in bytes.
    pub cap: u64,
}

/// The Library in the read model.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LibraryModel {
    pub folder: PathBuf,
    /// The size cap, in bytes.
    pub cap: u64,
    /// Bytes the Library folder uses, once checked.
    pub usage: Option<u64>,
    /// A cleanup waiting for the Owner to confirm it. Nothing is deleted
    /// before [`crate::Command::ConfirmCleanup`].
    pub cleanup: Option<CleanupPlan>,
}

impl LibraryModel {
    /// The Library uses more than its cap.
    pub fn over_cap(&self) -> bool {
        self.usage.is_some_and(|usage| usage > self.cap)
    }
}

/// The files a cleanup would delete: the oldest published Jobs' files, just
/// enough to get back under the cap.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CleanupPlan {
    /// Oldest published first.
    pub files: Vec<CleanupFile>,
}

impl CleanupPlan {
    /// The bytes it frees.
    pub fn bytes(&self) -> u64 {
        self.files.iter().map(|f| f.size).sum()
    }

    /// How many Jobs' files it deletes.
    pub fn jobs(&self) -> usize {
        let mut jobs: Vec<JobId> = self.files.iter().map(|f| f.job).collect();
        jobs.dedup();
        jobs.len()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CleanupFile {
    pub job: JobId,
    pub path: PathBuf,
    pub size: u64,
}

/// The files on disk. Implemented by `vidpipe-library-fs`, and by
/// [`crate::fakes::FakeLibraryFiles`] in tests.
pub trait LibraryFiles: Send {
    /// The bytes every file under `folder` uses; 0 if it doesn't exist yet.
    fn usage(&mut self, folder: &Path) -> Result<u64, LibraryError>;
    /// The size of `file`, or `None` if it's gone.
    fn size(&mut self, file: &Path) -> Option<u64>;
    /// Deletes `file`. A file that's already gone isn't an error.
    fn delete(&mut self, file: &Path) -> Result<(), LibraryError>;
    /// The files directly in `folder`, sorted by path; none if it doesn't
    /// exist yet.
    fn files(&mut self, folder: &Path) -> Result<Vec<PathBuf>, LibraryError>;
}

/// A file store failure, carrying the raw error for "Show details".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibraryError {
    pub details: String,
}

impl LibraryError {
    pub fn new(details: impl Into<String>) -> Self {
        Self {
            details: details.into(),
        }
    }
}

impl std::fmt::Display for LibraryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.details)
    }
}

impl std::error::Error for LibraryError {}

/// The Library's port and behaviour, attached with
/// [`crate::Pipeline::with_library`].
pub(crate) struct Library {
    files: Box<dyn LibraryFiles>,
}

impl Library {
    /// Restores the saved Library choices, or the defaults.
    pub(crate) fn attach(
        files: Box<dyn LibraryFiles>,
        default_folder: PathBuf,
        store: &mut dyn Store,
        model: &mut ReadModel,
    ) -> Self {
        let settings = store.load_library().unwrap_or_else(|error| {
            model.alerts.push(settings_not_loaded(error));
            None
        });
        let settings = settings.unwrap_or(LibrarySettings {
            folder: default_folder,
            cap: DEFAULT_LIBRARY_CAP,
        });
        model.library = LibraryModel {
            folder: settings.folder,
            cap: settings.cap,
            usage: None,
            cleanup: None,
        };
        Self { files }
    }

    /// Measures the Library, alerting when it has just gone over its cap.
    pub(crate) fn check(&mut self, model: &mut ReadModel) -> Vec<Event> {
        let was_over = model.library.over_cap();
        self.measure(model, was_over)
    }

    /// Measures the Library, alerting if it's over its cap and `was_over`
    /// wasn't.
    fn measure(&mut self, model: &mut ReadModel, was_over: bool) -> Vec<Event> {
        match self.files.usage(&model.library.folder) {
            Ok(usage) => model.library.usage = Some(usage),
            Err(error) => return vec![alert(model, usage_unreadable(&model.library, error))],
        }
        let mut events = vec![Event::LibraryChanged];
        if !was_over && model.library.over_cap() {
            events.push(Event::LibraryOverCap);
            let failure = over_cap(&model.library);
            events.push(alert(model, failure));
        }
        events
    }

    pub(crate) fn set_cap(
        &mut self,
        cap: u64,
        store: &mut dyn Store,
        model: &mut ReadModel,
    ) -> Vec<Event> {
        let settings = LibrarySettings {
            folder: model.library.folder.clone(),
            cap,
        };
        if let Err(error) = store.save_library(&settings) {
            return vec![alert(model, settings_not_saved(error))];
        }
        let was_over = model.library.over_cap();
        model.library.cap = cap;
        model.library.cleanup = None;
        self.measure(model, was_over)
    }

    pub(crate) fn set_folder(
        &mut self,
        folder: PathBuf,
        store: &mut dyn Store,
        model: &mut ReadModel,
    ) -> Vec<Event> {
        if folder == model.library.folder {
            return Vec::new();
        }
        let settings = LibrarySettings {
            folder: folder.clone(),
            cap: model.library.cap,
        };
        if let Err(error) = store.save_library(&settings) {
            return vec![alert(model, settings_not_saved(error))];
        }
        model.library.folder = folder.clone();
        model.library.usage = None;
        model.library.cleanup = None;
        let mut events = vec![Event::LibraryFolderChanged(folder)];
        events.extend(self.check(model));
        events
    }

    /// Works out what a cleanup would delete, for the Owner to confirm.
    pub(crate) fn plan_cleanup(&mut self, model: &mut ReadModel) -> Vec<Event> {
        let mut events = self.check(model);
        let (Some(usage), cap) = (model.library.usage, model.library.cap) else {
            return events;
        };
        if usage <= cap {
            model.library.cleanup = None;
            return events;
        }
        let mut published: Vec<(Option<SystemTime>, JobId, Vec<PathBuf>)> = model
            .queue
            .iter()
            .filter(|j| j.status == JobStatus::Published)
            .map(|j| (j.post.as_ref().map(|p| p.published_at), j.id, job_files(j)))
            .collect();
        // Published Jobs removed from the Queue: History knows them, and
        // their files are named after the TikTok video ID.
        let removed: Vec<&HistoryEntry> = {
            let mut seen = HashSet::new();
            model
                .history
                .iter()
                .rev()
                .filter(|e| model.queue.iter().all(|j| j.id != e.job) && seen.insert(e.job))
                .collect()
        };
        if !removed.is_empty() {
            let listed = self.files.files(&model.library.folder).unwrap_or_default();
            for entry in removed {
                let prefix = format!("{}.", entry.video_id);
                let paths = listed
                    .iter()
                    .filter(|p| {
                        p.file_name()
                            .and_then(|n| n.to_str())
                            .is_some_and(|n| n.starts_with(&prefix))
                    })
                    .cloned()
                    .collect();
                published.push((Some(entry.post.published_at), entry.job, paths));
            }
        }
        published.sort_by_key(|(at, id, _)| (*at, id.0));
        let mut files = Vec::new();
        let mut planned = HashSet::new();
        let mut freed = 0;
        for (_, job, paths) in published {
            if usage - freed <= cap {
                break;
            }
            for path in paths {
                if !deletable(&path, model) || !planned.insert(path.clone()) {
                    continue;
                }
                if let Some(size) = self.files.size(&path) {
                    freed += size;
                    files.push(CleanupFile { job, path, size });
                }
            }
        }
        if files.is_empty() {
            model.library.cleanup = None;
            events.push(alert(model, nothing_to_clean_up()));
            return events;
        }
        model.library.cleanup = Some(CleanupPlan { files });
        events.push(Event::LibraryChanged);
        events
    }

    /// The Owner confirmed the cleanup: delete its files.
    pub(crate) fn confirm_cleanup(&mut self, model: &mut ReadModel) -> Vec<Event> {
        let Some(plan) = model.library.cleanup.take() else {
            return Vec::new();
        };
        let mut errors = Vec::new();
        for file in plan.files {
            // The Queue may have changed since the plan was made.
            if !deletable(&file.path, model) {
                continue;
            }
            if let Err(error) = self.files.delete(&file.path) {
                errors.push(format!("{}: {}", file.path.display(), error.details));
            }
        }
        let mut events = Vec::new();
        if !errors.is_empty() {
            events.push(alert(model, cleanup_failed(errors.join("\n"))));
        }
        events.extend(self.check(model));
        events
    }
}

impl Library {
    /// A removed Job's video is gone for good: deletes every Library file
    /// named after it (the video, poster, captions, a dubbed copy).
    pub(crate) fn delete_video(&mut self, video_id: &str, model: &mut ReadModel) -> Vec<Event> {
        let prefix = format!("{video_id}.");
        let listed = self.files.files(&model.library.folder).unwrap_or_default();
        let mut errors = Vec::new();
        for path in listed {
            let named = path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with(&prefix));
            if named
                && deletable(&path, model)
                && let Err(error) = self.files.delete(&path)
            {
                errors.push(format!("{}: {}", path.display(), error.details));
            }
        }
        let mut events = Vec::new();
        if !errors.is_empty() {
            events.push(alert(model, video_not_deleted(errors.join("\n"))));
        }
        events.extend(self.check(model));
        events
    }
}

fn video_not_deleted(details: String) -> Failure {
    Failure {
        title: "Couldn't delete the removed Job's video".into(),
        cause: "Some of its files couldn't be deleted. They may be open in another app, \
                or the disk may be read-only."
            .into(),
        action: "Close other apps using them, then delete them from the Library folder".into(),
        kind: FailureKind::Other,
        details,
    }
}

/// The video file and poster of `job`.
fn job_files(job: &Job) -> Vec<PathBuf> {
    let Some(info) = &job.info else {
        return Vec::new();
    };
    std::iter::once(info.file.clone())
        .chain(info.poster.clone())
        .collect()
}

/// `path` is in the Library, and no Job that isn't published uses it.
fn deletable(path: &Path, model: &ReadModel) -> bool {
    path.starts_with(&model.library.folder)
        && !model
            .queue
            .iter()
            .filter(|j| j.status != JobStatus::Published)
            .any(|j| job_files(j).iter().any(|f| f == path))
}

fn alert(model: &mut ReadModel, failure: Failure) -> Event {
    model.alerts.push(failure.clone());
    Event::Failed(failure)
}

/// Bytes as the Owner reads them, such as "1.2 GB" or "350 MB".
pub fn human_size(bytes: u64) -> String {
    const MB: f64 = 1_000_000.0;
    let bytes = bytes as f64;
    if bytes >= GB as f64 {
        format!("{:.1} GB", bytes / GB as f64)
    } else if bytes >= MB {
        format!("{:.0} MB", bytes / MB)
    } else {
        format!("{:.0} KB", bytes / 1000.0)
    }
}

fn over_cap(library: &LibraryModel) -> Failure {
    Failure {
        title: "The Library is over its size cap".into(),
        cause: format!(
            "The Library uses {}, more than its {} cap.",
            human_size(library.usage.unwrap_or_default()),
            human_size(library.cap)
        ),
        action: "Clean up the oldest published videos, or raise the cap in Settings".into(),
        kind: FailureKind::Other,
        details: library.folder.display().to_string(),
    }
}

fn usage_unreadable(library: &LibraryModel, error: LibraryError) -> Failure {
    Failure {
        title: "Couldn't measure the Library".into(),
        cause: format!(
            "Relay couldn't read the Library folder {}. It may have been moved, \
             or its disk may be unavailable.",
            library.folder.display()
        ),
        action: "Choose the Library folder again in Settings".into(),
        kind: FailureKind::Other,
        details: error.details,
    }
}

fn nothing_to_clean_up() -> Failure {
    Failure {
        title: "Nothing to clean up".into(),
        cause: "Every video left in the Library belongs to a Job that isn't published yet, \
                and those are never deleted."
            .into(),
        action: "Raise the size cap in Settings, or publish the waiting Jobs".into(),
        kind: FailureKind::Other,
        details: String::new(),
    }
}

fn cleanup_failed(details: String) -> Failure {
    Failure {
        title: "Couldn't clean up the Library".into(),
        cause: "Some videos couldn't be deleted. They may be open in another app, \
                or the disk may be read-only."
            .into(),
        action: "Close other apps using them, then clean up again".into(),
        kind: FailureKind::Other,
        details,
    }
}

fn settings_not_loaded(error: StoreError) -> Failure {
    Failure {
        title: "Couldn't load the Library settings".into(),
        cause: "Relay's saved data couldn't be read, so the default Library folder \
                and size cap are used."
            .into(),
        action: "Check the Library in Settings".into(),
        kind: FailureKind::Other,
        details: error.details,
    }
}

fn settings_not_saved(error: StoreError) -> Failure {
    Failure {
        title: "Couldn't save the Library settings".into(),
        cause: "Relay couldn't write its saved data. The disk may be full or unavailable.".into(),
        action: "Free up disk space, then try again".into(),
        kind: FailureKind::Other,
        details: error.details,
    }
}
