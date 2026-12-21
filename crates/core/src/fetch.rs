//! The Fetch Stage: download a Job's watermark-free video and its full
//! Description into the Library.
//!
//! The Pipeline asks for a fetch with [`crate::Event::FetchRequested`]. The
//! app does it with [`run_fetch`] on a background task, through the
//! [`Fetcher`] port (`vidpipe-fetcher-ytdlp`), and feeds every [`FetchReport`]
//! back with [`crate::Command::RecordFetch`].

use std::path::PathBuf;
use std::time::Duration;

use crate::JobId;

/// The Pipeline asks for this Job's link to be fetched.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FetchRequest {
    pub job: JobId,
    /// The link the Owner pasted.
    pub url: String,
}

/// How far a download has got.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FetchProgress {
    pub received: u64,
    /// The full size, when known.
    pub total: Option<u64>,
    /// The current download speed, when known.
    pub bytes_per_second: Option<u64>,
}

impl FetchProgress {
    /// Download progress as a whole percentage, when the size is known.
    pub fn percent(&self) -> Option<u8> {
        match self.total {
            Some(total) if total > 0 => {
                Some((self.received.saturating_mul(100) / total).min(100) as u8)
            }
            _ => None,
        }
    }
}

/// A downloaded video, as the Fetcher found it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FetchedVideo {
    pub video_id: String,
    pub author: String,
    /// The full Description, hashtags included.
    pub description: String,
    /// TikTok's title, which is usually the Description cut short.
    pub title: String,
    pub duration: Duration,
    pub width: u32,
    pub height: u32,
    /// The size of the downloaded file, in bytes.
    pub size: u64,
    /// The video file, in the Library.
    pub file: PathBuf,
    /// A still frame for the preview, if one could be made.
    pub poster: Option<PathBuf>,
}

/// Why a Fetch failed, as far as the Fetcher can tell from the tool's output.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FetchErrorKind {
    /// The download tool broke, usually because TikTok changed its site.
    /// Updating the tools fixes it.
    ToolBroken,
    /// The video is private, deleted or blocked.
    Unavailable,
    /// TikTok couldn't be reached: the connection is down.
    Offline,
    /// The link doesn't lead to a single TikTok video.
    UnsupportedLink,
    /// Anything else.
    Unknown,
}

impl FetchErrorKind {
    pub const ALL: [FetchErrorKind; 5] = [
        FetchErrorKind::ToolBroken,
        FetchErrorKind::Unavailable,
        FetchErrorKind::Offline,
        FetchErrorKind::UnsupportedLink,
        FetchErrorKind::Unknown,
    ];

    /// A stable code, for saving.
    pub fn code(self) -> &'static str {
        match self {
            FetchErrorKind::ToolBroken => "tool_broken",
            FetchErrorKind::Unavailable => "unavailable",
            FetchErrorKind::Offline => "offline",
            FetchErrorKind::UnsupportedLink => "unsupported_link",
            FetchErrorKind::Unknown => "unknown",
        }
    }
}

/// A Fetch failure: its category, and the raw error for "Show details". The
/// core turns it into a plain-language [`crate::Failure`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FetchError {
    pub kind: FetchErrorKind,
    pub details: String,
}

impl FetchError {
    pub fn new(kind: FetchErrorKind, details: impl Into<String>) -> Self {
        Self {
            kind,
            details: details.into(),
        }
    }
}

impl std::fmt::Display for FetchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.details)
    }
}

impl std::error::Error for FetchError {}

/// Downloads TikTok videos into the Library. Implemented by
/// `vidpipe-fetcher-ytdlp`, and by [`crate::fakes::FakeFetcher`] in tests.
pub trait Fetcher: Send {
    /// Downloads the watermark-free video at `url` with its full Description,
    /// reporting progress as it goes. Blocks until done. A download cut short
    /// (for example by quitting) carries on where it stopped next time.
    fn fetch(
        &mut self,
        url: &str,
        progress: &mut dyn FnMut(FetchProgress),
    ) -> Result<FetchedVideo, FetchError>;
}

/// One step of a fetch, fed back with [`crate::Command::RecordFetch`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FetchReport {
    pub job: JobId,
    pub step: FetchStep,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FetchStep {
    Progress(FetchProgress),
    Fetched(FetchedVideo),
    Failed(FetchError),
}

/// Does one fetch with `fetcher`, reporting each step. Runs on a background
/// task; it blocks while downloading.
pub fn run_fetch(
    fetcher: &mut dyn Fetcher,
    request: &FetchRequest,
    report: &mut dyn FnMut(FetchReport),
) {
    let job = request.job;
    let result = fetcher.fetch(&request.url, &mut |progress| {
        report(FetchReport {
            job,
            step: FetchStep::Progress(progress),
        })
    });
    let step = match result {
        Ok(video) => FetchStep::Fetched(video),
        Err(error) => FetchStep::Failed(error),
    };
    report(FetchReport { job, step });
}
