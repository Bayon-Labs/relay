use crate::Job;

/// Persists the Queue. Implemented by the SQLite adapter, and by
/// [`crate::fakes::InMemoryStore`] in tests.
pub trait Store: Send {
    /// The saved Queue, in Queue order.
    fn load_queue(&mut self) -> Result<Vec<Job>, StoreError>;
    /// Appends Jobs to the end of the saved Queue, all or none.
    fn append_jobs(&mut self, jobs: &[Job]) -> Result<(), StoreError>;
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
