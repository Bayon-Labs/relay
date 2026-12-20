//! In-memory fakes of the core's ports, for tests.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use crate::{
    Download, InstalledTool, Job, Store, StoreError, Tool, ToolsError, ToolsErrorKind, ToolsManager,
};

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

/// A [`ToolsManager`] that installs nothing real. Each tool is installed only
/// if [`preinstall`](Self::preinstall)ed or installed by a run, and has a
/// latest release only once [`publish`](Self::publish)ed.
///
/// An install reports two downloads (50 of 100 bytes, then 100 of 100) and
/// installs the release as its own version. Clones share the same state.
#[derive(Debug, Default, Clone)]
pub struct FakeToolsManager {
    state: Arc<Mutex<ToolsState>>,
}

#[derive(Debug, Default)]
struct ToolsState {
    installed: HashMap<Tool, InstalledTool>,
    latest: HashMap<Tool, String>,
    check_errors: HashMap<Tool, ToolsError>,
    download_errors: HashMap<Tool, ToolsError>,
    installs: Vec<(Tool, String)>,
}

impl FakeToolsManager {
    /// Starts with `tool` already installed.
    pub fn preinstall(&self, tool: Tool, installed: InstalledTool) {
        self.state.lock().unwrap().installed.insert(tool, installed);
    }

    /// Makes `release` the latest release of `tool`.
    pub fn publish(&self, tool: Tool, release: &str) {
        self.state
            .lock()
            .unwrap()
            .latest
            .insert(tool, release.to_owned());
    }

    /// Makes every later check for `tool`'s latest release fail.
    pub fn fail_checks_with(&self, tool: Tool, kind: ToolsErrorKind, details: &str) {
        let error = ToolsError::new(kind, details);
        self.state.lock().unwrap().check_errors.insert(tool, error);
    }

    /// Makes every later install of `tool` fail after its first download report.
    pub fn fail_downloads_with(&self, tool: Tool, kind: ToolsErrorKind, details: &str) {
        let error = ToolsError::new(kind, details);
        self.state
            .lock()
            .unwrap()
            .download_errors
            .insert(tool, error);
    }

    /// Clears the failures set for `tool`.
    pub fn stop_failing(&self, tool: Tool) {
        let mut state = self.state.lock().unwrap();
        state.check_errors.remove(&tool);
        state.download_errors.remove(&tool);
    }

    /// Every successful install so far, in order, with its release.
    pub fn installs(&self) -> Vec<(Tool, String)> {
        self.state.lock().unwrap().installs.clone()
    }
}

impl ToolsManager for FakeToolsManager {
    fn installed(&mut self, tool: Tool) -> Result<Option<InstalledTool>, ToolsError> {
        Ok(self.state.lock().unwrap().installed.get(&tool).cloned())
    }

    fn latest_release(&mut self, tool: Tool) -> Result<String, ToolsError> {
        let state = self.state.lock().unwrap();
        if let Some(error) = state.check_errors.get(&tool) {
            return Err(error.clone());
        }
        state.latest.get(&tool).cloned().ok_or_else(|| {
            ToolsError::new(ToolsErrorKind::Download, format!("no release of {tool:?}"))
        })
    }

    fn install(
        &mut self,
        tool: Tool,
        release: &str,
        progress: &mut dyn FnMut(Download),
    ) -> Result<InstalledTool, ToolsError> {
        progress(Download {
            received: 50,
            total: Some(100),
        });
        let mut state = self.state.lock().unwrap();
        if let Some(error) = state.download_errors.get(&tool) {
            return Err(error.clone());
        }
        progress(Download {
            received: 100,
            total: Some(100),
        });
        let installed = InstalledTool {
            version: release.to_owned(),
            release: release.to_owned(),
        };
        state.installed.insert(tool, installed.clone());
        state.installs.push((tool, release.to_owned()));
        Ok(installed)
    }
}
