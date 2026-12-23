//! In-memory fakes of the core's ports, for tests.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use crate::{
    Clock, Download, FacebookAccount, FacebookApp, FacebookRecord, FetchError, FetchErrorKind,
    FetchProgress, FetchedVideo, Fetcher, HistoryEntry, InstalledTool, Job, LibraryError,
    LibraryFiles, LibrarySettings, ListedPage, LoginRequest, PageId, PageToken, PostedVideo,
    Publisher, PublisherError, PublisherErrorKind, SecretKey, Secrets, SecretsError, Stop, Store,
    StoreError, Tool, ToolsError, ToolsErrorKind, ToolsManager, Transform, TransformError,
    TransformInput, TransformOutput, TransformProgress, UploadProgress, UploadSession, UserToken,
    VideoUploader,
};
use crate::{JobId, Notification, Notifier, Settings, StatsEvent};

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
    facebook: FacebookRecord,
    history: Vec<HistoryEntry>,
    library: Option<LibrarySettings>,
    stats_events: Vec<StatsEvent>,
    settings: Option<Settings>,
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

    fn load_facebook(&mut self) -> Result<FacebookRecord, StoreError> {
        let state = self.state.lock().unwrap();
        if let Some(details) = &state.read_error {
            return Err(StoreError::new(details.clone()));
        }
        Ok(state.facebook.clone())
    }

    fn save_facebook(&mut self, record: &FacebookRecord) -> Result<(), StoreError> {
        let mut state = self.state.lock().unwrap();
        if let Some(details) = &state.write_error {
            return Err(StoreError::new(details.clone()));
        }
        state.facebook = record.clone();
        Ok(())
    }

    fn update_job(&mut self, job: &Job) -> Result<(), StoreError> {
        let mut state = self.state.lock().unwrap();
        if let Some(details) = &state.write_error {
            return Err(StoreError::new(details.clone()));
        }
        let Some(saved) = state.queue.iter_mut().find(|j| j.id == job.id) else {
            return Err(StoreError::new(format!("no job {:?}", job.id)));
        };
        *saved = Job {
            download: None,
            transform_progress: None,
            upload: None,
            reel_limit_reached: false,
            ..job.clone()
        };
        Ok(())
    }

    fn load_history(&mut self) -> Result<Vec<HistoryEntry>, StoreError> {
        let state = self.state.lock().unwrap();
        if let Some(details) = &state.read_error {
            return Err(StoreError::new(details.clone()));
        }
        Ok(state.history.clone())
    }

    fn append_history(&mut self, entry: &HistoryEntry) -> Result<(), StoreError> {
        let mut state = self.state.lock().unwrap();
        if let Some(details) = &state.write_error {
            return Err(StoreError::new(details.clone()));
        }
        state.history.push(entry.clone());
        Ok(())
    }

    fn load_library(&mut self) -> Result<Option<LibrarySettings>, StoreError> {
        let state = self.state.lock().unwrap();
        if let Some(details) = &state.read_error {
            return Err(StoreError::new(details.clone()));
        }
        Ok(state.library.clone())
    }

    fn save_library(&mut self, settings: &LibrarySettings) -> Result<(), StoreError> {
        let mut state = self.state.lock().unwrap();
        if let Some(details) = &state.write_error {
            return Err(StoreError::new(details.clone()));
        }
        state.library = Some(settings.clone());
        Ok(())
    }

    fn load_stats_events(&mut self) -> Result<Vec<StatsEvent>, StoreError> {
        let state = self.state.lock().unwrap();
        if let Some(details) = &state.read_error {
            return Err(StoreError::new(details.clone()));
        }
        Ok(state.stats_events.clone())
    }

    fn append_stats_event(&mut self, event: &StatsEvent) -> Result<(), StoreError> {
        let mut state = self.state.lock().unwrap();
        if let Some(details) = &state.write_error {
            return Err(StoreError::new(details.clone()));
        }
        state.stats_events.push(event.clone());
        Ok(())
    }

    fn save_queue_order(&mut self, order: &[JobId]) -> Result<(), StoreError> {
        let mut state = self.state.lock().unwrap();
        if let Some(details) = &state.write_error {
            return Err(StoreError::new(details.clone()));
        }
        let mut reordered = Vec::new();
        for id in order {
            let Some(job) = state.queue.iter().find(|j| j.id == *id) else {
                return Err(StoreError::new(format!("no job {id:?}")));
            };
            reordered.push(job.clone());
        }
        if reordered.len() != state.queue.len() {
            return Err(StoreError::new("the order leaves out saved Jobs"));
        }
        state.queue = reordered;
        Ok(())
    }

    fn remove_job(&mut self, id: JobId) -> Result<(), StoreError> {
        let mut state = self.state.lock().unwrap();
        if let Some(details) = &state.write_error {
            return Err(StoreError::new(details.clone()));
        }
        state.queue.retain(|j| j.id != id);
        Ok(())
    }

    fn load_settings(&mut self) -> Result<Option<Settings>, StoreError> {
        let state = self.state.lock().unwrap();
        if let Some(details) = &state.read_error {
            return Err(StoreError::new(details.clone()));
        }
        Ok(state.settings.clone())
    }

    fn save_settings(&mut self, settings: &Settings) -> Result<(), StoreError> {
        let mut state = self.state.lock().unwrap();
        if let Some(details) = &state.write_error {
            return Err(StoreError::new(details.clone()));
        }
        state.settings = Some(settings.clone());
        Ok(())
    }
}

/// A [`Notifier`] that keeps every notification it was asked to show.
/// Clones share the same list.
#[derive(Debug, Default, Clone)]
pub struct FakeNotifier {
    sent: Arc<Mutex<Vec<Notification>>>,
}

impl FakeNotifier {
    /// Every notification shown so far, oldest first.
    pub fn sent(&self) -> Vec<Notification> {
        self.sent.lock().unwrap().clone()
    }
}

impl Notifier for FakeNotifier {
    fn notify(&mut self, notification: &Notification) {
        self.sent.lock().unwrap().push(notification.clone());
    }
}

/// A [`Secrets`] port that keeps secrets in memory, like a Keychain.
///
/// Clones share the same data, so a test can check what was saved.
#[derive(Debug, Default, Clone)]
pub struct InMemorySecrets {
    state: Arc<Mutex<SecretsState>>,
}

#[derive(Debug, Default)]
struct SecretsState {
    values: BTreeMap<SecretKey, String>,
    error: Option<String>,
}

impl InMemorySecrets {
    /// The value saved under `key`, if any.
    pub fn value(&self, key: &SecretKey) -> Option<String> {
        self.state.lock().unwrap().values.get(key).cloned()
    }

    /// Every key that has a saved value.
    pub fn keys(&self) -> Vec<SecretKey> {
        self.state.lock().unwrap().values.keys().cloned().collect()
    }

    /// Makes every later read, write and delete fail with this raw error.
    pub fn fail_with(&self, details: &str) {
        self.state.lock().unwrap().error = Some(details.to_owned());
    }
}

impl Secrets for InMemorySecrets {
    fn read(&mut self, key: &SecretKey) -> Result<Option<String>, SecretsError> {
        let state = self.state.lock().unwrap();
        if let Some(details) = &state.error {
            return Err(SecretsError::new(details.clone()));
        }
        Ok(state.values.get(key).cloned())
    }

    fn write(&mut self, key: &SecretKey, value: &str) -> Result<(), SecretsError> {
        let mut state = self.state.lock().unwrap();
        if let Some(details) = &state.error {
            return Err(SecretsError::new(details.clone()));
        }
        state.values.insert(key.clone(), value.to_owned());
        Ok(())
    }

    fn delete(&mut self, key: &SecretKey) -> Result<(), SecretsError> {
        let mut state = self.state.lock().unwrap();
        if let Some(details) = &state.error {
            return Err(SecretsError::new(details.clone()));
        }
        state.values.remove(key);
        Ok(())
    }
}

/// A [`Publisher`] that plays Facebook from a script, behaving like the Graph
/// API does: a code is only good with the redirect URI the login was started
/// with, and Pages are only listed for a long-lived user token.
///
/// Clones share the same script, so a test can change the Pages between
/// refreshes.
#[derive(Debug, Default, Clone)]
pub struct FakePublisher {
    state: Arc<Mutex<PublisherState>>,
}

/// A step of connecting, for [`FakePublisher::fail_next`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PublisherStep {
    ExchangeCode,
    ExchangeForLongLived,
    Account,
    Pages,
    StartReel,
    UploadVideo,
    FinishReel,
    FindReelPost,
    StartVideoUpload,
    UploadVideoFile,
    PostPageVideo,
}

#[derive(Debug, Default)]
struct PublisherState {
    logins: u32,
    redirect_uri: Option<String>,
    account: Option<FacebookAccount>,
    pages: Vec<ListedPage>,
    failures: Vec<(PublisherStep, PublisherError)>,
    publish_calls: Vec<String>,
    reels: u32,
    video_uploads: u32,
    /// Each finished Reel's video ID and link.
    reel_posts: Vec<(String, String)>,
}

impl FakePublisher {
    /// The account that logs in.
    pub fn set_account(&self, id: &str, name: &str) {
        self.state.lock().unwrap().account = Some(FacebookAccount {
            id: id.to_owned(),
            name: name.to_owned(),
        });
    }

    /// The Pages Facebook lists for the account from now on.
    pub fn set_pages(&self, pages: Vec<ListedPage>) {
        self.state.lock().unwrap().pages = pages;
    }

    /// Makes the next call of `step` fail with `error`.
    pub fn fail_next(&self, step: PublisherStep, error: PublisherError) {
        self.state.lock().unwrap().failures.push((step, error));
    }

    /// The publishing calls made so far, such as `start 1`,
    /// `upload reel-1 from 0`, `finish reel-1 <description>` and
    /// `find reel-1` for a Reel,
    /// or `start upload <file name> <length>`, `upload file upload:1 from 0`
    /// and `post video 1 handle-1 <description>` for a Page Video.
    pub fn publish_calls(&self) -> Vec<String> {
        self.state.lock().unwrap().publish_calls.clone()
    }

    /// A Page the Owner can create content on, with token `page-token-<id>`.
    pub fn page(id: &str, name: &str) -> ListedPage {
        ListedPage {
            id: PageId(id.to_owned()),
            name: name.to_owned(),
            tasks: [
                "ANALYZE",
                "ADVERTISE",
                "MODERATE",
                "CREATE_CONTENT",
                "MANAGE",
            ]
            .map(String::from)
            .to_vec(),
            token: Some(PageToken(format!("page-token-{id}"))),
        }
    }
}

impl PublisherState {
    fn take_failure(&mut self, step: PublisherStep) -> Result<(), PublisherError> {
        match self.failures.iter().position(|(s, _)| *s == step) {
            Some(index) => Err(self.failures.remove(index).1),
            None => Ok(()),
        }
    }
}

/// Like the Graph API, only the Page's own token is accepted for it.
fn check_page_token(page: &PageId, token: &PageToken) -> Result<(), PublisherError> {
    if token.0 == format!("page-token-{}", page.0) {
        Ok(())
    } else {
        Err(invalid_token("Invalid OAuth access token."))
    }
}

fn invalid_token(details: &str) -> PublisherError {
    PublisherError::new(PublisherErrorKind::InvalidToken, details)
}

impl Publisher for FakePublisher {
    fn login_request(&mut self, app_id: &str, redirect_uri: &str) -> LoginRequest {
        let mut state = self.state.lock().unwrap();
        state.logins += 1;
        state.redirect_uri = Some(redirect_uri.to_owned());
        let login_state = format!("state-{}", state.logins);
        LoginRequest {
            url: format!(
                "https://www.facebook.com/dialog/oauth?client_id={app_id}&redirect_uri={redirect_uri}&state={login_state}"
            ),
            state: login_state,
        }
    }

    fn exchange_code(
        &mut self,
        _app: &FacebookApp,
        redirect_uri: &str,
        code: &str,
    ) -> Result<UserToken, PublisherError> {
        let mut state = self.state.lock().unwrap();
        state.take_failure(PublisherStep::ExchangeCode)?;
        if state.redirect_uri.as_deref() != Some(redirect_uri) {
            return Err(invalid_token(
                "Error validating verification code. Please make sure your redirect_uri is identical to the one you used in the OAuth dialog request",
            ));
        }
        Ok(UserToken(format!("short-lived-{code}")))
    }

    fn exchange_for_long_lived(
        &mut self,
        _app: &FacebookApp,
        short_lived: &UserToken,
    ) -> Result<UserToken, PublisherError> {
        let mut state = self.state.lock().unwrap();
        state.take_failure(PublisherStep::ExchangeForLongLived)?;
        match short_lived.0.strip_prefix("short-lived-") {
            Some(rest) => Ok(UserToken(format!("long-lived-{rest}"))),
            None => Err(invalid_token("Invalid OAuth access token.")),
        }
    }

    fn account(&mut self, user_token: &UserToken) -> Result<FacebookAccount, PublisherError> {
        let mut state = self.state.lock().unwrap();
        state.take_failure(PublisherStep::Account)?;
        if !user_token.0.starts_with("long-lived-") {
            return Err(invalid_token("Invalid OAuth access token."));
        }
        Ok(state.account.clone().unwrap_or(FacebookAccount {
            id: "10001".into(),
            name: "Test Owner".into(),
        }))
    }

    fn pages(&mut self, user_token: &UserToken) -> Result<Vec<ListedPage>, PublisherError> {
        let mut state = self.state.lock().unwrap();
        state.take_failure(PublisherStep::Pages)?;
        if !user_token.0.starts_with("long-lived-") {
            return Err(invalid_token("Invalid OAuth access token."));
        }
        Ok(state.pages.clone())
    }

    fn start_reel(
        &mut self,
        page: &PageId,
        token: &PageToken,
    ) -> Result<UploadSession, PublisherError> {
        let mut state = self.state.lock().unwrap();
        state.publish_calls.push(format!("start {}", page.0));
        state.take_failure(PublisherStep::StartReel)?;
        check_page_token(page, token)?;
        state.reels += 1;
        let video_id = format!("reel-{}", state.reels);
        Ok(UploadSession {
            upload_url: format!("https://rupload.facebook.com/video-upload/{video_id}"),
            video_id,
        })
    }

    /// Sends the file in two halves, from `offset`.
    fn upload_video(
        &mut self,
        session: &UploadSession,
        _token: &PageToken,
        file: &Path,
        offset: u64,
        progress: &mut dyn FnMut(UploadProgress),
    ) -> Result<(), PublisherError> {
        {
            let mut state = self.state.lock().unwrap();
            let call = format!("upload {} from {offset}", session.video_id);
            state.publish_calls.push(call);
            state.take_failure(PublisherStep::UploadVideo)?;
        }
        let total = std::fs::metadata(file)
            .map_err(|e| {
                PublisherError::new(
                    PublisherErrorKind::Other,
                    format!("{}: {e}", file.display()),
                )
            })?
            .len();
        progress(UploadProgress {
            sent: offset.max(total / 2),
            total,
        });
        progress(UploadProgress { sent: total, total });
        Ok(())
    }

    fn finish_reel(
        &mut self,
        page: &PageId,
        token: &PageToken,
        session: &UploadSession,
        description: &str,
        scheduled_for: Option<SystemTime>,
    ) -> Result<String, PublisherError> {
        let mut state = self.state.lock().unwrap();
        let call = format!(
            "finish {} {description}{}",
            session.video_id,
            scheduled_suffix(scheduled_for)
        );
        state.publish_calls.push(call);
        state.take_failure(PublisherStep::FinishReel)?;
        check_page_token(page, token)?;
        let link = format!("https://www.facebook.com/reel/{}", session.video_id);
        state
            .reel_posts
            .push((session.video_id.clone(), link.clone()));
        Ok(link)
    }

    fn find_reel_post(
        &mut self,
        _token: &PageToken,
        video_id: &str,
    ) -> Result<Option<String>, PublisherError> {
        let mut state = self.state.lock().unwrap();
        state.publish_calls.push(format!("find {video_id}"));
        state.take_failure(PublisherStep::FindReelPost)?;
        Ok(state
            .reel_posts
            .iter()
            .find(|(id, _)| id == video_id)
            .map(|(_, link)| link.clone()))
    }

    /// Like the Graph API, only the long-lived user token is accepted.
    fn start_video_upload(
        &mut self,
        uploader: &VideoUploader,
        file_name: &str,
        file_length: u64,
    ) -> Result<String, PublisherError> {
        let mut state = self.state.lock().unwrap();
        let call = format!("start upload {file_name} {file_length}");
        state.publish_calls.push(call);
        state.take_failure(PublisherStep::StartVideoUpload)?;
        if !uploader.user_token.0.starts_with("long-lived-") {
            return Err(invalid_token("Invalid OAuth access token."));
        }
        state.video_uploads += 1;
        Ok(format!("upload:{}", state.video_uploads))
    }

    /// Sends the file in one go, from `offset`.
    fn upload_video_file(
        &mut self,
        _uploader: &VideoUploader,
        session: &str,
        file: &Path,
        offset: u64,
        progress: &mut dyn FnMut(UploadProgress),
    ) -> Result<String, PublisherError> {
        {
            let mut state = self.state.lock().unwrap();
            state
                .publish_calls
                .push(format!("upload file {session} from {offset}"));
            state.take_failure(PublisherStep::UploadVideoFile)?;
        }
        let total = std::fs::metadata(file)
            .map_err(|e| {
                PublisherError::new(
                    PublisherErrorKind::Other,
                    format!("{}: {e}", file.display()),
                )
            })?
            .len();
        progress(UploadProgress { sent: total, total });
        let number = session.trim_start_matches("upload:");
        Ok(format!("handle-{number}"))
    }

    fn post_page_video(
        &mut self,
        page: &PageId,
        token: &PageToken,
        file_handle: &str,
        description: &str,
        scheduled_for: Option<SystemTime>,
    ) -> Result<PostedVideo, PublisherError> {
        let mut state = self.state.lock().unwrap();
        let call = format!(
            "post video {} {file_handle} {description}{}",
            page.0,
            scheduled_suffix(scheduled_for)
        );
        state.publish_calls.push(call);
        state.take_failure(PublisherStep::PostPageVideo)?;
        check_page_token(page, token)?;
        let video_id = format!("video-{}", file_handle.trim_start_matches("handle-"));
        Ok(PostedVideo {
            link: format!("https://www.facebook.com/{}/videos/{video_id}", page.0),
            video_id,
        })
    }
}

/// How a fake publish call shows a schedule: ` scheduled <unix seconds>`.
fn scheduled_suffix(scheduled_for: Option<SystemTime>) -> String {
    scheduled_for
        .and_then(|at| at.duration_since(SystemTime::UNIX_EPOCH).ok())
        .map(|d| format!(" scheduled {}", d.as_secs()))
        .unwrap_or_default()
}

/// A [`Clock`] the test sets and moves. Clones share the same time.
#[derive(Debug, Clone)]
pub struct FakeClock {
    now: Arc<Mutex<SystemTime>>,
}

impl FakeClock {
    pub fn at(now: SystemTime) -> Self {
        Self {
            now: Arc::new(Mutex::new(now)),
        }
    }

    pub fn set(&self, now: SystemTime) {
        *self.now.lock().unwrap() = now;
    }

    pub fn advance(&self, by: Duration) {
        *self.now.lock().unwrap() += by;
    }
}

impl Clock for FakeClock {
    fn now(&self) -> SystemTime {
        *self.now.lock().unwrap()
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

impl InMemoryStore {
    /// The saved Queue, as a relaunch would load it.
    pub fn saved_queue(&self) -> Vec<Job> {
        self.state.lock().unwrap().queue.clone()
    }
}

/// A [`Fetcher`] that downloads nothing. Each link answers with what was set
/// with [`succeed`](Self::succeed) or [`fail`](Self::fail); any other link
/// fails. A fetch reports two downloads (50 of 100 bytes at 25 bytes/s, then
/// 100 of 100 at 50 bytes/s) before it answers. Clones share the same state.
#[derive(Debug, Default, Clone)]
pub struct FakeFetcher {
    state: Arc<Mutex<FetcherState>>,
}

#[derive(Debug, Default)]
struct FetcherState {
    answers: HashMap<String, Result<FetchedVideo, FetchError>>,
    fetched: Vec<String>,
}

impl FakeFetcher {
    pub fn succeed(&self, url: &str, video: FetchedVideo) {
        self.state
            .lock()
            .unwrap()
            .answers
            .insert(url.to_owned(), Ok(video));
    }

    pub fn fail(&self, url: &str, kind: FetchErrorKind, details: &str) {
        self.state
            .lock()
            .unwrap()
            .answers
            .insert(url.to_owned(), Err(FetchError::new(kind, details)));
    }

    /// Every link fetched so far, in order.
    pub fn fetched(&self) -> Vec<String> {
        self.state.lock().unwrap().fetched.clone()
    }

    /// A video as Fetch might find it, with the given ID and Description.
    pub fn video(video_id: &str, description: &str) -> FetchedVideo {
        FetchedVideo {
            video_id: video_id.to_owned(),
            author: "owner".to_owned(),
            description: description.to_owned(),
            title: description.chars().take(20).collect(),
            duration: Duration::from_secs(42),
            width: 1080,
            height: 1920,
            size: 1_000_000,
            file: PathBuf::from(format!("/library/{video_id}.mp4")),
            poster: Some(PathBuf::from(format!("/library/{video_id}.jpg"))),
        }
    }
}

impl Fetcher for FakeFetcher {
    fn fetch(
        &mut self,
        url: &str,
        progress: &mut dyn FnMut(FetchProgress),
    ) -> Result<FetchedVideo, FetchError> {
        let answer = {
            let mut state = self.state.lock().unwrap();
            state.fetched.push(url.to_owned());
            state.answers.get(url).cloned()
        };
        for (received, speed) in [(50, 25), (100, 50)] {
            progress(FetchProgress {
                received,
                total: Some(100),
                bytes_per_second: Some(speed),
            });
        }
        answer.unwrap_or_else(|| {
            Err(FetchError::new(
                FetchErrorKind::Unknown,
                format!("no answer for {url}"),
            ))
        })
    }
}

/// A [`Transform`] that appends its name to the Description, or fails once
/// told to with [`fail_with`](Self::fail_with). Clones share the same state.
#[derive(Debug, Clone)]
pub struct FakeTransform {
    name: String,
    error: Arc<Mutex<Option<String>>>,
}

impl FakeTransform {
    pub fn new(name: &str) -> Self {
        Self {
            name: name.to_owned(),
            error: Arc::default(),
        }
    }

    pub fn fail_with(&self, details: &str) {
        *self.error.lock().unwrap() = Some(details.to_owned());
    }
}

impl Transform for FakeTransform {
    fn name(&self) -> &str {
        &self.name
    }

    fn run(
        &mut self,
        input: &TransformInput,
        _stop: &Stop,
        progress: &mut dyn FnMut(TransformProgress),
    ) -> Result<TransformOutput, TransformError> {
        progress(TransformProgress {
            step: Some("Halfway".into()),
            percent: Some(50),
            remaining: Some(std::time::Duration::from_secs(60)),
        });
        if let Some(details) = self.error.lock().unwrap().clone() {
            return Err(TransformError::new(details));
        }
        Ok(TransformOutput {
            file: None,
            description: Some(format!("{} [{}]", input.description, self.name)),
        })
    }
}

/// A [`LibraryFiles`] port over an in-memory file list: path to size.
///
/// Clones share the same files, so a test can check what was deleted.
#[derive(Debug, Default, Clone)]
pub struct FakeLibraryFiles {
    state: Arc<Mutex<LibraryState>>,
}

#[derive(Debug, Default)]
struct LibraryState {
    files: BTreeMap<PathBuf, u64>,
    deleted: Vec<PathBuf>,
    delete_error: Option<String>,
}

impl FakeLibraryFiles {
    /// Puts a file of `size` bytes at `path`.
    pub fn add(&self, path: &Path, size: u64) {
        self.state
            .lock()
            .unwrap()
            .files
            .insert(path.to_owned(), size);
    }

    pub fn exists(&self, path: &Path) -> bool {
        self.state.lock().unwrap().files.contains_key(path)
    }

    /// Every file deleted so far, in order.
    pub fn deleted(&self) -> Vec<PathBuf> {
        self.state.lock().unwrap().deleted.clone()
    }

    /// Makes every later delete fail with this raw error.
    pub fn fail_deletes_with(&self, details: &str) {
        self.state.lock().unwrap().delete_error = Some(details.to_owned());
    }
}

impl LibraryFiles for FakeLibraryFiles {
    fn usage(&mut self, folder: &Path) -> Result<u64, LibraryError> {
        let state = self.state.lock().unwrap();
        Ok(state
            .files
            .iter()
            .filter(|(path, _)| path.starts_with(folder))
            .map(|(_, size)| size)
            .sum())
    }

    fn size(&mut self, file: &Path) -> Option<u64> {
        self.state.lock().unwrap().files.get(file).copied()
    }

    fn delete(&mut self, file: &Path) -> Result<(), LibraryError> {
        let mut state = self.state.lock().unwrap();
        if let Some(details) = &state.delete_error {
            return Err(LibraryError::new(details.clone()));
        }
        if state.files.remove(file).is_some() {
            state.deleted.push(file.to_owned());
        }
        Ok(())
    }
    fn files(&mut self, folder: &Path) -> Result<Vec<PathBuf>, LibraryError> {
        let state = self.state.lock().unwrap();
        Ok(state
            .files
            .keys()
            .filter(|path| path.parent() == Some(folder))
            .cloned()
            .collect())
    }
}

/// Does `request` the way the app does: runs it with `publisher`, feeds every
/// report back to `pipeline`, and runs each publish request that asks for in
/// turn (the post, after the upload). Returns every Event on the way.
pub fn publish_through<S: Store>(
    pipeline: &mut crate::Pipeline<S>,
    publisher: &mut dyn Publisher,
    request: crate::PublishRequest,
) -> Vec<crate::Event> {
    let mut events = Vec::new();
    let mut next = Some(request);
    while let Some(request) = next.take() {
        let mut reports = Vec::new();
        crate::run_publish(publisher, &request, &mut |r| reports.push(r));
        for report in reports {
            for event in pipeline.execute(crate::Command::RecordPublish(report)) {
                if let crate::Event::PublishRequested(request) = &event {
                    next = Some(request.clone());
                }
                events.push(event);
            }
        }
    }
    events
}
