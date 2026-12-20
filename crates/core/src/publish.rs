//! Publishing a reviewed Job to its Page, and the History of what was
//! published.

use std::path::PathBuf;
use std::time::SystemTime;

use crate::{JobId, PageId, PageToken, Publisher, PublisherError, PublisherErrorKind, UserToken};

/// How a video is posted to a Page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PostType {
    /// Through the three-phase `video_reels` flow.
    Reel,
    /// Through the Resumable Upload API, then the Page's `videos` edge.
    PageVideo,
}

impl PostType {
    pub fn name(self) -> &'static str {
        match self {
            PostType::Reel => "Reel",
            PostType::PageVideo => "Page Video",
        }
    }
}

/// The Pipeline asks for this Job to be published. Only
/// [`crate::Command::Publish`] (or a Retry after a failed publish) leads here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublishRequest {
    pub job: JobId,
    pub page: PageId,
    pub token: PageToken,
    pub post_type: PostType,
    /// The video file in the Library.
    pub file: PathBuf,
    /// The Description as the Owner left it at Review.
    pub description: String,
    /// Who uploads a Page Video's file; set only for a Page Video.
    pub uploader: Option<VideoUploader>,
    /// When Facebook should publish the post; `None` publishes it now. The
    /// video is uploaded right away either way.
    pub publish_at: Option<SystemTime>,
    /// Which part of the publish to do.
    pub phase: PublishPhase,
}

/// A publish runs in two requests, so that the Job records the upload before
/// anything is posted: a quit at any moment can then resume or safely
/// restart, never post twice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PublishPhase {
    /// Upload the video and report [`PublishStep::Uploaded`]. Nothing is
    /// posted, so this can always start over.
    Upload,
    /// Post the video uploaded earlier.
    Post(Uploaded),
    /// Finish a Reel whose post may already have been made when vidpipe quit
    /// or lost the connection: ask Facebook first, and post only if it isn't.
    /// One video ID can only ever become one post.
    Recover(UploadSession),
}

/// A video uploaded to Facebook and not yet posted. Saved on the Job before
/// the post is made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Uploaded {
    /// A Reel's upload session; its video ID becomes the post.
    Reel(UploadSession),
    /// A Page Video's uploaded file.
    PageVideo { file_handle: String },
}

/// The ways a publish fails, each with its own plain-language Failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PublishErrorKind {
    /// No Facebook account is connected.
    NotConnected,
    /// Facebook no longer accepts the login: expired, or the app was removed.
    AccessRevoked,
    /// A permission vidpipe needs was turned off.
    PermissionMissing,
    /// Facebook refused the video itself.
    VideoRejected,
    /// Facebook asked vidpipe to slow down; the Job waits and retries.
    RateLimited,
    /// Facebook couldn't be reached; the Job waits for the connection.
    Offline,
    /// The Page reached Facebook's daily Reel limit; the Job posts as a
    /// Page Video instead.
    ReelDailyLimit,
    Unknown,
}

impl PublishErrorKind {
    pub const ALL: [PublishErrorKind; 8] = [
        PublishErrorKind::NotConnected,
        PublishErrorKind::AccessRevoked,
        PublishErrorKind::PermissionMissing,
        PublishErrorKind::VideoRejected,
        PublishErrorKind::RateLimited,
        PublishErrorKind::Offline,
        PublishErrorKind::ReelDailyLimit,
        PublishErrorKind::Unknown,
    ];

    /// A stable code, for saving.
    pub fn code(self) -> &'static str {
        match self {
            PublishErrorKind::NotConnected => "not_connected",
            PublishErrorKind::AccessRevoked => "access_revoked",
            PublishErrorKind::PermissionMissing => "permission_missing",
            PublishErrorKind::VideoRejected => "video_rejected",
            PublishErrorKind::RateLimited => "rate_limited",
            PublishErrorKind::Offline => "offline",
            PublishErrorKind::ReelDailyLimit => "reel_daily_limit",
            PublishErrorKind::Unknown => "unknown",
        }
    }

    /// Logging in again to Facebook fixes it.
    pub fn needs_reconnect(self) -> bool {
        matches!(
            self,
            PublishErrorKind::NotConnected
                | PublishErrorKind::AccessRevoked
                | PublishErrorKind::PermissionMissing
        )
    }
}

impl From<PublisherErrorKind> for PublishErrorKind {
    fn from(kind: PublisherErrorKind) -> Self {
        match kind {
            PublisherErrorKind::Network => PublishErrorKind::Offline,
            PublisherErrorKind::InvalidApp | PublisherErrorKind::InvalidToken => {
                PublishErrorKind::AccessRevoked
            }
            PublisherErrorKind::PermissionMissing => PublishErrorKind::PermissionMissing,
            PublisherErrorKind::RateLimited => PublishErrorKind::RateLimited,
            PublisherErrorKind::VideoRejected => PublishErrorKind::VideoRejected,
            PublisherErrorKind::ReelLimitReached => PublishErrorKind::ReelDailyLimit,
            PublisherErrorKind::Other => PublishErrorKind::Unknown,
        }
    }
}

/// The Resumable Upload API takes the Owner's developer app and a user
/// token, not a Page token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VideoUploader {
    pub app_id: String,
    pub user_token: UserToken,
}

/// A Page Video Facebook has published.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PostedVideo {
    /// The Facebook video ID.
    pub video_id: String,
    /// The post's address, to open in the browser.
    pub link: String,
}

/// An upload session Facebook opened for one video.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UploadSession {
    /// The Facebook video ID the post will have.
    pub video_id: String,
    /// Where the video's bytes go.
    pub upload_url: String,
}

/// How far an upload has got.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UploadProgress {
    pub sent: u64,
    pub total: u64,
}

impl UploadProgress {
    /// Upload progress as a whole percentage.
    pub fn percent(&self) -> u8 {
        if self.total == 0 {
            return 0;
        }
        (self.sent.min(self.total) * 100 / self.total) as u8
    }
}

/// A video now on a Page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublishedPost {
    pub post_type: PostType,
    /// The Facebook video ID.
    pub video_id: String,
    /// The post's address, to open in the browser.
    pub link: String,
    /// When it went live, or, if `scheduled`, when Facebook will publish it.
    pub published_at: SystemTime,
    /// Facebook holds the post until `published_at`.
    pub scheduled: bool,
}

/// One step of a publish, fed back with [`crate::Command::RecordPublish`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublishReport {
    pub job: JobId,
    pub step: PublishStep,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PublishStep {
    /// Facebook opened an upload session.
    Started(UploadSession),
    Progress(UploadProgress),
    /// The video is uploaded and nothing is posted yet: the
    /// [`PublishPhase::Upload`] request is done.
    Uploaded(Uploaded),
    Published(PublishedPost),
    Failed(PublisherError),
}

/// A finished Job, as History keeps it: which video went to which Page, how,
/// when, and where the post is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryEntry {
    pub job: JobId,
    /// The TikTok video ID.
    pub video_id: String,
    /// The link the Owner pasted.
    pub source_url: String,
    pub page: PageId,
    /// The Page's name when it was published.
    pub page_name: String,
    pub post: PublishedPost,
}

/// Does one publish request with `publisher`, reporting each step. Runs on a
/// background task; it blocks while uploading.
pub fn run_publish(
    publisher: &mut dyn Publisher,
    request: &PublishRequest,
    report: &mut dyn FnMut(PublishReport),
) {
    let job = request.job;
    let step = match publish(publisher, request, report) {
        Ok(step) => step,
        Err(error) => PublishStep::Failed(error),
    };
    report(PublishReport { job, step });
}

fn publish(
    publisher: &mut dyn Publisher,
    request: &PublishRequest,
    report: &mut dyn FnMut(PublishReport),
) -> Result<PublishStep, PublisherError> {
    let (page, token) = (&request.page, &request.token);
    let posted = |post_type, video_id, link| {
        PublishStep::Published(PublishedPost {
            post_type,
            video_id,
            link,
            published_at: request.publish_at.unwrap_or_else(SystemTime::now),
            scheduled: request.publish_at.is_some(),
        })
    };
    match &request.phase {
        PublishPhase::Upload => upload(publisher, request, report).map(PublishStep::Uploaded),
        PublishPhase::Recover(session) => {
            let link = match publisher.find_reel_post(token, &session.video_id)? {
                Some(link) => link,
                None => publisher.finish_reel(
                    page,
                    token,
                    session,
                    &request.description,
                    request.publish_at,
                )?,
            };
            Ok(posted(PostType::Reel, session.video_id.clone(), link))
        }
        PublishPhase::Post(Uploaded::Reel(session)) => {
            let link = publisher.finish_reel(
                page,
                token,
                session,
                &request.description,
                request.publish_at,
            )?;
            Ok(posted(PostType::Reel, session.video_id.clone(), link))
        }
        PublishPhase::Post(Uploaded::PageVideo { file_handle }) => {
            let video = publisher.post_page_video(
                page,
                token,
                file_handle,
                &request.description,
                request.publish_at,
            )?;
            Ok(posted(PostType::PageVideo, video.video_id, video.link))
        }
    }
}

/// Uploads the request's video without posting it.
fn upload(
    publisher: &mut dyn Publisher,
    request: &PublishRequest,
    report: &mut dyn FnMut(PublishReport),
) -> Result<Uploaded, PublisherError> {
    let (job, token) = (request.job, &request.token);
    let progress = |report: &mut dyn FnMut(PublishReport), progress| {
        report(PublishReport {
            job,
            step: PublishStep::Progress(progress),
        })
    };
    match request.post_type {
        PostType::Reel => {
            let session = publisher.start_reel(&request.page, token)?;
            report(PublishReport {
                job,
                step: PublishStep::Started(session.clone()),
            });
            publisher.upload_video(&session, token, &request.file, 0, &mut |p| {
                progress(report, p)
            })?;
            Ok(Uploaded::Reel(session))
        }
        PostType::PageVideo => {
            let Some(uploader) = &request.uploader else {
                return Err(PublisherError::new(
                    PublisherErrorKind::Other,
                    "a Page Video needs the developer app and user token to upload",
                ));
            };
            let length = std::fs::metadata(&request.file)
                .map_err(|error| {
                    PublisherError::new(
                        PublisherErrorKind::Other,
                        format!("reading {}: {error}", request.file.display()),
                    )
                })?
                .len();
            let file_name = request
                .file
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "video.mp4".to_owned());
            let session = publisher.start_video_upload(uploader, &file_name, length)?;
            let file_handle =
                publisher.upload_video_file(uploader, &session, &request.file, 0, &mut |p| {
                    progress(report, p)
                })?;
            Ok(Uploaded::PageVideo { file_handle })
        }
    }
}
