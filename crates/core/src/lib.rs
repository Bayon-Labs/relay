//! vidpipe pipeline core.
//!
//! Owns all domain behaviour and knows nothing about UI. The app sends
//! [`Command`]s to a [`Pipeline`], gets [`Event`]s back, and renders the
//! [`ReadModel`]. The outside world is reached only through ports such as
//! [`Store`], [`Secrets`] and [`Publisher`].

mod facebook;
mod failure;
pub mod fakes;
mod fetch;
mod history;
mod job;
mod library;
mod link;
mod notice;
mod notifier;
mod pipeline;
mod publish;
mod publisher;
mod reel;
mod schedule;
mod secrets;
mod settings;
mod stats;
mod store;
mod tools;
mod transform;

pub use facebook::{
    FacebookAccount, FacebookModel, FacebookRecord, Page, PageAvailability, PageId,
};
pub use failure::{BannerAction, Failure, FailureKind};
pub use fetch::{
    FetchError, FetchErrorKind, FetchProgress, FetchReport, FetchRequest, FetchStep, FetchedVideo,
    Fetcher, run_fetch,
};
pub use history::{HistoryFilter, HistoryRow, HistoryStatus};
pub use job::{DisplayStatus, Job, JobId, JobStatus, Language, Stage, VideoInfo, VideoRef};
pub use library::{
    CleanupFile, CleanupPlan, DEFAULT_LIBRARY_CAP, LIBRARY_CAPS, LibraryError, LibraryFiles,
    LibraryModel, LibrarySettings, human_size,
};
pub use notice::Notice;
pub use notifier::{NoNotifier, Notification, NotificationKind, Notifier};
pub use pipeline::{
    Banner, Command, Event, PUBLISH_RETRY_DELAY, Pipeline, REEL_LIMIT_WINDOW, ReadModel,
};
pub use publish::{
    HistoryEntry, PostType, PostedVideo, PublishErrorKind, PublishPhase, PublishReport,
    PublishRequest, PublishStep, PublishedPost, UploadProgress, UploadSession, Uploaded,
    VideoUploader, run_publish,
};
pub use publisher::{
    FacebookApp, ListedPage, LoginRequest, PageToken, Publisher, PublisherError,
    PublisherErrorKind, UserToken,
};
pub use reel::{PostPlan, REEL_DAILY_LIMIT, REEL_MAX_SECONDS, REEL_MIN_SECONDS, REEL_MIN_SIZE};
pub use schedule::{
    Clock, FACEBOOK_MIN_LEAD, PAGE_VIDEO_MAX_LEAD, REEL_MAX_LEAD, ScheduleProblem, ScheduleWindow,
    SystemClock, UPLOAD_ALLOWANCE,
};
pub use secrets::{SecretKey, Secrets, SecretsError};
pub use settings::Settings;
pub use stats::{
    FailureCategory, FailureCount, LibraryUsagePoint, Stats, StatsBucket, StatsEvent,
    StatsEventKind, StatsPeriod,
};
pub use store::{Store, StoreError};
pub use tools::{
    Download, FailedStep, InstalledTool, Tool, ToolActivity, ToolStatus, ToolsError,
    ToolsErrorKind, ToolsManager, ToolsReport, ToolsRun, ToolsStatus, run_tools,
};
pub use transform::{
    Stop, Transform, TransformError, TransformInput, TransformOutput, TransformProgress,
    TransformReport, TransformRequest, TransformStep, run_transform,
};
