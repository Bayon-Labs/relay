//! The download tools vidpipe manages itself: yt-dlp and ffmpeg (ADR-0002).
//!
//! The core decides what a tools run does ([`run_tools`]) and keeps the
//! [`ToolsStatus`] in the read model. The slow work (asking for the latest
//! release, downloading, installing) goes through the [`ToolsManager`] port,
//! implemented by `vidpipe-fetcher-ytdlp`. The app runs [`run_tools`] on a
//! background task when the Pipeline asks for it with
//! [`crate::Event::ToolsRunRequested`], and feeds every [`ToolsReport`] back
//! with [`crate::Command::RecordTools`].

use crate::Failure;

/// A command-line tool vidpipe downloads and keeps up to date.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Tool {
    YtDlp,
    Ffmpeg,
}

impl Tool {
    /// Every managed tool, in the order they're installed and shown.
    pub const ALL: [Tool; 2] = [Tool::YtDlp, Tool::Ffmpeg];

    /// The tool's name as the Owner sees it.
    pub fn name(self) -> &'static str {
        match self {
            Tool::YtDlp => "yt-dlp",
            Tool::Ffmpeg => "ffmpeg",
        }
    }
}

/// A tool as installed in vidpipe's support directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledTool {
    /// The version the tool reports, shown in Settings → Tools.
    pub version: String,
    /// The release it was installed from, compared with
    /// [`ToolsManager::latest_release`] to find updates. For yt-dlp it's the
    /// version; for ffmpeg it's whatever the download source names releases by.
    pub release: String,
}

/// How far a download has got.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Download {
    pub received: u64,
    /// The full size, when the server says.
    pub total: Option<u64>,
}

/// Installs and updates the managed tools. Implemented by
/// `vidpipe-fetcher-ytdlp`, and by [`crate::fakes::FakeToolsManager`] in tests.
pub trait ToolsManager: Send {
    /// The installed copy of `tool`, or `None` if it isn't installed.
    fn installed(&mut self, tool: Tool) -> Result<Option<InstalledTool>, ToolsError>;
    /// The newest release of `tool` available to download.
    fn latest_release(&mut self, tool: Tool) -> Result<String, ToolsError>;
    /// Downloads `release` of `tool` and installs it in place of any older
    /// copy, which is kept if this fails. Reports download progress as it goes.
    fn install(
        &mut self,
        tool: Tool,
        release: &str,
        progress: &mut dyn FnMut(Download),
    ) -> Result<InstalledTool, ToolsError>;
}

/// What went wrong in a [`ToolsManager`], so the core can explain it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolsErrorKind {
    /// The download server couldn't be reached at all.
    Offline,
    /// The server answered with an error, or the download was cut short.
    Download,
    /// The support directory couldn't be written.
    Disk,
    /// The downloaded tool is damaged or won't run.
    Broken,
}

/// A [`ToolsManager`] failure, carrying the raw error for "Show details".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolsError {
    pub kind: ToolsErrorKind,
    pub details: String,
}

impl ToolsError {
    pub fn new(kind: ToolsErrorKind, details: impl Into<String>) -> Self {
        Self {
            kind,
            details: details.into(),
        }
    }
}

impl std::fmt::Display for ToolsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.details)
    }
}

impl std::error::Error for ToolsError {}

/// What a tools run does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolsRun {
    /// On launch: install missing tools and check for updates, without
    /// installing them.
    Launch,
    /// The Owner pressed Update tools: install missing tools and updates.
    Update,
}

/// One step of progress in a tools run, fed back into the Pipeline with
/// [`crate::Command::RecordTools`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolsReport {
    Checking(Tool),
    /// What's installed, and the latest release if it could be found.
    Found {
        tool: Tool,
        installed: Option<InstalledTool>,
        latest: Option<String>,
    },
    Downloading {
        tool: Tool,
        download: Download,
    },
    Installed {
        tool: Tool,
        installed: InstalledTool,
    },
    Failed {
        tool: Tool,
        step: FailedStep,
        error: ToolsError,
    },
    Finished,
}

/// Which part of a tools run failed, with what the Owner had installed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FailedStep {
    Install,
    Update { installed: String },
    Check,
}

/// Does one tools run against `manager`, reporting each step. Runs on a
/// background task; it blocks while downloading.
pub fn run_tools(
    manager: &mut dyn ToolsManager,
    run: ToolsRun,
    report: &mut dyn FnMut(ToolsReport),
) {
    for tool in Tool::ALL {
        report(ToolsReport::Checking(tool));
        let installed = match manager.installed(tool) {
            Ok(installed) => installed,
            Err(error) => {
                report(ToolsReport::Failed {
                    tool,
                    step: FailedStep::Install,
                    error,
                });
                continue;
            }
        };
        let latest = match manager.latest_release(tool) {
            Ok(latest) => latest,
            Err(error) => {
                let step = if installed.is_some() {
                    FailedStep::Check
                } else {
                    FailedStep::Install
                };
                report(ToolsReport::Found {
                    tool,
                    installed,
                    latest: None,
                });
                report(ToolsReport::Failed { tool, step, error });
                continue;
            }
        };
        let up_to_date = installed.as_ref().is_some_and(|i| i.release == latest);
        let leave_update = installed.is_some() && run == ToolsRun::Launch;
        report(ToolsReport::Found {
            tool,
            installed: installed.clone(),
            latest: Some(latest.clone()),
        });
        if up_to_date || leave_update {
            continue;
        }
        let result = manager.install(tool, &latest, &mut |download| {
            report(ToolsReport::Downloading { tool, download })
        });
        match result {
            Ok(installed) => report(ToolsReport::Installed { tool, installed }),
            Err(error) => {
                let step = match installed {
                    Some(old) => FailedStep::Update {
                        installed: old.version,
                    },
                    None => FailedStep::Install,
                };
                report(ToolsReport::Failed { tool, step, error });
            }
        }
    }
    report(ToolsReport::Finished);
}

/// What a tool is doing right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolActivity {
    Idle,
    Checking,
    Downloading(Download),
}

impl ToolActivity {
    /// Download progress as a whole percentage, when the size is known.
    pub fn percent(&self) -> Option<u8> {
        match self {
            ToolActivity::Downloading(Download {
                received,
                total: Some(total),
            }) if *total > 0 => Some((received.saturating_mul(100) / total).min(100) as u8),
            _ => None,
        }
    }
}

/// One tool in the read model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolStatus {
    pub tool: Tool,
    pub installed: Option<InstalledTool>,
    /// The latest release found by the last check.
    pub latest: Option<String>,
    pub activity: ToolActivity,
}

impl ToolStatus {
    /// Whether a newer release than the installed one was found.
    pub fn update_available(&self) -> bool {
        match (&self.installed, &self.latest) {
            (Some(installed), Some(latest)) => installed.release != *latest,
            _ => false,
        }
    }
}

/// The managed tools, as the read model shows them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolsStatus {
    /// One entry per [`Tool::ALL`], in that order.
    pub tools: Vec<ToolStatus>,
    /// The run in progress, if any.
    pub running: Option<ToolsRun>,
    /// The last failure, until the next run starts.
    pub failure: Option<Failure>,
    /// The run to repeat when the Owner presses Retry.
    pub(crate) retry: Option<ToolsRun>,
}

impl Default for ToolsStatus {
    fn default() -> Self {
        Self {
            tools: Tool::ALL
                .map(|tool| ToolStatus {
                    tool,
                    installed: None,
                    latest: None,
                    activity: ToolActivity::Idle,
                })
                .to_vec(),
            running: None,
            failure: None,
            retry: None,
        }
    }
}

impl ToolsStatus {
    pub fn tool(&self, tool: Tool) -> &ToolStatus {
        self.tools
            .iter()
            .find(|t| t.tool == tool)
            .expect("every tool is listed")
    }

    fn tool_mut(&mut self, tool: Tool) -> &mut ToolStatus {
        self.tools
            .iter_mut()
            .find(|t| t.tool == tool)
            .expect("every tool is listed")
    }

    /// Whether every tool is installed, so Jobs can be fetched.
    pub fn ready(&self) -> bool {
        self.tools.iter().all(|t| t.installed.is_some())
    }

    pub fn is_running(&self) -> bool {
        self.running.is_some()
    }

    pub fn updates_available(&self) -> bool {
        self.tools.iter().any(ToolStatus::update_available)
    }

    /// Whether the last run failed and Retry would repeat it.
    pub fn can_retry(&self) -> bool {
        self.retry.is_some() && !self.is_running()
    }

    /// Starts `run`, unless one is already running.
    pub(crate) fn start(&mut self, run: ToolsRun) -> bool {
        if self.is_running() {
            return false;
        }
        self.running = Some(run);
        self.failure = None;
        self.retry = None;
        true
    }

    /// The run Retry repeats, if the last one failed.
    pub(crate) fn retry_run(&self) -> Option<ToolsRun> {
        self.retry
    }

    /// Folds a report into the status. Returns the failure it carries, if any.
    pub(crate) fn record(&mut self, report: ToolsReport) -> Option<Failure> {
        match report {
            ToolsReport::Checking(tool) => self.tool_mut(tool).activity = ToolActivity::Checking,
            ToolsReport::Found {
                tool,
                installed,
                latest,
            } => {
                let status = self.tool_mut(tool);
                status.installed = installed;
                status.latest = latest;
                status.activity = ToolActivity::Idle;
            }
            ToolsReport::Downloading { tool, download } => {
                self.tool_mut(tool).activity = ToolActivity::Downloading(download)
            }
            ToolsReport::Installed { tool, installed } => {
                let status = self.tool_mut(tool);
                status.latest = Some(installed.release.clone());
                status.installed = Some(installed);
                status.activity = ToolActivity::Idle;
            }
            ToolsReport::Failed { tool, step, error } => {
                self.tool_mut(tool).activity = ToolActivity::Idle;
                let failure = Failure::tools(tool, &step, error);
                self.failure = Some(failure.clone());
                self.retry = self.running.or(Some(ToolsRun::Update));
                return Some(failure);
            }
            ToolsReport::Finished => {
                self.running = None;
                for status in &mut self.tools {
                    status.activity = ToolActivity::Idle;
                }
            }
        }
        None
    }
}
