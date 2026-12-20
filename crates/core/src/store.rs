use crate::{FacebookRecord, HistoryEntry, Job, JobId, LibrarySettings, Settings, StatsEvent};

/// Persists the Queue. Implemented by the SQLite adapter, and by
/// [`crate::fakes::InMemoryStore`] in tests.
pub trait Store: Send {
    /// The saved Queue, in Queue order.
    fn load_queue(&mut self) -> Result<Vec<Job>, StoreError>;
    /// Appends Jobs to the end of the saved Queue, all or none.
    fn append_jobs(&mut self, jobs: &[Job]) -> Result<(), StoreError>;
    /// The saved Facebook connection; empty if none was saved.
    fn load_facebook(&mut self) -> Result<FacebookRecord, StoreError>;
    /// Replaces the saved Facebook connection, all or none.
    fn save_facebook(&mut self, record: &FacebookRecord) -> Result<(), StoreError>;
    /// Saves a Job's video, Stage, status, fetched info (with the edited
    /// Description), chosen Page, post and failure, at every change. Download
    /// and upload progress aren't saved.
    fn update_job(&mut self, job: &Job) -> Result<(), StoreError>;
    /// History, oldest first.
    fn load_history(&mut self) -> Result<Vec<HistoryEntry>, StoreError>;
    /// Adds a finished Job to History.
    fn append_history(&mut self, entry: &HistoryEntry) -> Result<(), StoreError>;
    /// The Owner's Library folder and size cap; `None` if never saved.
    fn load_library(&mut self) -> Result<Option<LibrarySettings>, StoreError>;
    /// Replaces the saved Library folder and size cap.
    fn save_library(&mut self, settings: &LibrarySettings) -> Result<(), StoreError>;
    /// Every recorded stats event, oldest first.
    fn load_stats_events(&mut self) -> Result<Vec<StatsEvent>, StoreError>;
    /// Records a stats event.
    fn append_stats_event(&mut self, event: &StatsEvent) -> Result<(), StoreError>;
    /// Saves a new Queue order: `order` holds every saved Job's ID once.
    fn save_queue_order(&mut self, order: &[JobId]) -> Result<(), StoreError>;
    /// Deletes a Job from the saved Queue. History keeps what it published.
    fn remove_job(&mut self, id: JobId) -> Result<(), StoreError>;
    /// The Owner's settings; `None` if never saved.
    fn load_settings(&mut self) -> Result<Option<Settings>, StoreError>;
    /// Replaces the saved settings.
    fn save_settings(&mut self, settings: &Settings) -> Result<(), StoreError>;
}

/// A Store failure, carrying the raw error for "Show details". The core turns
/// it into a plain-language [`crate::Failure`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoreError {
    pub details: String,
}

impl StoreError {
    pub fn new(details: impl Into<String>) -> Self {
        Self {
            details: details.into(),
        }
    }
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.details)
    }
}

impl std::error::Error for StoreError {}
