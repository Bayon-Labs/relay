use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use crate::fetch::FetchProgress;
use crate::reel::{PostPlan, plan_post};
use crate::transform::TransformProgress;
use crate::{Failure, PageId, PublishedPost, UploadProgress, Uploaded};

/// Identifies a [`Job`] for its whole life.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct JobId(pub u64);

/// Which TikTok video a [`Job`] is about.
///
/// A full link carries the TikTok video ID. A short link (vm.tiktok.com and
/// similar) only carries its share code until Fetch resolves it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum VideoRef {
    VideoId(String),
    ShortLink(String),
}

/// One step of a [`Job`], in the order they run: Fetch, each Transform in
/// turn, then Review.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Fetch,
    /// The Transform at this index in the Pipeline's ordered list.
    Transform(usize),
    Review,
    /// After the Owner pressed Publish at Review.
    Publish,
}

/// Where a [`Job`] stands in its current [`Stage`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobStatus {
    /// Waiting its turn in the Queue to run its Stage.
    Waiting,
    /// Its Stage is running now. Only one Job runs at a time.
    Running,
    /// At Review, waiting for the Owner.
    ReadyForReview,
    /// Its Stage failed; the Job's `failure` says why.
    Failed,
    /// Done: published to its Page; the Job's `post` says where.
    Published,
    /// The Owner cancelled it before it finished its Stage. Retry runs that
    /// Stage again.
    Cancelled,
}

/// How a Job's status reads to the Owner, as of a moment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisplayStatus {
    Waiting,
    /// A rate-limited publish waits for its retry time.
    WaitingToRetry,
    /// It found the connection down and waits for it to come back.
    WaitingForConnection,
    Running,
    ReadyForReview,
    Failed,
    /// Facebook holds its post until the scheduled time.
    Scheduled,
    Done,
    Cancelled,
}

/// A video's language, as far as vidpipe can tell from its Description.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    Chinese,
    English,
}

impl Language {
    /// Chinese if the text has Chinese characters (and no Japanese kana),
    /// otherwise English. The Owner only posts in these two.
    pub fn detect(text: &str) -> Self {
        let han = text.chars().any(is_han);
        let kana = text
            .chars()
            .any(|c| matches!(c, '\u{3040}'..='\u{30FF}' | '\u{31F0}'..='\u{31FF}'));
        if han && !kana {
            Language::Chinese
        } else {
            Language::English
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Language::Chinese => "Chinese",
            Language::English => "English",
        }
    }
}

fn is_han(c: char) -> bool {
    matches!(c,
        '\u{4E00}'..='\u{9FFF}'
        | '\u{3400}'..='\u{4DBF}'
        | '\u{F900}'..='\u{FAFF}'
        | '\u{20000}'..='\u{2EBEF}'
        | '\u{30000}'..='\u{3134F}')
}

/// What Fetch learnt about a Job's video, and where it saved it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VideoInfo {
    /// The TikTok video ID.
    pub video_id: String,
    /// The TikTok account that posted it.
    pub author: String,
    /// The full Description, hashtags included. Transforms may change it.
    pub description: String,
    /// The Description as fetched, kept once a Transform changes it so
    /// Review can show it next to the new one.
    pub original_description: Option<String>,
    pub duration: Duration,
    pub width: u32,
    pub height: u32,
    /// The size of the video file, in bytes.
    pub size: u64,
    pub language: Language,
    /// The video file in the Library. Transforms may replace it.
    pub file: PathBuf,
    /// A still frame from the video, for the preview, if one was made.
    pub poster: Option<PathBuf>,
}

impl VideoInfo {
    /// Width divided by height; 9:16 is 0.5625.
    pub fn aspect_ratio(&self) -> f64 {
        if self.height == 0 {
            return 0.0;
        }
        f64::from(self.width) / f64::from(self.height)
    }
}

/// One TikTok video's trip from a pasted link to a published Reel or Page Video.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Job {
    pub id: JobId,
    pub video: VideoRef,
    pub source_url: String,
    pub stage: Stage,
    pub status: JobStatus,
    /// Set once Fetch has finished.
    pub info: Option<VideoInfo>,
    /// Why the Job's Stage failed, when its status is Failed, or why it
    /// waits, when a fetch found the connection down.
    pub failure: Option<Failure>,
    /// Download progress while Fetch is running. Never saved.
    pub download: Option<FetchProgress>,
    /// The running Transform's progress. Never saved.
    pub transform_progress: Option<TransformProgress>,
    /// The Page the Owner chose at Review; `None` means the Default Page.
    pub page: Option<PageId>,
    /// Upload progress while publishing. Never saved.
    pub upload: Option<UploadProgress>,
    /// When the Owner chose at Review for Facebook to publish the post;
    /// `None` means Publish now.
    pub publish_at: Option<SystemTime>,
    /// Set once published.
    pub post: Option<PublishedPost>,
    /// Facebook refused this Job as a Reel because its Page reached the
    /// daily Reel limit, so it posts as a Page Video. Never saved.
    pub reel_limit_reached: bool,
    /// The video is uploaded to Facebook and may be posted any moment. Saved
    /// before the post is made, so a quit can't lead to a second post.
    pub uploaded: Option<Uploaded>,
    /// A rate-limited publish waits until then to retry. Never saved: a
    /// relaunch retries right away.
    pub retry_at: Option<SystemTime>,
}

impl Job {
    /// A new Job, waiting to be fetched.
    pub fn new(id: JobId, video: VideoRef, source_url: impl Into<String>) -> Self {
        Self {
            id,
            video,
            source_url: source_url.into(),
            stage: Stage::Fetch,
            status: JobStatus::Waiting,
            info: None,
            failure: None,
            download: None,
            transform_progress: None,
            page: None,
            upload: None,
            publish_at: None,
            post: None,
            reel_limit_reached: false,
            uploaded: None,
            retry_at: None,
        }
    }

    /// Whether the Owner can still edit the Job and press Publish: at
    /// Review, or after a failed publish. A Reel already uploaded may be
    /// posted, so only Retry resumes it.
    pub fn reviewable(&self) -> bool {
        (self.stage == Stage::Review && self.status == JobStatus::ReadyForReview)
            || (self.stage == Stage::Publish
                && self.status == JobStatus::Failed
                && self.uploaded.is_none())
    }

    /// Facebook holds the Job's post and hasn't published it yet at `now`.
    pub fn is_scheduled(&self, now: SystemTime) -> bool {
        self.post
            .as_ref()
            .is_some_and(|p| p.scheduled && p.published_at > now)
    }

    /// How the Job's status reads to the Owner at `now`.
    pub fn display_status(&self, now: SystemTime) -> DisplayStatus {
        match self.status {
            JobStatus::Waiting if self.retry_at.is_some() => DisplayStatus::WaitingToRetry,
            // Only a fetch or publish that found the connection down waits
            // with its failure kept.
            JobStatus::Waiting if self.failure.is_some() => DisplayStatus::WaitingForConnection,
            JobStatus::Waiting => DisplayStatus::Waiting,
            JobStatus::Running => DisplayStatus::Running,
            JobStatus::ReadyForReview => DisplayStatus::ReadyForReview,
            JobStatus::Failed => DisplayStatus::Failed,
            JobStatus::Published if self.is_scheduled(now) => DisplayStatus::Scheduled,
            JobStatus::Published => DisplayStatus::Done,
            JobStatus::Cancelled => DisplayStatus::Cancelled,
        }
    }

    /// Whether the Job will post as a Reel or a Page Video, and why. Known
    /// once Fetch has finished.
    pub fn post_plan(&self) -> Option<PostPlan> {
        let info = self.info.as_ref()?;
        Some(plan_post(info, self.reel_limit_reached))
    }
}
