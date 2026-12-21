use std::path::Path;
use std::time::SystemTime;

use crate::{FacebookAccount, PageId, PostedVideo, UploadProgress, UploadSession, VideoUploader};

/// Talks to Facebook. Implemented by the Graph API adapter, and by
/// [`crate::fakes::FakePublisher`] in tests.
///
/// Connecting follows ADR-0001: the Owner's own developer app, a login in the
/// system browser that returns to a loopback redirect, a code exchange, then a
/// long-lived user token from which Page tokens that don't expire are listed.
pub trait Publisher: Send {
    /// Where to send the Owner's browser to log in, with a fresh `state` that
    /// the redirect must echo back.
    fn login_request(&mut self, app_id: &str, redirect_uri: &str) -> LoginRequest;

    /// Swaps the `code` from the login redirect for a short-lived user token.
    /// `redirect_uri` must be the one the login was started with.
    fn exchange_code(
        &mut self,
        app: &FacebookApp,
        redirect_uri: &str,
        code: &str,
    ) -> Result<UserToken, PublisherError>;

    /// Swaps a short-lived user token for a long-lived one (about 60 days).
    fn exchange_for_long_lived(
        &mut self,
        app: &FacebookApp,
        short_lived: &UserToken,
    ) -> Result<UserToken, PublisherError>;

    /// The Facebook account the user token belongs to.
    fn account(&mut self, user_token: &UserToken) -> Result<FacebookAccount, PublisherError>;

    /// Every Page the account has a role on, with the Owner's tasks on it and
    /// its Page token. From a long-lived user token, Page tokens don't expire.
    fn pages(&mut self, user_token: &UserToken) -> Result<Vec<ListedPage>, PublisherError>;

    /// Publishing a Reel, phase 1: opens an upload session on `page`.
    fn start_reel(
        &mut self,
        page: &PageId,
        token: &PageToken,
    ) -> Result<UploadSession, PublisherError>;

    /// Phase 2: sends `file` to the session, from byte `offset` (0 for a new
    /// upload, or where an interrupted one stopped), reporting progress.
    fn upload_video(
        &mut self,
        session: &UploadSession,
        token: &PageToken,
        file: &Path,
        offset: u64,
        progress: &mut dyn FnMut(UploadProgress),
    ) -> Result<(), PublisherError>;

    /// Phase 3: publishes the uploaded Reel with its Description, and
    /// returns the post's link. With `scheduled_for`, Facebook holds the Reel
    /// (`video_state=SCHEDULED`) and publishes it then.
    fn finish_reel(
        &mut self,
        page: &PageId,
        token: &PageToken,
        session: &UploadSession,
        description: &str,
        scheduled_for: Option<SystemTime>,
    ) -> Result<String, PublisherError>;

    /// The link of the post Reel `video_id` became, if its finish already
    /// went through (published or scheduled); `None` if Facebook hasn't
    /// posted it. Lets an interrupted publish resume without a second post.
    fn find_reel_post(
        &mut self,
        token: &PageToken,
        video_id: &str,
    ) -> Result<Option<String>, PublisherError>;

    /// Publishing a Page Video, step 1: opens a Resumable Upload API session
    /// for a file of `file_length` bytes, and returns its ID
    /// (`upload:<session>`).
    fn start_video_upload(
        &mut self,
        uploader: &VideoUploader,
        file_name: &str,
        file_length: u64,
    ) -> Result<String, PublisherError>;

    /// Step 2: sends `file` to the upload session, from byte `offset`,
    /// reporting progress, and returns the uploaded file's handle.
    fn upload_video_file(
        &mut self,
        uploader: &VideoUploader,
        session: &str,
        file: &Path,
        offset: u64,
        progress: &mut dyn FnMut(UploadProgress),
    ) -> Result<String, PublisherError>;

    /// Step 3: publishes the uploaded file to the Page's `videos` edge with
    /// its Description. With `scheduled_for`, it's posted unpublished and
    /// Facebook publishes it then.
    fn post_page_video(
        &mut self,
        page: &PageId,
        token: &PageToken,
        file_handle: &str,
        description: &str,
        scheduled_for: Option<SystemTime>,
    ) -> Result<PostedVideo, PublisherError>;
}

/// The Owner's own Facebook developer app.
#[derive(Clone, PartialEq, Eq)]
pub struct FacebookApp {
    pub app_id: String,
    pub app_secret: String,
}

impl std::fmt::Debug for FacebookApp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FacebookApp")
            .field("app_id", &self.app_id)
            .field("app_secret", &"<redacted>")
            .finish()
    }
}

/// Where to send the browser to log in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoginRequest {
    pub url: String,
    /// Guards against forged redirects: the redirect must carry it back.
    pub state: String,
}

/// A Facebook user access token. Its `Debug` output never shows the token.
#[derive(Clone, PartialEq, Eq)]
pub struct UserToken(pub String);

/// A Page access token. Its `Debug` output never shows the token.
#[derive(Clone, PartialEq, Eq)]
pub struct PageToken(pub String);

impl std::fmt::Debug for UserToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("UserToken(<redacted>)")
    }
}

impl std::fmt::Debug for PageToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PageToken(<redacted>)")
    }
}

/// A Page as Facebook lists it for the connected account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListedPage {
    pub id: PageId,
    pub name: String,
    /// The Owner's tasks on the Page, such as `CREATE_CONTENT`.
    pub tasks: Vec<String>,
    /// Missing when Facebook gives no token for the Page.
    pub token: Option<PageToken>,
}

/// A Publisher failure: what kind it is, and the raw error for "Show details".
/// It must never contain a token or the app secret.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublisherError {
    pub kind: PublisherErrorKind,
    pub details: String,
}

impl PublisherError {
    pub fn new(kind: PublisherErrorKind, details: impl Into<String>) -> Self {
        Self {
            kind,
            details: details.into(),
        }
    }
}

impl std::fmt::Display for PublisherError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.details)
    }
}

impl std::error::Error for PublisherError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PublisherErrorKind {
    /// Facebook couldn't be reached.
    Network,
    /// Facebook rejected the App ID or App Secret.
    InvalidApp,
    /// The login code or user token is expired, used or revoked.
    InvalidToken,
    /// A permission the request needs wasn't granted.
    PermissionMissing,
    /// Too many requests; wait and retry.
    RateLimited,
    /// The Page has published as many Reels through the API as Facebook
    /// allows in 24 hours. Posting as a Page Video still works.
    ReelLimitReached,
    /// Facebook refused the video itself: its file, format, length or
    /// content.
    VideoRejected,
    /// Anything else Facebook reported.
    Other,
}
