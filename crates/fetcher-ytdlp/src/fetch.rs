//! The real [`Fetcher`]: runs the managed yt-dlp to download a TikTok video,
//! watermark-free, into the Library (ADR-0002).
//!
//! yt-dlp's JSON metadata (`%()j`, the same as `-J`) and its progress lines
//! are the contract; see `tests/fetch_contract.rs` and its fixtures.
//!
//! One run of yt-dlp does everything:
//! - `-f FORMAT` picks H.264 video plus AAC audio merged into an mp4 (YouTube,
//!   which keeps HD only in separate streams), or else the best single-file
//!   format that isn't TikTok's watermarked "Download video" format.
//! - `--print-to-file %()j` writes the metadata before the download starts.
//! - `--progress-template` prints machine-readable progress on stdout.
//! - `-o <Library>/<video id>.<ext>` saves the file; `--continue` (the
//!   default) picks up a `.part` file left by an earlier, interrupted run.
//!
//! Afterwards ffmpeg grabs one frame as the poster for the Review preview.

use std::io::{BufRead as _, BufReader, Read as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::Deserialize;
use vidpipe_core::{FetchError, FetchErrorKind, FetchProgress, FetchedVideo, Fetcher, Tool};

use crate::tools::ManagedTools;

/// yt-dlp's format selector: the best H.264 video stream (up to 1920 tall)
/// with an AAC audio stream, for YouTube; otherwise (TikTok has no separate
/// audio streams) the best format with both video and audio whose note
/// doesn't mention a watermark (or that has no note at all).
pub const FORMAT: &str = "bv*[vcodec^=avc1][height<=1920]+ba[ext=m4a]/b[format_note!*=?watermark]";

/// The prefix of vidpipe's progress lines on yt-dlp's stdout.
const PROGRESS_PREFIX: &str = "vidpipe-progress ";

const PROGRESS_TEMPLATE: &str = "download:vidpipe-progress %(progress.downloaded_bytes)s \
     %(progress.total_bytes)s %(progress.total_bytes_estimate)s %(progress.speed)s";

/// What yt-dlp's JSON says about a video.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VideoMetadata {
    pub video_id: String,
    /// The TikTok handle (`uploader`), or the display name if there's none.
    pub author: String,
    /// The full Description, hashtags included.
    pub description: String,
    pub title: String,
    pub duration: Duration,
    pub width: u32,
    pub height: u32,
    /// The size yt-dlp expects, when it knows.
    pub size: Option<u64>,
    /// The file extension of the chosen format.
    pub ext: String,
}

/// The fields of yt-dlp's info JSON that vidpipe reads.
#[derive(Deserialize)]
struct Info {
    id: String,
    #[serde(default)]
    uploader: Option<String>,
    #[serde(default)]
    channel: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    duration: Option<f64>,
    #[serde(default)]
    width: Option<u32>,
    #[serde(default)]
    height: Option<u32>,
    #[serde(default)]
    filesize: Option<u64>,
    #[serde(default)]
    filesize_approx: Option<f64>,
    #[serde(default)]
    ext: Option<String>,
    #[serde(default)]
    format_note: Option<String>,
    #[serde(default)]
    format_id: Option<String>,
    #[serde(default)]
    extractor_key: Option<String>,
}

impl VideoMetadata {
    /// Parses yt-dlp's info JSON for one video with its format chosen.
    /// A watermarked format is refused.
    pub fn parse(json: &str) -> Result<Self, FetchError> {
        let info: Info = serde_json::from_str(json).map_err(|error| {
            let start: String = json.chars().take(500).collect();
            FetchError::new(
                FetchErrorKind::ToolBroken,
                format!("yt-dlp's metadata couldn't be read: {error}\n{start}"),
            )
        })?;
        if let Some(note) = &info.format_note
            && note.to_ascii_lowercase().contains("watermark")
        {
            return Err(FetchError::new(
                FetchErrorKind::ToolBroken,
                format!(
                    "yt-dlp chose a watermarked format ({}: {note})",
                    info.format_id.as_deref().unwrap_or("unknown")
                ),
            ));
        }
        let title = info.title.unwrap_or_default();
        let description = info.description.unwrap_or_default();
        // A YouTube title is the post's headline and its description the
        // body; a TikTok description already is the whole post.
        let description = match info.extractor_key.as_deref() {
            Some("Youtube") => format!("{title}\n\n{description}").trim().to_owned(),
            _ if description.is_empty() => title.clone(),
            _ => description,
        };
        Ok(Self {
            video_id: info.id,
            author: info.uploader.or(info.channel).unwrap_or_default(),
            description,
            title,
            duration: Duration::from_secs_f64(info.duration.unwrap_or(0.0).max(0.0)),
            width: info.width.unwrap_or(0),
            height: info.height.unwrap_or(0),
            size: info.filesize.or(info.filesize_approx.map(|s| s as u64)),
            ext: info.ext.unwrap_or_else(|| "mp4".into()),
        })
    }
}

/// Parses one of vidpipe's progress lines from yt-dlp's stdout:
/// `vidpipe-progress <downloaded> <total> <estimated total> <bytes/s>`, where
/// any value yt-dlp doesn't know is `NA`.
pub fn parse_progress(line: &str) -> Option<FetchProgress> {
    let mut fields = line.trim().strip_prefix(PROGRESS_PREFIX)?.split(' ');
    let mut next = || {
        fields
            .next()
            .and_then(|v| v.parse::<f64>().ok())
            .map(|v| v as u64)
    };
    let received = next()?;
    let total = next();
    let estimate = next();
    let bytes_per_second = next();
    Some(FetchProgress {
        received,
        total: total.or(estimate),
        bytes_per_second,
    })
}

/// Puts a failed yt-dlp run in a Fetch failure category, from its error
/// output. The wording comes from yt-dlp's source and recorded runs; see
/// `tests/fixtures/errors`. Network errors come first, since yt-dlp adds
/// "please report this issue" to some of them.
pub fn classify_error(output: &str) -> FetchErrorKind {
    const OFFLINE: &[&str] = &[
        "nodename nor servname",
        "name or service not known",
        "temporary failure in name resolution",
        "getaddrinfo failed",
        "failed to resolve",
        "network is unreachable",
        "network is down",
        "no route to host",
        "connection reset",
        "connection aborted",
        "connection refused",
        "timed out",
        "internet connection appears to be offline",
    ];
    const UNSUPPORTED: &[&str] = &["unsupported url", "is not a valid url"];
    const UNAVAILABLE: &[&str] = &[
        "this video is private",
        "account is private",
        "video not available",
        "video unavailable",
        "post is unavailable",
        "has been removed",
        "ip address is blocked",
        "not available in your",
    ];
    const TOOL_BROKEN: &[&str] = &[
        "unable to extract",
        "unable to find video in feed",
        "requested format is not available",
        "no video formats found",
        "please report this issue",
    ];
    let output = output.to_lowercase();
    let any = |patterns: &[&str]| patterns.iter().any(|p| output.contains(p));
    if any(OFFLINE) {
        FetchErrorKind::Offline
    } else if any(UNSUPPORTED) {
        FetchErrorKind::UnsupportedLink
    } else if any(UNAVAILABLE) {
        FetchErrorKind::Unavailable
    } else if any(TOOL_BROKEN) {
        FetchErrorKind::ToolBroken
    } else {
        FetchErrorKind::Unknown
    }
}

/// Stops the yt-dlp run of a [`YtDlpFetcher`] when the Owner cancels its
/// Job; the fetch then fails and its report is ignored. Clones share it.
#[derive(Debug, Clone, Default)]
pub struct FetchStopper {
    /// The running yt-dlp's process ID, until it's waited for.
    running: Arc<Mutex<Option<u32>>>,
}

impl FetchStopper {
    /// Stops the yt-dlp running now, if any.
    pub fn stop(&self) {
        let running = self.running.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(pid) = *running {
            // Still held, so the process hasn't been waited for and its ID
            // can't have been reused.
            let _ = Command::new("kill")
                .arg(pid.to_string())
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
    }

    fn set(&self, pid: Option<u32>) {
        *self.running.lock().unwrap_or_else(|e| e.into_inner()) = pid;
    }
}

/// Fetches with the managed yt-dlp into the Library folder.
pub struct YtDlpFetcher {
    yt_dlp: PathBuf,
    ffmpeg: PathBuf,
    library: PathBuf,
    stopper: FetchStopper,
}

impl YtDlpFetcher {
    pub fn new(
        yt_dlp: impl Into<PathBuf>,
        ffmpeg: impl Into<PathBuf>,
        library: impl Into<PathBuf>,
    ) -> Self {
        Self {
            yt_dlp: yt_dlp.into(),
            ffmpeg: ffmpeg.into(),
            library: library.into(),
            stopper: FetchStopper::default(),
        }
    }

    /// Lets `stopper` stop this fetcher's runs.
    pub fn with_stopper(mut self, stopper: FetchStopper) -> Self {
        self.stopper = stopper;
        self
    }

    /// Uses the tools `tools` manages.
    pub fn with_tools(tools: &ManagedTools, library: impl Into<PathBuf>) -> Self {
        Self::new(tools.path(Tool::YtDlp), tools.path(Tool::Ffmpeg), library)
    }

    /// Where yt-dlp writes a fetch's metadata. Deleted afterwards.
    fn info_path(&self) -> PathBuf {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        self.library
            .join(".vidpipe")
            .join(format!("fetch-{}-{n}.info.json", std::process::id()))
    }

    /// Saves the video's captions beside it as `<id>.<language>.srt`, for the
    /// Dub: a creator's own and YouTube's automatic ones, in English and in
    /// the language spoken (`-orig`). Best effort: many videos have none, and
    /// a fetch never fails for want of them.
    fn save_captions(&self, url: &str) {
        let _ = Command::new(&self.yt_dlp)
            .args(["--ignore-config", "--no-playlist", "--skip-download"])
            .args([
                "--write-subs",
                "--write-auto-subs",
                "--sub-langs",
                "en.*,.*-orig",
            ])
            .args(["--sub-format", "srt/best", "--convert-subs", "srt"])
            .args(["--socket-timeout", "20", "--ffmpeg-location"])
            .arg(&self.ffmpeg)
            .arg("-o")
            .arg(self.library.join("%(id)s.%(ext)s"))
            .arg("--")
            .arg(url)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }

    /// Grabs a frame half a second in (or the first, for a shorter video).
    fn make_poster(&self, video: &Path, poster: &Path) -> Option<PathBuf> {
        let status = Command::new(&self.ffmpeg)
            .args(["-y", "-loglevel", "error", "-ss", "0.5", "-i"])
            .arg(video)
            .args(["-frames:v", "1", "-vf", "scale=360:-2"])
            .arg(poster)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .ok()?;
        (status.success() && poster.exists()).then(|| poster.to_owned())
    }
}

impl Fetcher for YtDlpFetcher {
    fn fetch(
        &mut self,
        url: &str,
        progress: &mut dyn FnMut(FetchProgress),
    ) -> Result<FetchedVideo, FetchError> {
        let info_path = self.info_path();
        if let Some(dir) = info_path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| {
                FetchError::new(
                    FetchErrorKind::Unknown,
                    format!("couldn't create {}: {e}", dir.display()),
                )
            })?;
        }
        let output = self.library.join("%(id)s.%(ext)s");
        let mut child = Command::new(&self.yt_dlp)
            .args([
                "--ignore-config",
                "--no-playlist",
                "--newline",
                "--no-colors",
            ])
            .args(["--no-mtime", "-f", FORMAT, "--merge-output-format", "mp4"])
            .arg("--ffmpeg-location")
            .arg(&self.ffmpeg)
            .arg("-o")
            .arg(&output)
            .args(["--print-to-file", "%()j"])
            .arg(&info_path)
            .args(["--progress-template", PROGRESS_TEMPLATE])
            .arg("--")
            .arg(url)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| {
                FetchError::new(
                    FetchErrorKind::ToolBroken,
                    format!("couldn't run yt-dlp at {}: {e}", self.yt_dlp.display()),
                )
            })?;

        self.stopper.set(Some(child.id()));
        let mut stderr = child.stderr.take().expect("stderr is piped");
        let errors = std::thread::spawn(move || {
            let mut text = String::new();
            let _ = stderr.read_to_string(&mut text);
            text
        });
        let stdout = child.stdout.take().expect("stdout is piped");
        for line in BufReader::new(stdout).lines() {
            let Ok(line) = line else { break };
            if let Some(p) = parse_progress(&line) {
                progress(p);
            }
        }
        self.stopper.set(None);
        let status = child.wait().map_err(|e| {
            FetchError::new(
                FetchErrorKind::Unknown,
                format!("yt-dlp didn't finish: {e}"),
            )
        })?;
        let errors = errors.join().unwrap_or_default();
        let info = std::fs::read_to_string(&info_path);
        let _ = std::fs::remove_file(&info_path);
        if !status.success() {
            return Err(FetchError::new(
                classify_error(&errors),
                format!("yt-dlp exited with {status}\n{}", errors.trim()),
            ));
        }
        let info = info.map_err(|e| {
            FetchError::new(
                FetchErrorKind::ToolBroken,
                format!("yt-dlp wrote no metadata ({e})\n{}", errors.trim()),
            )
        })?;
        let metadata = VideoMetadata::parse(&info)?;
        let file = self
            .library
            .join(format!("{}.{}", metadata.video_id, metadata.ext));
        let size = std::fs::metadata(&file)
            .map_err(|e| {
                FetchError::new(
                    FetchErrorKind::Unknown,
                    format!(
                        "yt-dlp finished but {} is missing: {e}\n{}",
                        file.display(),
                        errors.trim()
                    ),
                )
            })?
            .len();
        let poster = self.make_poster(&file, &file.with_extension("jpg"));
        self.save_captions(url);
        Ok(FetchedVideo {
            video_id: metadata.video_id,
            author: metadata.author,
            description: metadata.description,
            title: metadata.title,
            duration: metadata.duration,
            width: metadata.width,
            height: metadata.height,
            size,
            file,
            poster,
        })
    }
}
