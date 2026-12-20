//! In-memory fakes of the core's ports, for tests.

use std::sync::{Arc, Mutex};

use crate::{Job, Store, StoreError};

/// A [`Store`] that keeps the Queue in memory.
///
/// Clones share the same data, like two connections to one database, so a
/// test can reopen a Pipeline on a clone to check what was saved.
#[derive(Debug, Default, Clone)]
pub struct InMemoryStore {
    state: Arc<Mutex<State>>,
}

#[derive(Debug, Default)]
struct State {
    queue: Vec<Job>,
    read_error: Option<String>,
    write_error: Option<String>,
}

impl InMemoryStore {
    /// Makes every later read fail with this raw error.
    pub fn fail_reads_with(&self, details: &str) {
        self.state.lock().unwrap().read_error = Some(details.to_owned());
    }

    /// Makes every later write fail with this raw error.
    pub fn fail_writes_with(&self, details: &str) {
        self.state.lock().unwrap().write_error = Some(details.to_owned());
    }
}

impl Store for InMemoryStore {
    fn load_queue(&mut self) -> Result<Vec<Job>, StoreError> {
        let state = self.state.lock().unwrap();
        if let Some(details) = &state.read_error {
            return Err(StoreError::new(details.clone()));
        }
        Ok(state.queue.clone())
    }

    fn append_jobs(&mut self, jobs: &[Job]) -> Result<(), StoreError> {
        let mut state = self.state.lock().unwrap();
        if let Some(details) = &state.write_error {
            return Err(StoreError::new(details.clone()));
        }
        state.queue.extend_from_slice(jobs);
        Ok(())
    }
}
