//! Publishing a reviewed Job to its Page, and the History of what was
//! published.

use std::path::PathBuf;
use std::time::SystemTime;

use crate::{JobId, PageId, PageToken, Publisher, PublisherError};

/// How a video is posted to a Page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PostType {
    /// Through the three-phase `video_reels` flow.
    Reel,
}

impl PostType {
    pub fn name(self) -> &'static str {
        match self {
            PostType::Reel => "Reel",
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
    pub published_at: SystemTime,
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

/// Does one publish with `publisher`, reporting each step. Runs on a
/// background task; it blocks while uploading.
pub fn run_publish(
    publisher: &mut dyn Publisher,
    request: &PublishRequest,
    report: &mut dyn FnMut(PublishReport),
) {
    let job = request.job;
    let step = match publish(publisher, request, report) {
        Ok(post) => PublishStep::Published(post),
        Err(error) => PublishStep::Failed(error),
    };
    report(PublishReport { job, step });
}

fn publish(
    publisher: &mut dyn Publisher,
    request: &PublishRequest,
    report: &mut dyn FnMut(PublishReport),
) -> Result<PublishedPost, PublisherError> {
    let job = request.job;
    let (page, token) = (&request.page, &request.token);
    match request.post_type {
        PostType::Reel => {
            let session = publisher.start_reel(page, token)?;
            report(PublishReport {
                job,
                step: PublishStep::Started(session.clone()),
            });
            publisher.upload_video(&session, token, &request.file, 0, &mut |progress| {
                report(PublishReport {
                    job,
                    step: PublishStep::Progress(progress),
                })
            })?;
            let link = publisher.finish_reel(page, token, &session, &request.description)?;
            Ok(PublishedPost {
                post_type: PostType::Reel,
                video_id: session.video_id,
                link,
                published_at: SystemTime::now(),
            })
        }
    }
}
